import { createHash, randomBytes, randomUUID } from "node:crypto";
import { dirname, join } from "node:path";
import { DatabaseSync, type StatementSync } from "node:sqlite";
import type {
  CommandReceipt,
  HostProject,
  HostSession,
  HostSessionSummary,
  RemoteProvider,
  SessionSync,
} from "./shared/features/connections/model/protocol";
import type {
  Block,
  LinkedWorkItem,
  Session,
} from "./shared/features/sessions/model/session";
import {
  hasPendingApproval,
  sessionNeedsInput,
} from "./shared/features/sessions/model/session";

const CACHED_SESSIONS = 32;
export const COMPACT_DELTA_COUNT = 100;
export const COMPACT_DELTA_BYTES = 512 * 1024;

type SessionDeltaPayload = {
  host: Omit<HostSession, "session" | "blockRevisions">;
  session: Omit<Session, "blocks">;
  blocks: Block[];
  blockIds?: string[];
};

type BlockMeta = {
  pendingApprovalIds: Set<string>;
  draftBlockIds: Set<string>;
};

type BlockDiff = {
  blockRevisions: Record<string, number>;
  changedBlocks: Block[];
  removedIds: string[];
  orderChanged: boolean;
};

export type SaveOptions = {
  /** Append a lightweight delta instead of rewriting the full snapshot row. */
  incremental?: boolean;
};

export type SessionPageOptions = {
  offset?: number;
  limit: number;
  since?: number;
  hiddenHarnesses?: string[];
  query?: string;
  /** Optional predicate applied to each candidate summary (e.g. display-title search). */
  match?: (summary: HostSessionSummary) => boolean;
};

export type SessionPageResult = {
  summaries: HostSessionSummary[];
  hasMore: boolean;
};

/** What a restarted host needs of every session. */
export type SessionRecovery = {
  id: string;
  status: HostSession["status"];
  updatedAt: number;
  harness: RemoteProvider;
  providerSessionId?: string | null;
  cwd: string;
};

export class HostStore {
  readonly db: DatabaseSync;
  readonly environmentId: string;
  readonly attachmentDir: string;
  // This process is the only session writer, so recently used snapshots are
  // served from memory instead of re-parsing whole transcripts. Callers must
  // treat returned values as immutable.
  private cache = new Map<string, HostSession>();
  /** Active streaming sessions pinned in memory so they are never evicted. */
  private pinned = new Set<string>();
  /** Incremental block flags for cached sessions, avoiding O(blocks) summary scans. */
  private blockMeta = new Map<string, BlockMeta>();
  /** Latest summaries for sessions with uncompacted deltas (not yet in sessions.summary). */
  private deltaSummaries = new Map<string, HostSessionSummary>();
  /** Uncompacted delta count and serialized byte size per session. */
  private pendingDeltas = new Map<string, { count: number; bytes: number }>();
  /** Sessions `recovery` found without a complete summary, which wait for
   * `fillSummaries`, with the summary if a list already needed it. A save
   * writes a newer one, so it takes the session out. */
  private unfilled = new Map<string, HostSessionSummary | undefined>();
  /** Sessions whose snapshot could not be read, so each is logged once. */
  private damaged = new Set<string>();
  /** Told the session ID after every save, so watchers can wake. */
  readonly saved = new Set<(sessionId: string) => void>();

  // Cached prepared statements for hot read/write paths.
  private readonly stmtSelectSession: StatementSync;
  private readonly stmtSelectDeltas: StatementSync;
  private readonly stmtDeltaSessionIds: StatementSync;
  private readonly stmtUpsertSession: StatementSync;
  private readonly stmtUpdateSummary: StatementSync;
  private readonly stmtInsertDelta: StatementSync;
  private readonly stmtDeleteDeltasUpTo: StatementSync;
  private readonly stmtDeleteAllDeltas: StatementSync;
  private readonly stmtInsertEvent: StatementSync;
  private readonly stmtPruneEvents: StatementSync;
  private readonly stmtSelectEvents: StatementSync;
  private readonly stmtSelectSummariesByProject: StatementSync;
  private readonly stmtSelectAllSummaries: StatementSync;
  private readonly stmtSelectProjectIds: StatementSync;
  private readonly stmtSelectRecentSummariesByProject: StatementSync;
  private readonly stmtSelectRunningSummaries: StatementSync;
  private readonly stmtSelectUnreadSummaries: StatementSync;
  private readonly stmtSelectSummaryPageByProject: StatementSync;
  private readonly stmtSelectSummaryPageByProjectSince: StatementSync;
  private readonly stmtSelectUnindexedSummariesByProject: StatementSync;
  private readonly stmtSelectUnindexedSummaries: StatementSync;
  private readonly stmtSelectSessionIdsByProject: StatementSync;
  private readonly stmtSelectAllSessionIds: StatementSync;

  constructor(path: string) {
    this.attachmentDir = join(dirname(path), "attachments");
    this.db = new DatabaseSync(path);
    this.db.exec(`PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, cwd TEXT NOT NULL UNIQUE, name TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), snapshot TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS session_deltas (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE IF NOT EXISTS receipts (id TEXT PRIMARY KEY, signature TEXT NOT NULL, receipt TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS events (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE IF NOT EXISTS devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL UNIQUE);`);
    const columns = this.db.prepare("PRAGMA table_info(sessions)").all();
    if (!columns.some((column) => column.name === "summary"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN summary TEXT");
    if (!columns.some((column) => column.name === "snapshot_revision"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN snapshot_revision INTEGER");
    if (!columns.some((column) => column.name === "updated_at"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN updated_at INTEGER");
    if (!columns.some((column) => column.name === "archived"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN archived INTEGER");
    if (!columns.some((column) => column.name === "draft"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN draft INTEGER");
    if (!columns.some((column) => column.name === "status"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN status TEXT");
    if (!columns.some((column) => column.name === "unread"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN unread INTEGER");
    this.db.exec(`
      UPDATE sessions
      SET
        updated_at = json_extract(summary, '$.updatedAt'),
        archived = CASE WHEN COALESCE(json_extract(summary, '$.archived'), 0) THEN 1 ELSE 0 END,
        draft = CASE WHEN COALESCE(json_extract(summary, '$.draftOnly'), json_extract(summary, '$.draft'), 0) THEN 1 ELSE 0 END,
        status = json_extract(summary, '$.status'),
        unread = CASE WHEN COALESCE(json_extract(summary, '$.unreadReplyId'), '') != '' THEN 1 ELSE 0 END
      WHERE summary IS NOT NULL
        AND json_valid(summary)
        AND (updated_at IS NULL OR archived IS NULL OR draft IS NULL OR status IS NULL OR unread IS NULL);
      CREATE INDEX IF NOT EXISTS idx_sessions_project_recent
        ON sessions(project_id, archived, draft, updated_at DESC);
      CREATE INDEX IF NOT EXISTS idx_sessions_project_id
        ON sessions(project_id);
      CREATE INDEX IF NOT EXISTS idx_sessions_running
        ON sessions(updated_at DESC) WHERE status = 'running';
      CREATE INDEX IF NOT EXISTS idx_sessions_unread
        ON sessions(project_id)
        WHERE unread = 1 AND archived = 0 AND draft = 0;
      CREATE INDEX IF NOT EXISTS idx_sessions_unindexed
        ON sessions(project_id)
        WHERE updated_at IS NULL OR archived IS NULL OR draft IS NULL OR status IS NULL OR unread IS NULL;
    `);
    // Older hosts update snapshot and summary but leave snapshot_revision
    // untouched. Allow a clean downgrade, never a write over a pending log.
    this.db.exec(`
      CREATE TRIGGER IF NOT EXISTS protect_pending_snapshot BEFORE UPDATE OF snapshot ON sessions
      WHEN EXISTS (SELECT 1 FROM session_deltas WHERE session_id=OLD.id)
      BEGIN SELECT RAISE(ABORT, 'Recover pending session deltas with a newer host first'); END;
      CREATE TRIGGER IF NOT EXISTS legacy_snapshot_revision AFTER UPDATE OF snapshot ON sessions
      WHEN NEW.snapshot_revision = OLD.snapshot_revision AND NEW.summary IS NOT OLD.summary
      BEGIN UPDATE sessions SET snapshot_revision=NULL WHERE id=NEW.id; END;
    `);
    this.db
      .prepare("INSERT OR IGNORE INTO metadata VALUES ('environmentId', ?)")
      .run(randomUUID());
    this.environmentId = String(
      this.db
        .prepare("SELECT value FROM metadata WHERE key='environmentId'")
        .get()!.value,
    );

    this.stmtSelectSession = this.db.prepare(
      "SELECT snapshot, project_id, snapshot_revision, (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head FROM sessions WHERE id=?",
    );
    this.stmtSelectDeltas = this.db.prepare(
      "SELECT revision, payload FROM session_deltas WHERE session_id=? ORDER BY revision",
    );
    this.stmtDeltaSessionIds = this.db.prepare(
      "SELECT DISTINCT session_id FROM session_deltas",
    );
    this.stmtUpsertSession = this.db.prepare(
      "INSERT INTO sessions (id, project_id, snapshot, summary, snapshot_revision, updated_at, archived, draft, status, unread) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot, summary=excluded.summary, snapshot_revision=excluded.snapshot_revision, updated_at=excluded.updated_at, archived=excluded.archived, draft=excluded.draft, status=excluded.status, unread=excluded.unread",
    );
    this.stmtUpdateSummary = this.db.prepare(
      "UPDATE sessions SET summary=?, updated_at=?, archived=?, draft=?, status=?, unread=? WHERE id=?",
    );
    this.stmtInsertDelta = this.db.prepare(
      "INSERT INTO session_deltas (session_id, revision, payload) VALUES (?, ?, ?)",
    );
    this.stmtDeleteDeltasUpTo = this.db.prepare(
      "DELETE FROM session_deltas WHERE session_id=? AND revision<=?",
    );
    this.stmtDeleteAllDeltas = this.db.prepare(
      "DELETE FROM session_deltas WHERE session_id=?",
    );
    this.stmtInsertEvent = this.db.prepare(
      "INSERT INTO events VALUES (?, ?, ?)",
    );
    this.stmtPruneEvents = this.db.prepare(
      "DELETE FROM events WHERE session_id=? AND revision<?",
    );
    this.stmtSelectEvents = this.db.prepare(
      "SELECT revision, payload FROM events WHERE session_id=? AND revision>? ORDER BY revision",
    );
    const summaries = `SELECT id, summary, snapshot_revision,
      (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head,
      EXISTS (SELECT 1 FROM session_deltas WHERE session_id=sessions.id) AS pending
      FROM sessions`;
    this.stmtSelectSummariesByProject = this.db.prepare(
      `${summaries} WHERE project_id=?`,
    );
    this.stmtSelectAllSummaries = this.db.prepare(summaries);
    this.stmtSelectProjectIds = this.db.prepare("SELECT id FROM projects");
    this.stmtSelectRecentSummariesByProject = this.db.prepare(
      `${summaries} WHERE project_id=? AND archived=0 AND draft=0 ORDER BY updated_at DESC, rowid LIMIT ? OFFSET ?`,
    );
    this.stmtSelectRunningSummaries = this.db.prepare(
      `${summaries} WHERE status='running' AND archived=0 AND draft=0 AND updated_at IS NOT NULL ORDER BY updated_at DESC`,
    );
    this.stmtSelectUnreadSummaries = this.db.prepare(
      `${summaries} WHERE unread=1 AND archived=0 AND draft=0`,
    );
    this.stmtSelectSummaryPageByProject = this.db.prepare(
      `${summaries} WHERE project_id=? AND archived=0 AND draft=0 ORDER BY updated_at DESC, rowid LIMIT ? OFFSET ?`,
    );
    this.stmtSelectSummaryPageByProjectSince = this.db.prepare(
      `${summaries} WHERE project_id=? AND archived=0 AND draft=0 AND updated_at>=? ORDER BY updated_at DESC, rowid LIMIT ? OFFSET ?`,
    );
    this.stmtSelectUnindexedSummariesByProject = this.db.prepare(
      `${summaries} WHERE project_id=? AND (updated_at IS NULL OR archived IS NULL OR draft IS NULL OR status IS NULL OR unread IS NULL)`,
    );
    this.stmtSelectUnindexedSummaries = this.db.prepare(
      `${summaries} WHERE updated_at IS NULL OR archived IS NULL OR draft IS NULL OR status IS NULL OR unread IS NULL`,
    );
    this.stmtSelectSessionIdsByProject = this.db.prepare(
      "SELECT id FROM sessions WHERE project_id=?",
    );
    this.stmtSelectAllSessionIds = this.db.prepare("SELECT id FROM sessions");
  }

  pin(id: string): void {
    this.pinned.add(id);
  }

  unpin(id: string): void {
    this.pinned.delete(id);
    this.evictUnpinned();
  }

  transaction<T>(fn: () => T): T {
    this.db.exec("BEGIN IMMEDIATE");
    try {
      const value = fn();
      this.db.exec("COMMIT");
      return value;
    } catch (error) {
      this.cache.clear();
      this.blockMeta.clear();
      this.deltaSummaries.clear();
      this.pendingDeltas.clear();
      try {
        this.db.exec("ROLLBACK");
      } catch (rollbackError) {
        console.error("Could not roll back host transaction:", rollbackError);
      }
      throw error;
    }
  }

  project(id: string): HostProject {
    const row = this.db.prepare("SELECT * FROM projects WHERE id=?").get(id);
    if (!row) throw new Error("Project is not registered on this machine");
    return row as unknown as HostProject;
  }

  projects(): HostProject[] {
    return this.db
      .prepare("SELECT * FROM projects ORDER BY name")
      .all() as unknown as HostProject[];
  }

  addProject(cwd: string, name: string): HostProject {
    this.db
      .prepare("INSERT OR IGNORE INTO projects VALUES (?, ?, ?)")
      .run(randomUUID(), cwd, name);
    return this.db
      .prepare("SELECT * FROM projects WHERE cwd=?")
      .get(cwd) as unknown as HostProject;
  }

  private evictUnpinned(): void {
    if (this.cache.size <= CACHED_SESSIONS) return;
    for (const key of this.cache.keys()) {
      if (this.cache.size <= CACHED_SESSIONS) break;
      if (this.pinned.has(key)) continue;
      this.cache.delete(key);
      this.blockMeta.delete(key);
    }
  }

  private remember(value: HostSession, meta?: BlockMeta): HostSession {
    const id = value.session.id;
    this.cache.delete(id);
    this.cache.set(id, value);
    if (meta) this.blockMeta.set(id, meta);
    else if (!this.blockMeta.has(id))
      this.blockMeta.set(id, buildBlockMeta(value.session.blocks));
    this.evictUnpinned();
    return value;
  }

  private readSnapshot(id: string): HostSession | undefined {
    const row = this.stmtSelectSession.get(id);
    if (!row) return undefined;
    const base = parsed<HostSession>(row.snapshot);
    const rows = this.stmtSelectDeltas.all(id);
    if (
      base &&
      validHeader(base, base.session, id, row.project_id) &&
      validBlocks(base.session.blocks) &&
      (row.snapshot_revision === null ||
        row.snapshot_revision === base.revision) &&
      (base.blockRevisions === undefined ||
        (base.blockRevisions &&
          !Array.isArray(base.blockRevisions) &&
          typeof base.blockRevisions === "object" &&
          Object.values(base.blockRevisions).every(
            (stamp) =>
              Number.isSafeInteger(stamp) &&
              stamp >= 0 &&
              stamp <= base.revision,
          )))
    ) {
      const value = rows.length ? applyDeltas(base, rows) : base;
      // Every save also appends an event in the same transaction. Its last
      // revision survives pruning even when the whole delta log is lost.
      if (
        value &&
        (value.revision === row.head ||
          (row.head === null && row.snapshot_revision === null && !rows.length))
      ) {
        if (rows.length)
          this.pendingDeltas.set(id, {
            count: rows.length,
            bytes: rows.reduce(
              (sum, r) => sum + Buffer.byteLength(String(r.payload)),
              0,
            ),
          });
        return value;
      }
    }
    if (!this.damaged.has(id))
      console.error(
        `Session ${id} is damaged and was skipped. Its data was not changed.`,
      );
    this.damaged.add(id);
    this.cache.delete(id);
    this.blockMeta.delete(id);
    this.pendingDeltas.delete(id);
    this.deltaSummaries.delete(id);
    this.unfilled.delete(id);
    return undefined;
  }

  private find(id: string): HostSession | undefined {
    const cached = this.cache.get(id);
    if (cached) return this.remember(cached, this.blockMeta.get(id));
    const loaded = this.damaged.has(id) ? undefined : this.readSnapshot(id);
    if (this.damaged.has(id)) throw new Error("Session is damaged");
    return loaded ? this.remember(loaded) : undefined;
  }

  session(id: string): HostSession {
    const value = this.find(id);
    if (!value) throw new Error("Session not found on this machine");
    return value;
  }

  /** The session, or undefined when its row is gone or damaged. A damaged row
   * is logged and kept as it is, so it never affects other sessions. */
  readable(id: string): HostSession | undefined {
    if (this.damaged.has(id)) return undefined;
    return this.cache.get(id) ?? this.readSnapshot(id);
  }

  /** Unsent draft blocks must never form a turn in the phone transcript. */
  mobileBlocks(value: HostSession): Block[] {
    const { id, blocks } = value.session;
    if (
      this.cache.get(id) === value &&
      this.blockMeta.get(id)?.draftBlockIds.size === 0
    )
      return blocks;
    return blocks.filter((block) => !block.draft);
  }

  /** Pending approval blocks for `value`, using the incremental `blockMeta`
   * index when `value` is the cached snapshot to avoid scanning all blocks. */
  pendingApprovalBlocks(value: HostSession): Block[] {
    const id = value.session.id;
    const meta =
      this.cache.get(id) === value ? this.blockMeta.get(id) : undefined;
    if (!meta)
      return value.session.blocks.filter((block) =>
        Boolean(block.approval && !block.approval.decided),
      );
    const pendingIds = meta.pendingApprovalIds;
    if (pendingIds.size === 0) return [];
    const blocks = value.session.blocks;
    const pending: Block[] = [];
    for (let i = blocks.length - 1; i >= 0; i--) {
      const block = blocks[i];
      if (pendingIds.has(block.id)) {
        pending.push(block);
        if (pending.length === pendingIds.size) break;
      }
    }
    pending.reverse();
    return pending;
  }

  private hydrateSummary(row: Record<string, unknown>): HostSessionSummary[] {
    const id = String(row.id);
    const liveSummary = this.deltaSummaries.get(id);
    if (liveSummary) return [liveSummary];
    const cached = parsed<HostSessionSummary>(row.summary);
    const hasDeltas = needsReplay(row, cached);
    if (!hasDeltas) {
      if (cached && complete(cached))
        return cached.status === "running" && this.damaged.has(id)
          ? // Recovery could not end this turn, but no provider is running it.
            [{ ...cached, status: "interrupted" }]
          : [cached];
    }
    const waiting = this.unfilled.get(id);
    if (waiting) return [waiting];
    const snapshot = this.readable(id);
    if (!snapshot) return [];
    const fresh = summary(snapshot);
    // After an upgrade every session can need this. A list must not wait for
    // all those writes; `fillSummaries` makes them.
    if (this.unfilled.has(id)) this.unfilled.set(id, fresh);
    else if (!hasDeltas) this.writeSummary(id, fresh);
    return [fresh];
  }

  private writeSummary(id: string, value: HostSessionSummary): void {
    const idx = summaryIndexValues(value);
    this.stmtUpdateSummary.run(
      JSON.stringify(value),
      idx.updatedAt,
      idx.archived,
      idx.draft,
      idx.status,
      idx.unread,
      id,
    );
  }

  /** Latest summaries for all sessions with uncompacted deltas (in-memory or on-disk). */
  private liveDeltaSummaries(): Map<string, HostSessionSummary> {
    const live = new Map<string, HostSessionSummary>(this.deltaSummaries);
    for (const row of this.stmtDeltaSessionIds.all()) {
      const id = String(row.session_id);
      if (live.has(id) || this.damaged.has(id)) continue;
      const snapshot = this.readable(id);
      if (!snapshot) continue;
      const fresh = summary(snapshot);
      this.deltaSummaries.set(id, fresh);
      live.set(id, fresh);
    }
    return live;
  }

  summaries(projectId: string): HostSessionSummary[] {
    return this.stmtSelectSummariesByProject
      .all(projectId)
      .flatMap((row) => this.hydrateSummary(row))
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  allSummaries(): HostSessionSummary[] {
    return this.stmtSelectAllSummaries
      .all()
      .flatMap((row) => this.hydrateSummary(row))
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  // The legacy stable sort preserves table order for equal timestamps.
  // Restore that order when combining separate queries and live deltas.
  private sortMerged(entries: HostSessionSummary[]): void {
    const positions = new Map<string, number>();
    let lookup: StatementSync | undefined;
    const position = (id: string) => {
      let value = positions.get(id);
      if (value === undefined) {
        lookup ??= this.db.prepare("SELECT rowid FROM sessions WHERE id=?");
        value = Number(lookup.get(id)?.rowid);
        positions.set(id, value);
      }
      return value;
    };
    entries.sort(
      (a, b) => b.updatedAt - a.updatedAt || position(a.id) - position(b.id),
    );
  }

  /** Bounded workspace summary query: all non-archived, non-draft-only running
   * sessions plus up to `perProjectLimit` most recently updated sessions per
   * project, merged with any uncompacted delta summaries and legacy unindexed
   * rows. Returned newest first. */
  recentWorkspaceSummaries(perProjectLimit: number): HostSessionSummary[] {
    const cap = Math.max(0, Math.floor(perProjectLimit));
    const liveDeltas = this.liveDeltaSummaries();
    const deltaCountByProject = new Map<string, number>();
    for (const entry of liveDeltas.values()) {
      deltaCountByProject.set(
        entry.projectId,
        (deltaCountByProject.get(entry.projectId) ?? 0) + 1,
      );
    }

    const candidates = new Map<string, HostSessionSummary>();

    if (cap > 0) {
      for (const projectRow of this.stmtSelectProjectIds.all()) {
        const projectId = String(projectRow.id);
        const batchSize = cap + (deltaCountByProject.get(projectId) ?? 0);
        let offset = 0;
        let validDbCount = 0;
        while (validDbCount < cap) {
          const rows = this.stmtSelectRecentSummariesByProject.all(
            projectId,
            batchSize,
            offset,
          );
          for (const row of rows) {
            const hydrated = this.hydrateSummary(row);
            for (const entry of hydrated) {
              candidates.set(entry.id, entry);
              if (
                !liveDeltas.has(entry.id) &&
                isListedWorkspaceSummary(entry)
              ) {
                validDbCount++;
              }
            }
          }
          if (rows.length < batchSize) break;
          offset += rows.length;
        }
      }
    }

    for (const row of this.stmtSelectRunningSummaries.all()) {
      for (const entry of this.hydrateSummary(row))
        candidates.set(entry.id, entry);
    }

    for (const row of this.stmtSelectUnindexedSummaries.all()) {
      for (const entry of this.hydrateSummary(row))
        candidates.set(entry.id, entry);
    }

    for (const [id, entry] of liveDeltas) {
      candidates.set(id, entry);
    }

    const sorted: HostSessionSummary[] = [];
    for (const entry of candidates.values()) {
      if (isListedWorkspaceSummary(entry)) sorted.push(entry);
    }
    this.sortMerged(sorted);

    const perProject = new Map<string, number>();
    return sorted.filter((entry) => {
      const count = (perProject.get(entry.projectId) ?? 0) + 1;
      perProject.set(entry.projectId, count);
      return count <= cap || entry.status === "running";
    });
  }

  /** Counts non-archived, non-draft-only sessions with an unread settled reply
   * per project using the partial `idx_sessions_unread` index, merged with any
   * uncompacted delta summaries and legacy unindexed rows. */
  unreadCountsByProject(): Map<string, number> {
    const liveDeltas = this.liveDeltaSummaries();
    const candidates = new Map<string, HostSessionSummary>();

    for (const row of this.stmtSelectUnreadSummaries.all()) {
      for (const entry of this.hydrateSummary(row))
        candidates.set(entry.id, entry);
    }

    for (const row of this.stmtSelectUnindexedSummaries.all()) {
      for (const entry of this.hydrateSummary(row))
        candidates.set(entry.id, entry);
    }

    for (const [id, entry] of liveDeltas) {
      candidates.set(id, entry);
    }

    const counts = new Map<string, number>();
    for (const entry of candidates.values()) {
      if (isListedWorkspaceSummary(entry) && entry.unreadReplyId) {
        counts.set(entry.projectId, (counts.get(entry.projectId) ?? 0) + 1);
      }
    }
    return counts;
  }

  /** Paginated per-project summary query with SQLite index pushdown for
   * archived/draft/since/ordering/limit/offset and exact delta merge. */
  sessionPageSummaries(
    projectId: string,
    options: SessionPageOptions,
  ): SessionPageResult {
    const offset = Math.max(0, Math.floor(options.offset ?? 0));
    const limit = Math.max(1, Math.floor(options.limit));
    const since = options.since && options.since > 0 ? options.since : 0;
    const hidden =
      options.hiddenHarnesses && options.hiddenHarnesses.length > 0
        ? new Set(options.hiddenHarnesses)
        : undefined;
    const query = (options.query ?? "").trim().toLowerCase();
    const match = options.match;

    const liveDeltas = this.liveDeltaSummaries();
    const projectDeltas: HostSessionSummary[] = [];
    for (const entry of liveDeltas.values()) {
      if (entry.projectId === projectId) projectDeltas.push(entry);
    }
    const unindexedRows =
      this.stmtSelectUnindexedSummariesByProject.all(projectId);

    const matchesEntry = (entry: HostSessionSummary): boolean => {
      if (!isListedWorkspaceSummary(entry)) return false;
      if (since > 0 && entry.updatedAt < since) return false;
      if (hidden?.has(entry.harness)) return false;
      if (match) return match(entry);
      if (query) {
        return [entry.title, entry.model ?? "", entry.branch ?? ""].some(
          (value) => value.toLowerCase().includes(query),
        );
      }
      return true;
    };

    const queryPage = (pageLimit: number, pageOffset: number) =>
      since > 0
        ? this.stmtSelectSummaryPageByProjectSince.all(
            projectId,
            since,
            pageLimit,
            pageOffset,
          )
        : this.stmtSelectSummaryPageByProject.all(
            projectId,
            pageLimit,
            pageOffset,
          );

    // Fast path: direct SQLite LIMIT/OFFSET pushdown when no post-filter,
    // no project deltas, and no unindexed legacy rows exist.
    if (
      !hidden &&
      !query &&
      !match &&
      // Skipped damaged rows before the requested page shift its offset.
      (offset === 0 || this.damaged.size === 0) &&
      projectDeltas.length === 0 &&
      unindexedRows.length === 0
    ) {
      const rows = queryPage(limit + 1, offset);
      const hydrated: HostSessionSummary[] = [];
      let allClean = true;
      for (const row of rows) {
        const items = this.hydrateSummary(row);
        if (items.length !== 1 || !matchesEntry(items[0])) {
          allClean = false;
          break;
        }
        hydrated.push(items[0]);
      }
      if (allClean) {
        const hasMore = hydrated.length > limit;
        return {
          summaries: hasMore ? hydrated.slice(0, limit) : hydrated,
          hasMore,
        };
      }
    }

    // Bounded general path: merge unindexed rows + live deltas and scan
    // SQLite in indexed batches until we have guaranteed the exact page.
    const overrideMap = new Map<string, HostSessionSummary>();
    for (const row of unindexedRows) {
      for (const entry of this.hydrateSummary(row))
        overrideMap.set(entry.id, entry);
    }
    for (const entry of projectDeltas) {
      overrideMap.set(entry.id, entry);
    }
    const matchingOverrides: HostSessionSummary[] = [];
    for (const entry of overrideMap.values()) {
      if (matchesEntry(entry)) matchingOverrides.push(entry);
    }

    const needed = offset + limit + 1;
    const batchSize = Math.max(limit + 1, 64);
    const dbMatches: HostSessionSummary[] = [];
    let sqlOffset = 0;

    while (true) {
      const rows = queryPage(batchSize, sqlOffset);
      if (rows.length === 0) break;
      let lastDbUpdatedAt = Number.POSITIVE_INFINITY;
      for (const row of rows) {
        const id = String(row.id);
        if (overrideMap.has(id)) continue;
        for (const entry of this.hydrateSummary(row)) {
          if (entry.updatedAt < lastDbUpdatedAt)
            lastDbUpdatedAt = entry.updatedAt;
          if (matchesEntry(entry)) dbMatches.push(entry);
        }
      }
      if (rows.length < batchSize) break;

      let overridesAtOrAbove = 0;
      for (const entry of matchingOverrides) {
        if (entry.updatedAt >= lastDbUpdatedAt) overridesAtOrAbove++;
      }
      if (dbMatches.length + overridesAtOrAbove >= needed) break;
      sqlOffset += rows.length;
    }

    const merged = [...dbMatches, ...matchingOverrides];
    this.sortMerged(merged);
    const page = merged.slice(offset, offset + limit);
    return {
      summaries: page,
      hasMore: offset + page.length < merged.length,
    };
  }

  /** What startup needs of every readable session, newest first, without
   * loading transcripts. Writes nothing: summaries that are missing, damaged
   * or from an older host are left for `fillSummaries`. */
  recovery(): SessionRecovery[] {
    const fields = this.db.prepare(
      `SELECT id, snapshot->>'$.status' AS status, snapshot->>'$.updatedAt' AS updatedAt,
        snapshot->>'$.session.harness' AS harness, snapshot->>'$.session.cwd' AS cwd,
        snapshot->>'$.session.providerSessionId' AS providerSessionId
       FROM sessions WHERE id=? AND json_valid(snapshot)`,
    );
    return this.stmtSelectAllSummaries
      .all()
      .flatMap((row): SessionRecovery[] => {
        const id = String(row.id);
        const cached = parsed<HostSessionSummary>(row.summary);
        if (needsReplay(row, cached)) {
          const value = this.readable(id);
          if (!value) return [];
          const fresh = summary(value);
          this.unfilled.set(id, fresh);
          return [fresh as SessionRecovery];
        }
        if (!cached || !complete(cached)) this.unfilled.set(id, undefined);
        if (cached && recoverable(cached)) return [cached];
        const stored = fields.get(id) as SessionRecovery | undefined;
        if (stored && recoverable(stored)) return [stored];
        const value = this.readable(id);
        return value ? [summary(value) as SessionRecovery] : [];
      })
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  /** Writes summaries that `recovery` found incomplete, for about `budget` ms.
   * Returns whether any are left. */
  fillSummaries(budget: number): boolean {
    const until = performance.now() + budget;
    const done: string[] = [];
    this.transaction(() => {
      for (const [id, known] of this.unfilled) {
        const value = known ? undefined : this.readable(id);
        const fresh = known ?? (value && summary(value));
        if (fresh) this.writeSummary(id, fresh);
        done.push(id);
        if (performance.now() >= until) break;
      }
    });
    for (const id of done) this.unfilled.delete(id);
    return this.unfilled.size > 0;
  }

  sync(id: string, revision?: number): SessionSync {
    const value = this.session(id);
    const { blockRevisions, ...snapshot } = value;
    if (revision === value.revision) return { kind: "unchanged", revision };
    if (revision === undefined || revision > value.revision || !blockRevisions)
      return { kind: "snapshot", value: snapshot };
    const {
      session: { blocks, ...session },
      ...rest
    } = snapshot;
    return {
      kind: "delta",
      base: revision,
      value: { ...rest, session },
      blockIds: blocks.map((block) => block.id),
      blocks: blocks.filter(
        (block) => (blockRevisions[block.id] ?? value.revision) > revision,
      ),
    };
  }

  sessions(projectId?: string): HostSession[] {
    const rows = projectId
      ? this.stmtSelectSessionIdsByProject.all(projectId)
      : this.stmtSelectAllSessionIds.all();
    return rows
      .flatMap((row) => this.readable(String(row.id)) ?? [])
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  /** Atomically compacts any sessions with uncompacted deltas into full snapshots. */
  compactPending(): void {
    const ids = this.stmtDeltaSessionIds
      .all()
      .map((row) => String(row.session_id));
    if (!ids.length) return;
    this.transaction(() => {
      for (const id of ids) {
        if (this.damaged.has(id)) continue;
        const current = this.readSnapshot(id);
        if (!current) continue;
        const meta =
          this.blockMeta.get(id) ?? buildBlockMeta(current.session.blocks);
        const freshSummary = summaryWithMeta(current, meta);
        const idx = summaryIndexValues(freshSummary);
        this.stmtDeleteDeltasUpTo.run(id, current.revision);
        this.stmtUpsertSession.run(
          id,
          current.projectId,
          JSON.stringify(current),
          JSON.stringify(freshSummary),
          current.revision,
          idx.updatedAt,
          idx.archived,
          idx.draft,
          idx.status,
          idx.unread,
        );

        this.pendingDeltas.delete(id);
        this.deltaSummaries.delete(id);
        this.unfilled.delete(id);
      }
    });
  }

  /** Returns the saved value, stamped with per-block change revisions. */
  save(input: HostSession, event: unknown, options?: SaveOptions): HostSession {
    if (!this.db.isTransaction)
      return this.transaction(() => this.save(input, event, options));
    const id = input.session.id;
    const previous = this.find(id);
    if (previous && input.revision !== previous.revision + 1)
      throw new Error("Non-contiguous session revision");
    const diff = diffBlocks(previous, input, true);
    const value: HostSession = {
      ...input,
      // Older snapshots have no creation time. Preserve their last recorded
      // timestamp when they are first written by this version of the host.
      createdAt:
        input.createdAt ??
        previous?.createdAt ??
        previous?.updatedAt ??
        input.updatedAt,
      blockRevisions: diff.blockRevisions,
    };
    const prevMeta = previous ? this.blockMeta.get(id) : undefined;
    const nextMeta = prevMeta
      ? updateBlockMeta(prevMeta, diff.changedBlocks, diff.removedIds)
      : buildBlockMeta(value.session.blocks);
    const nextSummary = summaryWithMeta(value, nextMeta);

    let wroteDelta = false;
    if (options?.incremental && previous) {
      const {
        blockRevisions: _revs,
        session: fullSession,
        ...hostHeader
      } = value;
      const { blocks: allBlocks, ...sessionHeader } = fullSession;
      const deltaPayload: SessionDeltaPayload = {
        host: hostHeader,
        session: sessionHeader,
        blocks: diff.changedBlocks,
        ...(diff.orderChanged
          ? { blockIds: allBlocks.map((block) => block.id) }
          : {}),
      };
      const deltaJson = JSON.stringify(deltaPayload);
      const stats = this.pendingDeltas.get(id) ?? { count: 0, bytes: 0 };
      const nextCount = stats.count + 1;
      const nextBytes = stats.bytes + Buffer.byteLength(deltaJson);
      if (nextCount < COMPACT_DELTA_COUNT && nextBytes < COMPACT_DELTA_BYTES) {
        this.stmtInsertDelta.run(id, value.revision, deltaJson);
        this.pendingDeltas.set(id, { count: nextCount, bytes: nextBytes });
        this.deltaSummaries.set(id, nextSummary);
        wroteDelta = true;
      }
    }

    if (!wroteDelta) {
      // Validate a pending log before replacing it, even on a cache hit.
      if (previous && this.pendingDeltas.has(id)) {
        const persisted = this.readSnapshot(id);
        if (persisted?.revision !== previous.revision)
          throw new Error("Cannot compact a damaged or changed session");
        this.stmtDeleteDeltasUpTo.run(id, previous.revision);
      }
      const idx = summaryIndexValues(nextSummary);
      this.stmtUpsertSession.run(
        id,
        value.projectId,
        JSON.stringify(value),
        JSON.stringify(nextSummary),
        value.revision,
        idx.updatedAt,
        idx.archived,
        idx.draft,
        idx.status,
        idx.unread,
      );
      this.pendingDeltas.delete(id);
      this.deltaSummaries.delete(id);
    }

    this.unfilled.delete(id);
    this.stmtInsertEvent.run(id, value.revision, JSON.stringify(event));
    this.stmtPruneEvents.run(id, value.revision - 2_000);
    const saved = this.remember(value, nextMeta);
    for (const listener of this.saved) listener(saved.session.id);
    return saved;
  }

  updateSession(
    id: string,
    patch: {
      title?: string;
      archived?: boolean;
      pinned?: boolean;
      linkedWorkItem?: LinkedWorkItem | null;
    },
  ): HostSessionSummary {
    return this.transaction(() => {
      const current = this.session(id);
      if (
        patch.title !== undefined &&
        (!patch.title.trim() || patch.title.length > 200)
      )
        throw new Error("Invalid session title");
      const next = this.save(
        {
          ...current,
          revision: current.revision + 1,
          archived: patch.archived ?? current.archived,
          pinned: patch.pinned ?? current.pinned,
          session: {
            ...current.session,
            ...(patch.title === undefined ? {} : { title: patch.title.trim() }),
            ...(patch.linkedWorkItem === undefined
              ? {}
              : { linkedWorkItem: patch.linkedWorkItem ?? undefined }),
          },
        },
        { type: "session.metadata", patch },
      );
      return summary(next);
    });
  }

  deleteSession(id: string): void {
    this.transaction(() => {
      const current = this.session(id);
      if (current.status === "running")
        throw new Error("Stop this session before deleting it");
      this.stmtDeleteAllDeltas.run(id);
      this.db.prepare("DELETE FROM events WHERE session_id=?").run(id);
      this.db.prepare("DELETE FROM sessions WHERE id=?").run(id);
      this.cache.delete(id);
      this.pinned.delete(id);
      this.blockMeta.delete(id);
      this.deltaSummaries.delete(id);
      this.pendingDeltas.delete(id);
      this.unfilled.delete(id);
    });
  }

  receipt(id: string, signature: string): CommandReceipt | undefined {
    const row = this.db.prepare("SELECT * FROM receipts WHERE id=?").get(id);
    if (!row) return undefined;
    if (row.signature !== signature)
      throw new Error("Command ID was already used with a different payload");
    return JSON.parse(String(row.receipt)) as CommandReceipt;
  }

  recordReceipt(signature: string, receipt: CommandReceipt): void {
    this.db
      .prepare("INSERT INTO receipts VALUES (?, ?, ?)")
      .run(receipt.commandId, signature, JSON.stringify(receipt));
  }

  events(
    id: string,
    after: number,
  ): { snapshot?: HostSession; events?: unknown[]; revision: number } {
    const snapshot = this.session(id);
    const rows = this.stmtSelectEvents.all(id, after);
    if (
      after > snapshot.revision ||
      (after < snapshot.revision && Number(rows[0]?.revision) !== after + 1)
    ) {
      return { snapshot, revision: snapshot.revision };
    }
    return {
      events: rows.map((row) => ({
        revision: row.revision,
        event: JSON.parse(String(row.payload)),
      })),
      revision: snapshot.revision,
    };
  }

  issueDevice(name: string): { id: string; token: string } {
    const id = randomUUID();
    const token = randomBytes(32).toString("base64url");
    this.db
      .prepare("INSERT INTO devices VALUES (?, ?, ?)")
      .run(id, name, this.hash(token));
    return { id, token };
  }

  revokeDevice(id: string): boolean {
    return (
      Number(
        this.db.prepare("DELETE FROM devices WHERE id=?").run(id).changes,
      ) > 0
    );
  }

  /** Lets a desktop revoke only the credential it is using. */
  revokeToken(token: string): boolean {
    return (
      Number(
        this.db
          .prepare("DELETE FROM devices WHERE hash=?")
          .run(this.hash(token)).changes,
      ) > 0
    );
  }

  authenticated(token: string): boolean {
    return !!this.db
      .prepare("SELECT id FROM devices WHERE hash=?")
      .get(this.hash(token));
  }

  /** What the device with this token calls itself. */
  deviceName(token: string): string | undefined {
    const row = this.db
      .prepare("SELECT name FROM devices WHERE hash=?")
      .get(this.hash(token));
    return row ? String(row.name) : undefined;
  }

  /** What a command already did, whatever it was; undefined if it never ran here. */
  accepted(id: string): CommandReceipt | undefined {
    const row = this.db
      .prepare("SELECT receipt FROM receipts WHERE id=?")
      .get(id);
    return row
      ? (JSON.parse(String(row.receipt)) as CommandReceipt)
      : undefined;
  }

  private hash(token: string): string {
    return createHash("sha256").update(token).digest("hex");
  }
  close(): void {
    this.db.close();
  }
}

/** The object in a JSON column, or undefined when it is missing or damaged. */
function parsed<T>(raw: unknown): T | undefined {
  try {
    const value: unknown = JSON.parse(String(raw));
    return value && typeof value === "object" ? (value as T) : undefined;
  } catch {
    return undefined;
  }
}

function isListedWorkspaceSummary(value: HostSessionSummary): boolean {
  return !value.archived && !(value.draftOnly ?? value.draft);
}

function summaryIndexValues(value: HostSessionSummary): {
  updatedAt: number;
  archived: number;
  draft: number;
  status: HostSessionSummary["status"];
  unread: number;
} {
  return {
    updatedAt: value.updatedAt,
    archived: value.archived ? 1 : 0,
    draft: (value.draftOnly ?? value.draft) ? 1 : 0,
    status: value.status,
    unread: value.unreadReplyId ? 1 : 0,
  };
}

function needsReplay(
  row: Record<string, unknown>,
  cached?: HostSessionSummary,
): boolean {
  // Legacy snapshots have no marker. A legacy summary may be missing too.
  const revision = row.snapshot_revision ?? cached?.revision;
  return (
    Boolean(row.pending) || (revision !== undefined && revision !== row.head)
  );
}

function validHeader(
  host: SessionDeltaPayload["host"],
  session: SessionDeltaPayload["session"],
  id: string,
  project: unknown,
): boolean {
  return (
    host?.projectId === project &&
    Number.isSafeInteger(host.revision) &&
    host.revision >= 0 &&
    ["idle", "running", "interrupted"].includes(host.status) &&
    Number.isFinite(host.updatedAt) &&
    session?.id === id &&
    typeof session.cwd === "string" &&
    typeof session.harness === "string" &&
    typeof session.title === "string" &&
    typeof session.model === "string"
  );
}

function validBlocks(blocks: Block[]): boolean {
  const ids = new Set<string>();
  return (
    Array.isArray(blocks) &&
    blocks.every((b) => {
      if (
        !b ||
        typeof b.id !== "string" ||
        !b.id ||
        ids.has(b.id) ||
        typeof b.role !== "string" ||
        typeof b.text !== "string"
      )
        return false;
      ids.add(b.id);
      return true;
    })
  );
}

function applyDeltas(
  base: HostSession,
  rows: Record<string, unknown>[],
): HostSession | undefined {
  const blocks = base.session.blocks.slice();
  const indexById = new Map<string, number>();
  for (let i = 0; i < blocks.length; i++) indexById.set(blocks[i].id, i);
  let revisions: Record<string, number> = base.blockRevisions
    ? { ...base.blockRevisions }
    : Object.fromEntries(blocks.map((block) => [block.id, base.revision]));
  let current: HostSession = base;

  for (const row of rows) {
    const delta = parsed<SessionDeltaPayload>(row.payload);
    if (
      !delta ||
      !validHeader(
        delta.host,
        delta.session,
        base.session.id,
        base.projectId,
      ) ||
      row.revision !== current.revision + 1 ||
      delta.host.revision !== row.revision ||
      !validBlocks(delta.blocks)
    )
      return undefined;

    if (delta.blockIds === undefined) {
      for (const block of delta.blocks) {
        const idx = indexById.get(block.id);
        if (idx === undefined) {
          indexById.set(block.id, blocks.length);
          blocks.push(block);
        } else {
          blocks[idx] = block;
        }
        revisions[block.id] = delta.host.revision;
      }
    } else {
      if (
        !Array.isArray(delta.blockIds) ||
        !delta.blockIds.every((id) => typeof id === "string")
      )
        return undefined;
      const byId = new Map<string, Block>();
      for (const block of blocks) byId.set(block.id, block);
      for (const block of delta.blocks) byId.set(block.id, block);
      blocks.length = 0;
      indexById.clear();
      const nextRevisions: Record<string, number> = {};
      for (const blockId of delta.blockIds) {
        const block = byId.get(blockId);
        if (!block || indexById.has(blockId)) return undefined;
        indexById.set(blockId, blocks.length);
        blocks.push(block);
        nextRevisions[blockId] = revisions[blockId] ?? delta.host.revision;
      }
      for (const block of delta.blocks) {
        if (!indexById.has(block.id)) return undefined;
        nextRevisions[block.id] = delta.host.revision;
      }
      revisions = nextRevisions;
    }

    current = {
      ...delta.host,
      session: {
        ...delta.session,
        blocks,
      },
      blockRevisions: revisions,
    };
  }

  return {
    ...current,
    session: {
      ...current.session,
      blocks: blocks.slice(),
    },
    blockRevisions: { ...revisions },
  };
}

function recoverable(
  value: Partial<SessionRecovery>,
): value is SessionRecovery {
  return (
    typeof value.id === "string" &&
    typeof value.status === "string" &&
    typeof value.updatedAt === "number" &&
    typeof value.harness === "string" &&
    typeof value.cwd === "string" &&
    value.providerSessionId !== undefined
  );
}

/** Whether a stored summary has every field this version of the host lists. */
function complete(value: HostSessionSummary): boolean {
  return (
    recoverable(value) &&
    !!value.model &&
    value.needsInput !== undefined &&
    value.waiting !== undefined
  );
}

function buildBlockMeta(blocks: Block[]): BlockMeta {
  const pendingApprovalIds = new Set<string>();
  const draftBlockIds = new Set<string>();
  for (const block of blocks) {
    if (block.approval && !block.approval.decided)
      pendingApprovalIds.add(block.id);
    if (block.role === "user" && block.draft) draftBlockIds.add(block.id);
  }
  return { pendingApprovalIds, draftBlockIds };
}

function updateBlockMeta(
  prev: BlockMeta,
  changedBlocks: Block[],
  removedIds: string[],
): BlockMeta {
  let pending = prev.pendingApprovalIds;
  let drafts = prev.draftBlockIds;
  for (const id of removedIds) {
    if (pending.has(id)) {
      if (pending === prev.pendingApprovalIds) pending = new Set(pending);
      pending.delete(id);
    }
    if (drafts.has(id)) {
      if (drafts === prev.draftBlockIds) drafts = new Set(drafts);
      drafts.delete(id);
    }
  }
  for (const block of changedBlocks) {
    const isPending = Boolean(block.approval && !block.approval.decided);
    if (isPending !== pending.has(block.id)) {
      if (pending === prev.pendingApprovalIds) pending = new Set(pending);
      if (isPending) pending.add(block.id);
      else pending.delete(block.id);
    }
    const isDraft = block.role === "user" && Boolean(block.draft);
    if (isDraft !== drafts.has(block.id)) {
      if (drafts === prev.draftBlockIds) drafts = new Set(drafts);
      if (isDraft) drafts.add(block.id);
      else drafts.delete(block.id);
    }
  }
  return { pendingApprovalIds: pending, draftBlockIds: drafts };
}

function summaryWithMeta(
  value: HostSession,
  meta: BlockMeta,
): HostSessionSummary {
  const hasApproval = meta.pendingApprovalIds.size > 0;
  const needsInput =
    !value.session.worktreeRemoved &&
    (hasApproval || value.session.pendingQuestion != null);
  const waiting: "approval" | "question" | null = !needsInput
    ? null
    : hasApproval
      ? "approval"
      : value.session.pendingQuestion != null
        ? "question"
        : null;
  return {
    projectId: value.projectId,
    revision: value.revision,
    runId: value.runId,
    unreadReplyId: value.unreadReplyId ?? null,
    status: value.status,
    updatedAt: value.updatedAt,
    id: value.session.id,
    cwd: value.session.cwd,
    title: value.session.title,
    harness: value.session.harness as RemoteProvider,
    model: value.session.model,
    runtimeMode: value.session.runtimeMode,
    providerSessionId: value.session.providerSessionId ?? null,
    createdAt: value.createdAt ?? value.updatedAt,
    archived: value.archived,
    pinned: value.pinned,
    linkedWorkItem: value.session.linkedWorkItem,
    needsInput,
    waiting,
    draft: meta.draftBlockIds.size > 0,
    draftOnly:
      meta.draftBlockIds.size > 0 &&
      meta.draftBlockIds.size === value.session.blocks.length,
  };
}

export function summary(value: HostSession): HostSessionSummary {
  const needsInput = sessionNeedsInput(value.session);
  const waiting: "approval" | "question" | null = !needsInput
    ? null
    : hasPendingApproval(value.session.blocks)
      ? "approval"
      : value.session.pendingQuestion != null
        ? "question"
        : null;
  return {
    projectId: value.projectId,
    revision: value.revision,
    runId: value.runId,
    unreadReplyId: value.unreadReplyId ?? null,
    status: value.status,
    updatedAt: value.updatedAt,
    id: value.session.id,
    cwd: value.session.cwd,
    title: value.session.title,
    harness: value.session.harness as RemoteProvider,
    model: value.session.model,
    runtimeMode: value.session.runtimeMode,
    providerSessionId: value.session.providerSessionId ?? null,
    createdAt: value.createdAt ?? value.updatedAt,
    archived: value.archived,
    pinned: value.pinned,
    linkedWorkItem: value.session.linkedWorkItem,
    needsInput,
    waiting,
    draftOnly:
      value.session.blocks.length > 0 &&
      value.session.blocks.every(
        (block) => block.role === "user" && block.draft,
      ),
    draft: value.session.blocks.some(
      (block) => block.role === "user" && block.draft,
    ),
  };
}

function blocksEqual(a: Block, b: Block): boolean {
  if (a === b) return true;
  if (a.role !== b.role || a.text !== b.text || a.streaming !== b.streaming)
    return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function diffBlocks(
  previous: HostSession | undefined,
  next: HostSession,
  reusePrevRevs = false,
): BlockDiff {
  const nextBlocks = next.session.blocks;
  if (!previous) {
    const revisions: Record<string, number> = {};
    for (const block of nextBlocks) revisions[block.id] = next.revision;
    return {
      blockRevisions: revisions,
      changedBlocks: nextBlocks,
      removedIds: [],
      orderChanged: true,
    };
  }

  const prevBlocks = previous.session.blocks;
  const prevRevs = previous.blockRevisions;

  // Still O(block count): identity skips deep comparisons, and only changed
  // blocks need serialization for same-order edits and appends.
  if (prevRevs && nextBlocks.length >= prevBlocks.length) {
    let prefixMatches = true;
    const changedBlocks: Block[] = [];
    for (let i = 0; i < prevBlocks.length; i++) {
      const oldBlock = prevBlocks[i];
      const newBlock = nextBlocks[i];
      if (oldBlock === newBlock) continue;
      if (oldBlock.id !== newBlock.id) {
        prefixMatches = false;
        break;
      }
      if (
        prevRevs[newBlock.id] === undefined ||
        !blocksEqual(oldBlock, newBlock)
      )
        changedBlocks.push(newBlock);
    }
    if (prefixMatches) {
      const appended = nextBlocks.length > prevBlocks.length;
      for (let i = prevBlocks.length; i < nextBlocks.length; i++)
        changedBlocks.push(nextBlocks[i]);
      if (changedBlocks.length === 0 && !appended) {
        return {
          blockRevisions: prevRevs,
          changedBlocks,
          removedIds: [],
          orderChanged: false,
        };
      }
      const revisions: Record<string, number> = reusePrevRevs
        ? prevRevs
        : { ...prevRevs };
      for (const block of changedBlocks) revisions[block.id] = next.revision;
      return {
        blockRevisions: revisions,
        changedBlocks,
        removedIds: [],
        // Replay appends new IDs in payload order. Only reorder/removal needs a full list.
        orderChanged: false,
      };
    }
  }

  // General path: blocks removed, reordered, or previous lacked blockRevisions.
  const before = new Map<string, Block>();
  for (const block of prevBlocks) before.set(block.id, block);
  const nextIds = new Set<string>();
  const revisions: Record<string, number> = {};
  const changedBlocks: Block[] = [];
  for (const block of nextBlocks) {
    nextIds.add(block.id);
    const old = before.get(block.id);
    const stamp = prevRevs?.[block.id];
    if (old && stamp !== undefined && blocksEqual(old, block)) {
      revisions[block.id] = stamp;
    } else {
      revisions[block.id] = next.revision;
      changedBlocks.push(block);
    }
  }
  const removedIds: string[] = [];
  for (const block of prevBlocks)
    if (!nextIds.has(block.id)) removedIds.push(block.id);
  const orderChanged =
    removedIds.length > 0 ||
    prevBlocks.length !== nextBlocks.length ||
    prevBlocks.some((block, idx) => nextBlocks[idx]?.id !== block.id);
  return {
    blockRevisions: revisions,
    changedBlocks,
    removedIds,
    orderChanged,
  };
}

/** Unchanged blocks keep their previous stamp. Identity is the fast path;
 * values re-read from disk fall back to a structural comparison. */
export function blockRevisions(
  previous: HostSession | undefined,
  next: HostSession,
): Record<string, number> {
  return diffBlocks(previous, next).blockRevisions;
}

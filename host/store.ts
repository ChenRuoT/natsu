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
  private readonly stmtSelectSessionIdsByProject: StatementSync;
  private readonly stmtSelectAllSessionIds: StatementSync;

  constructor(path: string) {
    this.attachmentDir = join(dirname(path), "attachments");
    this.db = new DatabaseSync(path);
    this.db.exec(`PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, cwd TEXT NOT NULL UNIQUE, name TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), snapshot TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS idx_sessions_project_id ON sessions(project_id);
      CREATE TABLE IF NOT EXISTS session_deltas (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE IF NOT EXISTS receipts (id TEXT PRIMARY KEY, signature TEXT NOT NULL, receipt TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS events (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE IF NOT EXISTS devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL UNIQUE);`);
    const columns = this.db.prepare("PRAGMA table_info(sessions)").all();
    if (!columns.some((column) => column.name === "summary"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN summary TEXT");
    if (!columns.some((column) => column.name === "snapshot_revision"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN snapshot_revision INTEGER");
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
      "INSERT INTO sessions (id, project_id, snapshot, summary, snapshot_revision) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot, summary=excluded.summary, snapshot_revision=excluded.snapshot_revision",
    );
    this.stmtUpdateSummary = this.db.prepare(
      "UPDATE sessions SET summary=? WHERE id=?",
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
    this.stmtUpdateSummary.run(JSON.stringify(value), id);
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
        this.stmtDeleteDeltasUpTo.run(id, current.revision);
        this.stmtUpsertSession.run(
          id,
          current.projectId,
          JSON.stringify(current),
          JSON.stringify(freshSummary),
          current.revision,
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
      this.stmtUpsertSession.run(
        id,
        value.projectId,
        JSON.stringify(value),
        JSON.stringify(nextSummary),
        value.revision,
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

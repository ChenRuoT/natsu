import { createHash, randomBytes, randomUUID } from "node:crypto";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import type {
  CommandReceipt,
  HostProject,
  HostSession,
  HostSessionSummary,
  RemoteProvider,
  SessionSync,
} from "./shared/features/connections/model/protocol";
import type { LinkedWorkItem } from "./shared/features/sessions/model/session";
import {
  hasPendingApproval,
  sessionNeedsInput,
} from "./shared/features/sessions/model/session";

const CACHED_SESSIONS = 32;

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
  /** Sessions `recovery` found without a complete summary, which wait for
   * `fillSummaries`, with the summary if a list already needed it. A save
   * writes a newer one, so it takes the session out. */
  private unfilled = new Map<string, HostSessionSummary | undefined>();
  /** Sessions whose snapshot could not be read, so each is logged once. */
  private damaged = new Set<string>();
  /** Told the session ID after every save, so watchers can wake. */
  readonly saved = new Set<(sessionId: string) => void>();

  constructor(path: string) {
    this.attachmentDir = join(dirname(path), "attachments");
    this.db = new DatabaseSync(path);
    this.db.exec(`PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, cwd TEXT NOT NULL UNIQUE, name TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), snapshot TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS idx_sessions_project_id ON sessions(project_id);
      CREATE TABLE IF NOT EXISTS receipts (id TEXT PRIMARY KEY, signature TEXT NOT NULL, receipt TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS events (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE IF NOT EXISTS devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL UNIQUE);`);
    const columns = this.db.prepare("PRAGMA table_info(sessions)").all();
    if (!columns.some((column) => column.name === "summary"))
      this.db.exec("ALTER TABLE sessions ADD COLUMN summary TEXT");
    this.db
      .prepare("INSERT OR IGNORE INTO metadata VALUES ('environmentId', ?)")
      .run(randomUUID());
    this.environmentId = String(
      this.db
        .prepare("SELECT value FROM metadata WHERE key='environmentId'")
        .get()!.value,
    );
  }

  transaction<T>(fn: () => T): T {
    this.db.exec("BEGIN IMMEDIATE");
    try {
      const value = fn();
      this.db.exec("COMMIT");
      return value;
    } catch (error) {
      this.cache.clear();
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

  private remember(value: HostSession): HostSession {
    this.cache.delete(value.session.id);
    this.cache.set(value.session.id, value);
    if (this.cache.size > CACHED_SESSIONS)
      this.cache.delete(this.cache.keys().next().value!);
    return value;
  }

  private readSnapshot(id: string): HostSession | undefined {
    const row = this.db
      .prepare("SELECT snapshot FROM sessions WHERE id=?")
      .get(id);
    return row ? (JSON.parse(String(row.snapshot)) as HostSession) : undefined;
  }

  private find(id: string): HostSession | undefined {
    const cached = this.cache.get(id);
    if (cached) return this.remember(cached);
    const loaded = this.readSnapshot(id);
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
    const cached = this.cache.get(id);
    if (cached) return cached;
    if (this.damaged.has(id)) return undefined;
    const row = this.db
      .prepare("SELECT snapshot FROM sessions WHERE id=?")
      .get(id);
    if (!row) return undefined;
    const value = parsed<HostSession>(row.snapshot);
    if (
      value?.session?.id === id &&
      Array.isArray(value.session.blocks) &&
      value.session.blocks.every(Boolean)
    )
      return value;
    this.damaged.add(id);
    console.error(
      `Session ${id} is damaged and was skipped. Its data was not changed.`,
    );
    return undefined;
  }

  private hydrateSummary(row: Record<string, unknown>): HostSessionSummary[] {
    const id = String(row.id);
    const cached = parsed<HostSessionSummary>(row.summary);
    if (cached && complete(cached))
      return cached.status === "running" && this.damaged.has(id)
        ? // Recovery could not end this turn, but no provider is running it.
          [{ ...cached, status: "interrupted" }]
        : [cached];
    const waiting = this.unfilled.get(id);
    if (waiting) return [waiting];
    const snapshot = this.readable(id);
    if (!snapshot) return [];
    const fresh = summary(snapshot);
    // After an upgrade every session can need this. A list must not wait for
    // all those writes; `fillSummaries` makes them.
    if (this.unfilled.has(id)) this.unfilled.set(id, fresh);
    else this.writeSummary(id, fresh);
    return [fresh];
  }

  private writeSummary(id: string, value: HostSessionSummary): void {
    this.db
      .prepare("UPDATE sessions SET summary=? WHERE id=?")
      .run(JSON.stringify(value), id);
  }

  summaries(projectId: string): HostSessionSummary[] {
    return this.db
      .prepare("SELECT id, summary FROM sessions WHERE project_id=?")
      .all(projectId)
      .flatMap((row) => this.hydrateSummary(row))
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  allSummaries(): HostSessionSummary[] {
    return this.db
      .prepare("SELECT id, summary FROM sessions")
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
    return this.db
      .prepare("SELECT id, summary FROM sessions")
      .all()
      .flatMap((row): SessionRecovery[] => {
        const id = String(row.id);
        const cached = parsed<HostSessionSummary>(row.summary);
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
      ? this.db
          .prepare("SELECT id FROM sessions WHERE project_id=?")
          .all(projectId)
      : this.db.prepare("SELECT id FROM sessions").all();
    return rows
      .flatMap((row) => this.readable(String(row.id)) ?? [])
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  /** Returns the saved value, stamped with per-block change revisions. */
  save(input: HostSession, event: unknown): HostSession {
    const previous = this.find(input.session.id);
    const value = {
      ...input,
      // Older snapshots have no creation time. Preserve their last recorded
      // timestamp when they are first written by this version of the host.
      createdAt:
        input.createdAt ??
        previous?.createdAt ??
        previous?.updatedAt ??
        input.updatedAt,
      blockRevisions: blockRevisions(previous, input),
    };
    this.db
      .prepare(
        "INSERT INTO sessions (id, project_id, snapshot, summary) VALUES (?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot, summary=excluded.summary",
      )
      .run(
        value.session.id,
        value.projectId,
        JSON.stringify(value),
        JSON.stringify(summary(value)),
      );
    this.unfilled.delete(value.session.id);
    this.db
      .prepare("INSERT INTO events VALUES (?, ?, ?)")
      .run(value.session.id, value.revision, JSON.stringify(event));
    this.db
      .prepare("DELETE FROM events WHERE session_id=? AND revision<?")
      .run(value.session.id, value.revision - 2_000);
    const saved = this.remember(value);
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
      this.db.prepare("DELETE FROM events WHERE session_id=?").run(id);
      this.db.prepare("DELETE FROM sessions WHERE id=?").run(id);
      this.cache.delete(id);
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
    const rows = this.db
      .prepare(
        "SELECT revision, payload FROM events WHERE session_id=? AND revision>? ORDER BY revision",
      )
      .all(id, after);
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
    draft: value.session.blocks.some(
      (block) => block.role === "user" && block.draft,
    ),
  };
}

/** Unchanged blocks keep their previous stamp. Identity is the fast path;
 * values re-read from disk fall back to a structural comparison. */
export function blockRevisions(
  previous: HostSession | undefined,
  next: HostSession,
): Record<string, number> {
  const before = new Map(
    previous?.session.blocks.map((block) => [block.id, block]),
  );
  const revisions: Record<string, number> = {};
  for (const block of next.session.blocks) {
    const old = before.get(block.id);
    const stamp = previous?.blockRevisions?.[block.id];
    revisions[block.id] =
      old &&
      stamp !== undefined &&
      (old === block || JSON.stringify(old) === JSON.stringify(block))
        ? stamp
        : next.revision;
  }
  return revisions;
}

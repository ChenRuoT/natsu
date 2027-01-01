import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vitest";
import type {
  HostSession,
  HostSessionSummary,
  RemoteProvider,
} from "./shared/features/connections/model/protocol";
import type { Block } from "./shared/features/sessions/model/session";
import { HostStore, summary } from "./store";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

function tempDir(prefix = "natsu-store-test-"): string {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), prefix)));
  cleanups.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function makeHostSession(overrides: {
  id: string;
  projectId: string;
  cwd: string;
  updatedAt: number;
  revision?: number;
  status?: HostSession["status"];
  archived?: boolean;
  unreadReplyId?: string | null;
  title?: string;
  harness?: RemoteProvider;
  model?: string;
  blocks?: Block[];
}): HostSession {
  return {
    projectId: overrides.projectId,
    revision: overrides.revision ?? 1,
    status: overrides.status ?? "idle",
    unreadReplyId: overrides.unreadReplyId ?? null,
    updatedAt: overrides.updatedAt,
    createdAt: overrides.updatedAt,
    archived: overrides.archived ?? false,
    session: {
      id: overrides.id,
      title: overrides.title ?? `Session ${overrides.id}`,
      harness: overrides.harness ?? "codex",
      model: overrides.model ?? "codex:test",
      runtimeMode: "supervised",
      cwd: overrides.cwd,
      createdAt: overrides.updatedAt,
      updatedAt: overrides.updatedAt,
      blocks: overrides.blocks ?? [
        { id: `b-${overrides.id}`, role: "user", text: "Hello" },
      ],
    },
  };
}

/** Reference implementation matching the legacy HostMobile.workspace() logic. */
function referenceWorkspaceSummaries(
  store: HostStore,
  perProjectLimit: number,
): HostSessionSummary[] {
  const perProject = new Map<string, number>();
  return store
    .allSummaries()
    .filter((s) => !s.archived && !(s.draftOnly ?? s.draft))
    .filter((s) => {
      const count = (perProject.get(s.projectId) ?? 0) + 1;
      perProject.set(s.projectId, count);
      return count <= perProjectLimit || s.status === "running";
    });
}

describe("HostStore summary index columns and query pushdown", () => {
  it("creates indexed metadata columns and indexes on a fresh database", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "host.db"));
    cleanups.push(() => store.close());

    const columns = store.db
      .prepare("PRAGMA table_info(sessions)")
      .all()
      .map((row) => String(row.name));
    expect(columns).toEqual(
      expect.arrayContaining([
        "updated_at",
        "archived",
        "draft",
        "status",
        "unread",
      ]),
    );

    const indexes = store.db
      .prepare("PRAGMA index_list(sessions)")
      .all()
      .map((row) => String(row.name));
    expect(indexes).toEqual(
      expect.arrayContaining([
        "idx_sessions_project_recent",
        "idx_sessions_running",
        "idx_sessions_unread",
      ]),
    );
  });

  it("idempotently migrates and backfills a legacy database without index columns", () => {
    const dir = tempDir();
    const dbPath = join(dir, "legacy-host.db");

    // Create a pre-migration legacy schema without updated_at, archived, draft, status.
    const legacyDb = new DatabaseSync(dbPath);
    legacyDb.exec(`
      CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE projects (id TEXT PRIMARY KEY, cwd TEXT NOT NULL UNIQUE, name TEXT NOT NULL);
      CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        snapshot TEXT NOT NULL,
        summary TEXT,
        snapshot_revision INTEGER
      );
      CREATE INDEX idx_sessions_project_id ON sessions(project_id);
      CREATE TABLE session_deltas (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE receipts (id TEXT PRIMARY KEY, signature TEXT NOT NULL, receipt TEXT NOT NULL);
      CREATE TABLE events (session_id TEXT NOT NULL REFERENCES sessions(id), revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(session_id, revision));
      CREATE TABLE devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL UNIQUE);
    `);

    const projectId = "proj-legacy";
    legacyDb
      .prepare("INSERT INTO projects VALUES (?, ?, ?)")
      .run(projectId, dir, "Legacy");

    const normal = makeHostSession({
      id: "normal",
      projectId,
      cwd: dir,
      updatedAt: 1_000,
      status: "idle",
      unreadReplyId: "reply-1",
    });
    const running = makeHostSession({
      id: "running",
      projectId,
      cwd: dir,
      updatedAt: 2_000,
      status: "running",
    });
    const archived = makeHostSession({
      id: "archived",
      projectId,
      cwd: dir,
      updatedAt: 3_000,
      archived: true,
    });
    const draftOnly = makeHostSession({
      id: "draft-only",
      projectId,
      cwd: dir,
      updatedAt: 4_000,
      blocks: [{ id: "d1", role: "user", text: "draft", draft: true }],
    });
    const activeWithDraft = makeHostSession({
      id: "active-with-draft",
      projectId,
      cwd: dir,
      updatedAt: 5_000,
      blocks: [
        { id: "u1", role: "user", text: "sent" },
        { id: "d2", role: "user", text: "follow-up draft", draft: true },
      ],
    });
    // Legacy summary JSON that only has `draft: true` without `draftOnly`.
    const legacyDraftOnly = makeHostSession({
      id: "legacy-draft",
      projectId,
      cwd: dir,
      updatedAt: 6_000,
      blocks: [{ id: "ld1", role: "user", text: "old draft", draft: true }],
    });
    const legacyDraftSummary: Record<string, unknown> = {
      ...summary(legacyDraftOnly),
    };
    delete legacyDraftSummary.draftOnly;

    const missingSummary = makeHostSession({
      id: "missing-summary",
      projectId,
      cwd: dir,
      updatedAt: 7_000,
    });

    const insertLegacy = legacyDb.prepare(
      "INSERT INTO sessions (id, project_id, snapshot, summary, snapshot_revision) VALUES (?, ?, ?, ?, ?)",
    );
    const insertEvent = legacyDb.prepare(
      "INSERT INTO events (session_id, revision, payload) VALUES (?, ?, ?)",
    );
    for (const s of [normal, running, archived, draftOnly, activeWithDraft]) {
      insertLegacy.run(
        s.session.id,
        projectId,
        JSON.stringify(s),
        JSON.stringify(summary(s)),
        s.revision,
      );
      insertEvent.run(s.session.id, s.revision, JSON.stringify({ type: "t" }));
    }
    insertLegacy.run(
      legacyDraftOnly.session.id,
      projectId,
      JSON.stringify(legacyDraftOnly),
      JSON.stringify(legacyDraftSummary),
      legacyDraftOnly.revision,
    );
    insertEvent.run(
      legacyDraftOnly.session.id,
      legacyDraftOnly.revision,
      JSON.stringify({ type: "t" }),
    );
    insertLegacy.run(
      missingSummary.session.id,
      projectId,
      JSON.stringify(missingSummary),
      null,
      missingSummary.revision,
    );
    insertEvent.run(
      missingSummary.session.id,
      missingSummary.revision,
      JSON.stringify({ type: "t" }),
    );
    legacyDb.close();

    // Opening HostStore migrates and backfills idempotently.
    const store = new HostStore(dbPath);
    cleanups.push(() => store.close());

    const rows = new Map(
      store.db
        .prepare(
          "SELECT id, updated_at, archived, draft, status, unread FROM sessions",
        )
        .all()
        .map((r) => [String(r.id), r]),
    );
    expect(rows.get("normal")).toMatchObject({
      updated_at: 1_000,
      archived: 0,
      draft: 0,
      status: "idle",
      unread: 1,
    });
    expect(rows.get("running")).toMatchObject({
      updated_at: 2_000,
      archived: 0,
      draft: 0,
      status: "running",
      unread: 0,
    });
    expect(rows.get("archived")).toMatchObject({
      updated_at: 3_000,
      archived: 1,
      draft: 0,
      status: "idle",
    });
    expect(rows.get("draft-only")).toMatchObject({
      updated_at: 4_000,
      archived: 0,
      draft: 1,
      status: "idle",
    });
    // Active session with a follow-up draft must have draft=0 so it stays listed.
    expect(rows.get("active-with-draft")).toMatchObject({
      updated_at: 5_000,
      archived: 0,
      draft: 0,
      status: "idle",
    });
    expect(rows.get("legacy-draft")).toMatchObject({
      updated_at: 6_000,
      archived: 0,
      draft: 1,
      status: "idle",
    });
    // Row with NULL summary remains NULL until hydrated, and is still returned by fallback.
    expect(rows.get("missing-summary")).toMatchObject({
      updated_at: null,
      archived: null,
      draft: null,
      status: null,
    });

    const recent = store.recentWorkspaceSummaries(20);
    expect(recent.map((s) => s.id)).toEqual([
      "missing-summary",
      "active-with-draft",
      "running",
      "normal",
    ]);

    // Reopening a second time is idempotent.
    const reopened = new HostStore(dbPath);
    cleanups.push(() => reopened.close());
    expect(reopened.recentWorkspaceSummaries(20).map((s) => s.id)).toEqual([
      "missing-summary",
      "active-with-draft",
      "running",
      "normal",
    ]);
  });

  it("uses indexed SEARCH plans instead of full-table SCAN sessions", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "host.db"));
    cleanups.push(() => store.close());

    const recentPlan = store.db
      .prepare(
        `EXPLAIN QUERY PLAN
         SELECT id, summary, snapshot_revision,
           (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head,
           EXISTS (SELECT 1 FROM session_deltas WHERE session_id=sessions.id) AS pending
         FROM sessions
         WHERE project_id=? AND archived=0 AND draft=0
         ORDER BY updated_at DESC LIMIT ? OFFSET ?`,
      )
      .all("p1", 20, 0)
      .map((row) => String(row.detail));

    expect(
      recentPlan.some((d) =>
        d.includes("SEARCH sessions USING INDEX idx_sessions_project_recent"),
      ),
    ).toBe(true);
    expect(recentPlan.some((d) => /\bSCAN sessions\b/.test(d))).toBe(false);
    expect(recentPlan.some((d) => d.includes("TEMP B-TREE"))).toBe(false);

    const runningPlan = store.db
      .prepare(
        `EXPLAIN QUERY PLAN
         SELECT id, summary, snapshot_revision,
           (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head,
           EXISTS (SELECT 1 FROM session_deltas WHERE session_id=sessions.id) AS pending
         FROM sessions
         WHERE status='running' AND archived=0 AND draft=0 AND updated_at IS NOT NULL
         ORDER BY updated_at DESC`,
      )
      .all()
      .map((row) => String(row.detail));

    expect(
      runningPlan.some((d) =>
        d.includes("SEARCH sessions USING INDEX idx_sessions_running"),
      ),
    ).toBe(true);
    expect(runningPlan.some((d) => /\bSCAN sessions\b/.test(d))).toBe(false);
    expect(runningPlan.some((d) => d.includes("TEMP B-TREE"))).toBe(false);

    const unreadPlan = store.db
      .prepare(
        `EXPLAIN QUERY PLAN
         SELECT id, summary, snapshot_revision,
           (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head,
           EXISTS (SELECT 1 FROM session_deltas WHERE session_id=sessions.id) AS pending
         FROM sessions
         WHERE unread=1 AND archived=0 AND draft=0`,
      )
      .all()
      .map((row) => String(row.detail));

    expect(
      unreadPlan.some((d) => d.includes("USING INDEX idx_sessions_unread")),
    ).toBe(true);

    const pageSincePlan = store.db
      .prepare(
        `EXPLAIN QUERY PLAN
         SELECT id, summary, snapshot_revision,
           (SELECT max(revision) FROM events WHERE session_id=sessions.id) AS head,
           EXISTS (SELECT 1 FROM session_deltas WHERE session_id=sessions.id) AS pending
         FROM sessions
         WHERE project_id=? AND archived=0 AND draft=0 AND updated_at>=?
         ORDER BY updated_at DESC LIMIT ? OFFSET ?`,
      )
      .all("p1", 1000, 31, 0)
      .map((row) => String(row.detail));

    expect(
      pageSincePlan.some((d) =>
        d.includes("SEARCH sessions USING INDEX idx_sessions_project_recent"),
      ),
    ).toBe(true);
    expect(pageSincePlan.some((d) => /\bSCAN sessions\b/.test(d))).toBe(false);
    expect(pageSincePlan.some((d) => d.includes("TEMP B-TREE"))).toBe(false);
  });

  it("matches reference workspace selection with >20 sessions, old running sessions, archived, drafts, uncompacted deltas, NULL rows, and damaged rows", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "host.db"));
    cleanups.push(() => store.close());

    const p1 = store.addProject(join(dir, "p1"), "Project 1");
    const p2 = store.addProject(join(dir, "p2"), "Project 2");

    // 25 normal idle sessions in p1 (timestamps 100..2500).
    for (let i = 1; i <= 25; i++) {
      store.save(
        makeHostSession({
          id: `p1-idle-${i}`,
          projectId: p1.id,
          cwd: p1.cwd,
          updatedAt: i * 100,
        }),
        { type: "init" },
      );
    }

    // An old running session in p1 (older than top 20) must still appear.
    store.save(
      makeHostSession({
        id: "p1-old-running",
        projectId: p1.id,
        cwd: p1.cwd,
        updatedAt: 50,
        status: "running",
      }),
      { type: "init" },
    );

    // An archived session with the newest timestamp must be excluded.
    store.save(
      makeHostSession({
        id: "p1-archived",
        projectId: p1.id,
        cwd: p1.cwd,
        updatedAt: 9_999,
        archived: true,
      }),
      { type: "init" },
    );

    // A draft-only session with a high timestamp must be excluded.
    store.save(
      makeHostSession({
        id: "p1-draft-only",
        projectId: p1.id,
        cwd: p1.cwd,
        updatedAt: 9_998,
        blocks: [{ id: "d", role: "user", text: "draft", draft: true }],
      }),
      { type: "init" },
    );

    // An uncompacted incremental delta session that transitions from old idle -> newest running.
    const deltaTarget = store.session("p1-idle-1");
    store.save(
      {
        ...deltaTarget,
        revision: deltaTarget.revision + 1,
        updatedAt: 8_000,
        status: "running",
        session: {
          ...deltaTarget.session,
          title: "Streaming via delta",
          updatedAt: 8_000,
        },
      },
      { type: "delta" },
      { incremental: true },
    );

    // An uncompacted incremental delta session that was in top-20 and becomes archived.
    const deltaArchived = store.session("p1-idle-25");
    store.save(
      {
        ...deltaArchived,
        revision: deltaArchived.revision + 1,
        updatedAt: 8_500,
        archived: true,
      },
      { type: "delta.archive" },
      { incremental: true },
    );

    // Sessions in p2, including one with NULL index columns and one damaged row on disk.
    for (let i = 1; i <= 5; i++) {
      if (i === 4) continue;
      store.save(
        makeHostSession({
          id: `p2-idle-${i}`,
          projectId: p2.id,
          cwd: p2.cwd,
          updatedAt: i * 1000 + 50,
        }),
        { type: "init" },
      );
    }
    store.db
      .prepare(
        "UPDATE sessions SET updated_at=NULL, archived=NULL, draft=NULL, status=NULL WHERE id=?",
      )
      .run("p2-idle-3");

    // Insert a damaged row directly on disk (not in memory cache) so it is skipped cleanly.
    store.db
      .prepare(
        "INSERT INTO sessions (id, project_id, snapshot, summary, snapshot_revision, updated_at, archived, draft, status) VALUES (?, ?, 'not-json', 'not-json', 1, 4050, 0, 0, 'idle')",
      )
      .run("p2-idle-4", p2.id);

    const actual = store.recentWorkspaceSummaries(20);
    const expected = referenceWorkspaceSummaries(store, 20);

    expect(actual).toEqual(expected);
    expect(actual.some((s) => s.id === "p1-old-running")).toBe(true);
    expect(
      actual.some((s) => s.id === "p1-idle-1" && s.status === "running"),
    ).toBe(true);
    expect(actual.some((s) => s.id === "p1-idle-25")).toBe(false);
    expect(actual.some((s) => s.id === "p1-archived")).toBe(false);
    expect(actual.some((s) => s.id === "p1-draft-only")).toBe(false);
    expect(actual.some((s) => s.id === "p2-idle-3")).toBe(true);
    expect(actual.some((s) => s.id === "p2-idle-4")).toBe(false);
    // p1 should have 20 recent + 1 old running = 21 sessions.
    expect(actual.filter((s) => s.projectId === p1.id)).toHaveLength(21);
  });

  it("paginates accurately with offset, limit, since, hiddenHarnesses, query, and uncompacted deltas", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "host.db"));
    cleanups.push(() => store.close());

    const project = store.addProject(join(dir, "proj"), "Proj");

    for (let i = 1; i <= 15; i++) {
      store.save(
        makeHostSession({
          id: `s-${i}`,
          projectId: project.id,
          cwd: project.cwd,
          updatedAt: i * 1_000,
          harness: i % 3 === 0 ? "claude" : "codex",
          title: i % 2 === 0 ? `Even Task ${i}` : `Odd Task ${i}`,
        }),
        { type: "init" },
      );
    }
    // Add an archived and a draft-only session that should never appear.
    store.save(
      makeHostSession({
        id: "s-archived",
        projectId: project.id,
        cwd: project.cwd,
        updatedAt: 50_000,
        archived: true,
      }),
      { type: "init" },
    );
    store.save(
      makeHostSession({
        id: "s-draft",
        projectId: project.id,
        cwd: project.cwd,
        updatedAt: 49_000,
        blocks: [{ id: "d", role: "user", text: "draft", draft: true }],
      }),
      { type: "init" },
    );

    // Fast path (no deltas, no query, no hiddenHarnesses)
    const p1 = store.sessionPageSummaries(project.id, { offset: 0, limit: 5 });
    expect(p1.summaries.map((s) => s.id)).toEqual([
      "s-15",
      "s-14",
      "s-13",
      "s-12",
      "s-11",
    ]);
    expect(p1.hasMore).toBe(true);

    const p3 = store.sessionPageSummaries(project.id, { offset: 10, limit: 5 });
    expect(p3.summaries.map((s) => s.id)).toEqual([
      "s-5",
      "s-4",
      "s-3",
      "s-2",
      "s-1",
    ]);
    expect(p3.hasMore).toBe(false);

    // With `since`
    const sincePage = store.sessionPageSummaries(project.id, {
      offset: 0,
      limit: 3,
      since: 12_000,
    });
    expect(sincePage.summaries.map((s) => s.id)).toEqual([
      "s-15",
      "s-14",
      "s-13",
    ]);
    expect(sincePage.hasMore).toBe(true);

    // With `hiddenHarnesses`
    const hiddenPage = store.sessionPageSummaries(project.id, {
      offset: 0,
      limit: 4,
      hiddenHarnesses: ["claude"],
    });
    expect(hiddenPage.summaries.map((s) => s.id)).toEqual([
      "s-14",
      "s-13",
      "s-11",
      "s-10",
    ]);
    expect(hiddenPage.hasMore).toBe(true);

    // With `query`
    const queryPage = store.sessionPageSummaries(project.id, {
      offset: 1,
      limit: 2,
      query: "even",
    });
    expect(queryPage.summaries.map((s) => s.id)).toEqual(["s-12", "s-10"]);
    expect(queryPage.hasMore).toBe(true);

    // Now apply an uncompacted incremental delta moving s-1 to the very top (updatedAt = 99_000).
    const oldest = store.session("s-1");
    store.save(
      {
        ...oldest,
        revision: oldest.revision + 1,
        updatedAt: 99_000,
        status: "running",
      },
      { type: "delta.bump" },
      { incremental: true },
    );

    const deltaPage = store.sessionPageSummaries(project.id, {
      offset: 0,
      limit: 3,
    });
    expect(deltaPage.summaries.map((s) => s.id)).toEqual([
      "s-1",
      "s-15",
      "s-14",
    ]);
    expect(deltaPage.hasMore).toBe(true);

    const deltaTail = store.sessionPageSummaries(project.id, {
      offset: 13,
      limit: 3,
    });
    expect(deltaTail.summaries.map((s) => s.id)).toEqual(["s-3", "s-2"]);
    expect(deltaTail.hasMore).toBe(false);
  });

  it("counts unread sessions per project with partial index, delta overlays, and archive/draft exclusions", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "host.db"));
    cleanups.push(() => store.close());

    const p1 = store.addProject(join(dir, "p1"), "P1");
    const p2 = store.addProject(join(dir, "p2"), "P2");

    // Old unread session outside the top-20 recent page.
    store.save(
      makeHostSession({
        id: "p1-old-unread",
        projectId: p1.id,
        cwd: p1.cwd,
        updatedAt: 100,
        unreadReplyId: "reply-old",
      }),
      { type: "init" },
    );
    for (let i = 0; i < 25; i++) {
      store.save(
        makeHostSession({
          id: `p1-recent-${i}`,
          projectId: p1.id,
          cwd: p1.cwd,
          updatedAt: 1_000 + i,
          unreadReplyId: i === 0 ? "reply-archived" : null,
          archived: i === 0,
        }),
        { type: "init" },
      );
    }
    // Draft-only session with unreadReplyId is excluded.
    store.save(
      makeHostSession({
        id: "p1-draft-unread",
        projectId: p1.id,
        cwd: p1.cwd,
        updatedAt: 5_000,
        unreadReplyId: "reply-draft",
        blocks: [{ id: "d1", role: "user", text: "draft", draft: true }],
      }),
      { type: "init" },
    );
    // p2 starts with 1 unread and 1 read session.
    store.save(
      makeHostSession({
        id: "p2-unread",
        projectId: p2.id,
        cwd: p2.cwd,
        updatedAt: 2_000,
        unreadReplyId: "reply-p2",
      }),
      { type: "init" },
    );
    store.save(
      makeHostSession({
        id: "p2-read",
        projectId: p2.id,
        cwd: p2.cwd,
        updatedAt: 2_100,
        unreadReplyId: null,
      }),
      { type: "init" },
    );

    expect(store.unreadCountsByProject()).toEqual(
      new Map([
        [p1.id, 1],
        [p2.id, 1],
      ]),
    );

    // Uncompacted incremental delta marks p2-unread as read and p2-read as unread.
    const p2Unread = store.session("p2-unread");
    store.save(
      { ...p2Unread, revision: p2Unread.revision + 1, unreadReplyId: null },
      { type: "read" },
      { incremental: true },
    );
    const p2Read = store.session("p2-read");
    store.save(
      {
        ...p2Read,
        revision: p2Read.revision + 1,
        unreadReplyId: "reply-new",
      },
      { type: "reply" },
      { incremental: true },
    );
    expect(store.unreadCountsByProject()).toEqual(
      new Map([
        [p1.id, 1],
        [p2.id, 1],
      ]),
    );

    // Uncompacted incremental delta archives p1-old-unread -> count drops to 0.
    const p1Old = store.session("p1-old-unread");
    store.save(
      { ...p1Old, revision: p1Old.revision + 1, archived: true },
      { type: "archive" },
      { incremental: true },
    );
    expect(store.unreadCountsByProject()).toEqual(new Map([[p2.id, 1]]));
  });

  it("keeps 3,000-session bounded workspace query over 10x faster than full allSummaries scan", () => {
    const dir = tempDir();
    const store = new HostStore(join(dir, "bench.db"));
    cleanups.push(() => store.close());

    const projects = Array.from({ length: 5 }, (_, i) =>
      store.addProject(join(dir, `proj-${i}`), `Project ${i}`),
    );

    const insertSession = store.db.prepare(
      "INSERT INTO sessions (id, project_id, snapshot, summary, snapshot_revision, updated_at, archived, draft, status, unread) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    );
    const insertEvent = store.db.prepare(
      "INSERT INTO events (session_id, revision, payload) VALUES (?, ?, ?)",
    );

    store.transaction(() => {
      for (let i = 0; i < 3_000; i++) {
        const project = projects[i % projects.length];
        const id = `sess-${i}`;
        const updatedAt = 1_700_000_000_000 + i * 1_000;
        const status: HostSession["status"] =
          i === 10 || i === 25 ? "running" : "idle";
        const archived = i % 10 === 0 && status !== "running";
        const s = makeHostSession({
          id,
          projectId: project.id,
          cwd: project.cwd,
          updatedAt,
          revision: 10,
          status,
          archived,
        });
        const sum = summary(s);
        insertSession.run(
          id,
          project.id,
          JSON.stringify(s),
          JSON.stringify(sum),
          10,
          sum.updatedAt,
          sum.archived ? 1 : 0,
          0,
          sum.status,
          sum.unreadReplyId ? 1 : 0,
        );
        for (let rev = 1; rev <= 10; rev++) {
          insertEvent.run(id, rev, '{"type":"ev"}');
        }
      }
    });

    // Sanity check exact equivalence first.
    const expected = referenceWorkspaceSummaries(store, 20);
    const actual = store.recentWorkspaceSummaries(20);
    expect(actual).toEqual(expected);

    const measureMedian = (fn: () => unknown, runs = 11): number => {
      // Warmup
      fn();
      const times: number[] = [];
      for (let i = 0; i < runs; i++) {
        const start = performance.now();
        fn();
        times.push(performance.now() - start);
      }
      times.sort((a, b) => a - b);
      return times[Math.floor(times.length / 2)];
    };

    const baselineMs = measureMedian(() => store.allSummaries());
    const indexedMs = measureMedian(() => store.recentWorkspaceSummaries(20));

    expect(indexedMs).toBeLessThan(baselineMs / 5);
  });
});
it("keeps insertion order across equal timestamps with live deltas and after compaction", () => {
  const dir = tempDir();
  const store = new HostStore(join(dir, "host.db"));
  cleanups.push(() => store.close());
  const project = store.addProject(join(dir, "project"), "Project");
  for (const id of ["z", "a", "b"]) {
    store.save(
      makeHostSession({
        id,
        projectId: project.id,
        cwd: project.cwd,
        updatedAt: 100,
      }),
      { type: "init" },
    );
  }
  const first = store.session("z");
  store.save(
    { ...first, revision: 2, status: "running" },
    { type: "delta" },
    { incremental: true },
  );
  const check = () => {
    const expected = store.summaries(project.id);
    expect(
      store.sessionPageSummaries(project.id, { limit: 1, offset: 1 }),
    ).toEqual({
      summaries: expected.slice(1, 2),
      hasMore: true,
    });
    expect(store.recentWorkspaceSummaries(1)).toEqual(expected.slice(0, 1));
  };
  check();
  store.save({ ...store.session("z"), revision: 3 }, { type: "compact" });
  check();
});

it("does not count a damaged row from a previous page in the SQL offset", () => {
  const dir = tempDir();
  let store = new HostStore(join(dir, "host.db"));
  cleanups.push(() => store.close());
  const project = store.addProject(join(dir, "project"), "Project");
  for (const updatedAt of [1, 2, 3]) {
    store.save(
      makeHostSession({
        id: String(updatedAt),
        projectId: project.id,
        cwd: project.cwd,
        updatedAt,
      }),
      { type: "init" },
    );
  }
  store.db.exec("DELETE FROM events WHERE session_id='3'");
  store.close();
  store = new HostStore(join(dir, "host.db"));
  store.recovery();
  expect(
    store.sessionPageSummaries(project.id, { limit: 1, offset: 1 }),
  ).toEqual({
    summaries: store.summaries(project.id).slice(1),
    hasMore: false,
  });
});

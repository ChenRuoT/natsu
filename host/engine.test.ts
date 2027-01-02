import {
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { readAttachmentChunk, writeAttachmentChunk } from "./attachments";
import { HostEngine, parseCommand } from "./engine";
import type { HostProvider } from "./providers";
import type { SendTurnInput } from "./shared/integrations/harness/core/types";
import { HostStore } from "./store";
import { indexHostFiles } from "./workspace";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

async function setup(harness: "codex" | "claude" = "codex") {
  const directory = mkdtempSync(
    join(realpathSync.native(tmpdir()), "natsu-engine-test-"),
  );
  const store = new HostStore(join(directory, "host.db"));
  const project = store.addProject(directory, "Test");
  const turns: Array<{ input: SendTurnInput; finish: () => void }> = [];
  const provider: HostProvider = {
    send: vi.fn(
      (input) =>
        new Promise<void>((resolve) => {
          turns.push({ input, finish: resolve });
        }),
    ),
    cancel: vi.fn(async () => {
      turns.at(-1)?.finish();
    }),
    stop: vi.fn(async () => {
      turns.at(-1)?.finish();
    }),
    bind: vi.fn(),
    approve: vi.fn(),
    answer: vi.fn(),
  };
  const engine = new HostEngine(store, { codex: provider, claude: provider });
  const created = await engine.command({
    type: "create",
    commandId: "create",
    projectId: project.id,
    harness,
    model: `${harness}:test`,
    runtimeMode: "supervised",
  });
  cleanups.push(async () => {
    await engine.close();
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  return {
    directory,
    store,
    provider,
    project,
    engine,
    turns,
    id: created.sessionId,
  };
}

describe("headless session ownership", () => {
  it.each(["send", "compact"] as const)(
    "keeps the old draft when a normal %s starts",
    async (type) => {
      const { engine, store, turns, provider, id } = await setup();
      provider.compact = (input) =>
        provider.send({ ...input, text: "/compact" });
      await engine.command({
        type: "draft",
        commandId: "draft",
        sessionId: id,
        text: "Later",
      });
      await engine.command({
        type,
        commandId: "next",
        sessionId: id,
        text: "New work",
      });
      expect(
        store.session(id).session.blocks.some((block) => block.draft),
      ).toBe(true);
      await vi.waitFor(() => expect(turns).toHaveLength(1));
      await engine.command({
        type: "draft",
        commandId: "second",
        sessionId: id,
        text: "Also later",
        intent: "plan",
      });
      turns[0].finish();
      await vi.waitFor(() =>
        expect(store.session(id).status).not.toBe("running"),
      );
      expect(
        store
          .session(id)
          .session.blocks.filter((b) => b.draft)
          .map((b) => b.id),
      ).toEqual(["draft", "second"]);
      await engine.command({
        type: "send",
        commandId: "third",
        sessionId: id,
        text: "Later",
        draftBlockId: "draft",
      });
      expect(
        store.session(id).session.blocks.filter((b) => b.draft),
      ).toMatchObject([{ id: "second", intent: "plan" }]);
      await vi.waitFor(() => expect(turns).toHaveLength(2));
      turns[1].finish();
    },
  );

  it("contains a persistence failure while requesting approval", async () => {
    const { engine, store, turns, provider, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "approval-failure",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(store, "save").mockImplementationOnce(() => {
      throw new Error("disk full");
    });
    try {
      expect(() =>
        turns[0].input.onEvent({
          type: "approval.requested",
          requestId: 1,
          title: "Run?",
        }),
      ).not.toThrow();
      await vi.waitFor(() => expect(provider.stop).toHaveBeenCalled());
      await vi.waitFor(() =>
        expect(store.session(id).status).toBe("interrupted"),
      );
    } finally {
      log.mockRestore();
    }
  });

  it("stores a remote draft with an uploaded file, then sends it in plan mode", async () => {
    const { engine, store, turns, id } = await setup();
    const fileId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    expect(
      await writeAttachmentChunk(store, {
        id: fileId,
        offset: 0,
        size: 5,
        data: Buffer.from("hello").toString("base64"),
      }),
    ).toEqual({ offset: 5 });
    const attachment = {
      id: fileId,
      name: "notes.txt",
      mimeType: "text/plain",
      kind: "file" as const,
      size: 5,
    };
    await engine.command({
      type: "draft",
      commandId: "draft-1",
      sessionId: id,
      text: "Plan this",
      attachments: [attachment],
    });
    expect(store.session(id).session.blocks[0]).toMatchObject({
      draft: true,
      attachments: [{ name: "notes.txt" }],
    });
    expect(store.summaries(store.session(id).projectId)[0].draft).toBe(true);
    await engine.command({
      type: "send",
      commandId: "send-draft",
      sessionId: id,
      text: "Plan this",
      intent: "plan",
      draftBlockId: "draft-1",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    expect(turns[0].input).toMatchObject({
      intent: "plan",
      attachments: [{ name: "notes.txt", size: 5 }],
    });
    expect(turns[0].input.attachments?.[0].path).toContain(fileId);
    expect(store.summaries(store.session(id).projectId)[0].draft).toBe(false);
    turns[0].finish();
  });

  it("passes an uploaded image to the host provider on an attachment-only turn", async () => {
    const { engine, store, turns, id } = await setup("claude");
    const fileId = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    const image = Buffer.from("image-bytes");
    await writeAttachmentChunk(store, {
      id: fileId,
      offset: 0,
      size: image.length,
      data: image.toString("base64"),
    });
    await engine.command({
      type: "send",
      commandId: "image-turn",
      sessionId: id,
      text: "",
      attachments: [
        {
          id: fileId,
          name: "shot.png",
          mimeType: "image/png",
          kind: "image",
          size: image.length,
        },
      ],
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    expect(turns[0].input.attachments?.[0]).toMatchObject({
      name: "shot.png",
      data: image.toString("base64"),
    });
    expect(
      await readAttachmentChunk(store, {
        sessionId: id,
        id: fileId,
        offset: 0,
      }),
    ).toEqual({
      offset: image.length,
      size: image.length,
      data: image.toString("base64"),
    });
    const other = await engine.command({
      type: "create",
      commandId: "other-session",
      projectId: store.session(id).projectId,
      harness: "claude",
      model: "claude:test",
      runtimeMode: "supervised",
    });
    await expect(
      readAttachmentChunk(store, {
        sessionId: other.sessionId,
        id: fileId,
        offset: 0,
      }),
    ).rejects.toThrow();
    turns[0].finish();
  });

  it("removes a remote draft without starting the provider", async () => {
    const { engine, store, provider, id } = await setup();
    await engine.command({
      type: "draft",
      commandId: "draft-2",
      sessionId: id,
      text: "Later",
    });
    await engine.command({
      type: "removeDraft",
      commandId: "remove-2",
      sessionId: id,
      draftBlockId: "draft-2",
    });
    expect(store.session(id).session.blocks).toEqual([]);
    expect(provider.send).not.toHaveBeenCalled();
  });

  it("invalidates the active checkout on tool edits and turn settlement", async () => {
    const { engine, directory, id, turns, store } = await setup();
    await engine.command({
      type: "send",
      commandId: "edit-turn",
      sessionId: id,
      text: "Edit",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    await indexHostFiles(directory);
    writeFileSync(join(directory, "edited.ts"), "");
    turns[0].input.onEvent({
      type: "tool.updated",
      callId: "edit",
      paths: ["edited.ts"],
    });
    expect(await indexHostFiles(directory)).toContain("edited.ts");
    writeFileSync(join(directory, "shell.ts"), "");
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    expect(await indexHostFiles(directory)).toContain("shell.ts");
  });

  it("marks a reviewed host plan as built after its build turn", async () => {
    const { engine, store, turns, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "plan-turn",
      sessionId: id,
      text: "Plan this",
      intent: "plan",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({ type: "plan", text: "# Steps\n\n1. Change code" });
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    const plan = store
      .session(id)
      .session.blocks.find((block) => block.role === "plan")!;
    await engine.command({
      type: "send",
      commandId: "build-turn",
      sessionId: id,
      text: `Build the approved plan:\n\n${plan.text}`,
      intent: "build",
      planBlockId: plan.id,
    });
    expect(
      store.session(id).session.blocks.find((block) => block.id === plan.id)
        ?.plan?.status,
    ).toBe("building");
    await vi.waitFor(() => expect(turns).toHaveLength(2));
    turns[1].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    expect(
      store.session(id).session.blocks.find((block) => block.id === plan.id)
        ?.plan?.status,
    ).toBe("built");
  });

  it("keeps a manually renamed title when first-turn generation finishes later", async () => {
    const { engine, store, provider, turns, id } = await setup();
    let finishTitle: (title: { title: string; workItem: null }) => void =
      () => {};
    provider.generateTitle = vi.fn(
      () =>
        new Promise((resolve) => {
          finishTitle = resolve;
        }),
    );
    await engine.command({
      type: "send",
      commandId: "name-first-turn",
      sessionId: id,
      text: "Fix remote project titles",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    engine.updateSession(id, { title: "codex · My own title" });
    finishTitle({ title: "Generated title", workItem: null });
    await vi.waitFor(() =>
      expect(provider.generateTitle).toHaveBeenCalledTimes(1),
    );
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    expect(store.session(id).session.title).toBe("codex · My own title");
  });

  it("uses one creation timestamp and advances only updatedAt on later commands", async () => {
    let now = 1_700_000_000_000;
    const clock = vi.spyOn(Date, "now").mockImplementation(() => now++);
    try {
      const { engine, store, project, id } = await setup();
      const initial = store.session(id);
      const timestamps = {
        createdAt: initial.createdAt,
        updatedAt: initial.createdAt,
        revision: 1,
      };
      expect(initial).toMatchObject(timestamps);
      expect(store.sessions(project.id)[0]).toMatchObject(timestamps);
      expect(store.summaries(project.id)[0]).toMatchObject(timestamps);

      now = initial.updatedAt + 1_000;
      await engine.command({
        type: "configure",
        commandId: "configure-timestamps",
        sessionId: id,
        model: "codex:updated",
        modelSettings: {},
        runtimeMode: "supervised",
      });
      const updatedTimestamps = {
        createdAt: initial.createdAt,
        updatedAt: initial.updatedAt + 1_000,
        revision: 2,
      };
      expect(store.session(id)).toMatchObject(updatedTimestamps);
      expect(store.sessions(project.id)[0]).toMatchObject(updatedTimestamps);
      expect(store.summaries(project.id)[0]).toMatchObject(updatedTimestamps);
    } finally {
      clock.mockRestore();
    }
  });

  it("keeps remote card changes in host history and removes deleted sessions", async () => {
    const { store, project, id } = await setup();
    const initial = store.summaries(project.id)[0];
    expect(initial.model).toBe("codex:test");
    expect(initial.createdAt).toBe(initial.updatedAt);

    store.save(
      {
        ...store.session(id),
        revision: initial.revision + 1,
        updatedAt: initial.updatedAt + 1_000,
      },
      { type: "session.test" },
    );
    expect(store.summaries(project.id)[0]).toMatchObject({
      createdAt: initial.createdAt,
      updatedAt: initial.updatedAt + 1_000,
    });

    const updated = store.updateSession(id, {
      title: "Codex · Renamed",
      pinned: true,
      archived: true,
      linkedWorkItem: {
        kind: "issue",
        repo: "example/repo",
        number: 42,
        url: "https://github.com/example/repo/issues/42",
      },
    });
    expect(updated).toMatchObject({
      title: "Codex · Renamed",
      pinned: true,
      archived: true,
      model: "codex:test",
      linkedWorkItem: { number: 42 },
    });
    expect(store.summaries(project.id)[0]).toMatchObject({
      title: updated.title,
      pinned: true,
      archived: true,
      revision: updated.revision,
    });
    expect(store.sync(id, initial.revision)).toMatchObject({ kind: "delta" });
    store.updateSession(id, { linkedWorkItem: null });
    expect(store.summaries(project.id)[0].linkedWorkItem).toBeUndefined();

    store.deleteSession(id);
    expect(store.summaries(project.id)).toEqual([]);
    expect(() => store.session(id)).toThrow("Session not found");
  });

  it("includes the harness ID in remote summaries, including older cached rows", async () => {
    const { store, project, id } = await setup();
    const current = store.session(id);
    store.save(
      {
        ...current,
        revision: current.revision + 1,
        session: { ...current.session, providerSessionId: "harness-session" },
      },
      { type: "session.test" },
    );
    expect(store.summaries(project.id)[0].providerSessionId).toBe(
      "harness-session",
    );

    const legacySummary = { ...store.summaries(project.id)[0] };
    delete legacySummary.providerSessionId;
    store.db
      .prepare("UPDATE sessions SET summary=? WHERE id=?")
      .run(JSON.stringify(legacySummary), id);
    expect(store.summaries(project.id)[0].providerSessionId).toBe(
      "harness-session",
    );
    const repaired = store.db
      .prepare("SELECT summary FROM sessions WHERE id=?")
      .get(id)!;
    expect(JSON.parse(String(repaired.summary)).providerSessionId).toBe(
      "harness-session",
    );
  });

  it("uses idx_sessions_project_id when querying project summaries", async () => {
    const { store, project } = await setup();
    const plan = store.db
      .prepare(
        "EXPLAIN QUERY PLAN SELECT id, summary FROM sessions WHERE project_id=?",
      )
      .all(project.id)
      .map((row) => String(row.detail));
    expect(
      plan.some((detail) =>
        detail.includes("SEARCH sessions USING INDEX idx_sessions_project_id"),
      ),
    ).toBe(true);
  });

  it("stores waiting state with approval precedence and backfills legacy summaries without evicting the LRU cache", async () => {
    const { store, engine, project, id } = await setup();
    mkdirSync(join(project.cwd, "other"));
    const otherProject = store.addProject(join(project.cwd, "other"), "Other");
    const secondId = (
      await engine.command({
        type: "create",
        commandId: "create-second",
        projectId: otherProject.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      })
    ).sessionId;

    const current = store.session(id);
    // Question only -> waiting: "question"
    store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: current.updatedAt + 100,
        session: {
          ...current.session,
          pendingQuestion: { requestId: 1, title: "Clarify", questions: [] },
        },
      },
      { type: "session.test" },
    );
    expect(store.summaries(project.id)[0]).toMatchObject({
      needsInput: true,
      waiting: "question",
    });

    // Approval + question -> approval takes precedence
    const withQuestion = store.session(id);
    store.save(
      {
        ...withQuestion,
        revision: withQuestion.revision + 1,
        updatedAt: withQuestion.updatedAt + 100,
        session: {
          ...withQuestion.session,
          blocks: [
            ...withQuestion.session.blocks,
            {
              id: "approval-block",
              role: "assistant",
              text: "Run command",
              createdAt: Date.now(),
              approval: { requestId: 2, title: "Run?", decided: false },
            } as never,
          ],
        },
      },
      { type: "session.test" },
    );
    expect(store.summaries(project.id)[0]).toMatchObject({
      needsInput: true,
      waiting: "approval",
    });

    // worktreeRemoved suppresses needsInput and waiting
    const withApproval = store.session(id);
    store.save(
      {
        ...withApproval,
        revision: withApproval.revision + 1,
        updatedAt: withApproval.updatedAt + 100,
        session: {
          ...withApproval.session,
          worktreeRemoved: true,
        },
      },
      { type: "session.test" },
    );
    expect(store.summaries(project.id)[0]).toMatchObject({
      needsInput: false,
      waiting: null,
    });

    // Restore approval without worktreeRemoved, then strip waiting to simulate a legacy DB row
    store.save(
      {
        ...withApproval,
        revision: withApproval.revision + 2,
        updatedAt: withApproval.updatedAt + 200,
        session: {
          ...withApproval.session,
          worktreeRemoved: false,
        },
      },
      { type: "session.test" },
    );
    const legacy = { ...store.summaries(project.id)[0] };
    delete legacy.waiting;
    store.db
      .prepare("UPDATE sessions SET summary=? WHERE id=?")
      .run(JSON.stringify(legacy), id);

    const sessionSpy = vi.spyOn(store, "session");
    const all = store.allSummaries();
    expect(all.map((entry) => entry.id)).toEqual([id, secondId]);
    expect(all[0].waiting).toBe("approval");
    expect(all[1].waiting).toBeNull();
    expect(sessionSpy).not.toHaveBeenCalled();

    const persisted = JSON.parse(
      String(
        store.db.prepare("SELECT summary FROM sessions WHERE id=?").get(id)!
          .summary,
      ),
    );
    expect(persisted.waiting).toBe("approval");
    sessionSpy.mockRestore();
  });

  it("keeps a legacy session's last known timestamp when adding creation time", async () => {
    const { directory, store, project, id } = await setup();
    const legacy = { ...store.session(id) };
    delete legacy.createdAt;
    store.db
      .prepare("UPDATE sessions SET snapshot=? WHERE id=?")
      .run(JSON.stringify(legacy), id);

    const reopened = new HostStore(join(directory, "host.db"));
    cleanups.push(() => reopened.close());
    const original = reopened.session(id);
    reopened.save(
      {
        ...original,
        revision: original.revision + 1,
        updatedAt: original.updatedAt + 1_000,
      },
      { type: "session.test" },
    );
    expect(reopened.summaries(project.id)[0]).toMatchObject({
      createdAt: original.updatedAt,
      updatedAt: original.updatedAt + 1_000,
    });
  });

  it("preserves the transaction error and invalidates cached state if rollback fails", async () => {
    const { store, id } = await setup();
    const cached = store.session(id);
    store.db.prepare("UPDATE sessions SET snapshot=? WHERE id=?").run(
      JSON.stringify({
        ...cached,
        session: { ...cached.session, title: "Updated" },
      }),
      id,
    );
    const exec = store.db.exec.bind(store.db);
    const rollback = vi.spyOn(store.db, "exec").mockImplementation((sql) => {
      if (sql === "ROLLBACK") throw new Error("rollback failed");
      return exec(sql);
    });
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    const original = new Error("transaction failed");
    try {
      expect(() =>
        store.transaction(() => {
          throw original;
        }),
      ).toThrow(original);
      expect(store.session(id).session.title).toBe("Updated");
    } finally {
      rollback.mockRestore();
      log.mockRestore();
      store.db.exec("ROLLBACK");
    }
  });
  it("keeps the checkout idle while a branch switch is in progress", async () => {
    const { engine, project, id, turns } = await setup();
    let finishSwitch = () => {};
    const switching = engine.withIdleProject(
      project.id,
      () =>
        new Promise<void>((resolve) => {
          finishSwitch = resolve;
        }),
    );
    await expect(
      engine.command({
        type: "send",
        commandId: "during-switch",
        sessionId: id,
        text: "Work",
      }),
    ).rejects.toThrow("branch switch");
    await expect(
      engine.command({
        type: "create",
        commandId: "new-during-switch",
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      }),
    ).rejects.toThrow("branch switch");
    finishSwitch();
    await switching;
    await engine.command({
      type: "send",
      commandId: "after-switch",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].finish();
  });

  it("runs provider context compaction once and persists its transcript marker", async () => {
    const { engine, store, provider, id } = await setup();
    let finishCompact = () => {};
    provider.compact = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finishCompact = resolve;
        }),
    );
    const command = { type: "compact", commandId: "compact", sessionId: id };
    const receipt = await engine.command(command);
    expect(await engine.command(command)).toEqual(receipt);
    await vi.waitFor(() => expect(provider.compact).toHaveBeenCalledTimes(1));
    expect(store.session(id).session.blocks).toContainEqual(
      expect.objectContaining({ text: "/compact" }),
    );
    finishCompact();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
  });

  it("persists model and permission changes for the next turn and rejects changes mid-turn", async () => {
    const { engine, store, turns, id } = await setup();
    const change = {
      type: "configure",
      commandId: "settings",
      sessionId: id,
      model: "codex:new",
      modelSettings: { reasoningEffort: "high" },
      runtimeMode: "full-access",
    };
    const receipt = await engine.command(change);
    expect(await engine.command(change)).toEqual(receipt);
    expect(store.session(id).session).toMatchObject({
      model: "codex:new",
      modelSettings: { reasoningEffort: "high" },
      runtimeMode: "full-access",
    });
    await engine.command({
      type: "send",
      commandId: "turn",
      sessionId: id,
      text: "Continue",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    expect(turns[0].input).toMatchObject({
      model: "codex:new",
      modelSettings: { reasoningEffort: "high" },
      runtimeMode: "full-access",
    });
    await expect(
      engine.command({ ...change, commandId: "later" }),
    ).rejects.toThrow("current turn");
    turns[0].finish();
  });
  it("keeps working with no client, persists output, and deduplicates a lost acknowledgement", async () => {
    const { engine, store, turns, provider, id } = await setup();
    const command = {
      type: "send",
      commandId: "send-once",
      sessionId: id,
      text: "Do the work",
    };
    const receipt = await engine.command(command);
    expect(await engine.command(command)).toEqual(receipt);
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    expect(provider.send).toHaveBeenCalledTimes(1);
    const before = store.session(id).revision;
    turns[0].input.onEvent({
      type: "session.providerBound",
      providerSessionId: "provider-thread",
    });
    turns[0].input.onEvent({
      type: "message.delta",
      text: "still working while disconnected",
    });
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    expect(
      store
        .session(id)
        .session.blocks.some((block) => block.text.includes("still working")),
    ).toBe(true);
    expect(store.events(id, before).events?.length).toBeGreaterThan(1);
    expect(await engine.command(command)).toEqual(receipt);
    expect(provider.send).toHaveBeenCalledTimes(1);
    expect(provider.bind).toHaveBeenCalledWith(
      id,
      "provider-thread",
      expect.any(String),
    );
    await expect(
      engine.command({ ...command, text: "Changed payload" }),
    ).rejects.toThrow("different payload");
  });

  it.each(["codex", "claude"] as const)(
    "keeps %s turn timing and model provenance after settlement and reconnect",
    async (harness) => {
      const { engine, store, turns, id } = await setup(harness);
      await engine.command({
        type: "send",
        commandId: "first-turn",
        sessionId: id,
        text: "Inspect the project",
      });
      await vi.waitFor(() => expect(turns).toHaveLength(1));
      const running = store.session(id);
      expect(running.session.blocks[0]).toMatchObject({
        id: "first-turn",
        startedAt: expect.any(Number),
        turnModel: { harness, id: `${harness}:test` },
      });
      turns[0].input.onEvent({ type: "message.delta", text: "Found it" });
      turns[0].finish();
      await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));

      const reconnected = store.sync(id);
      expect(reconnected.kind).toBe("snapshot");
      if (reconnected.kind !== "snapshot") return;
      expect(reconnected.value.session.blocks[0]).toMatchObject({
        id: "first-turn",
        startedAt: expect.any(Number),
        durationMs: expect.any(Number),
        turnModel: { harness, id: `${harness}:test` },
      });
      expect(
        reconnected.value.session.blocks[0].durationMs,
      ).toBeGreaterThanOrEqual(0);
      expect(reconnected.value.session.blocks[1].text).toBe("Found it");

      const delta = store.sync(id, running.revision);
      expect(delta.kind).toBe("delta");
      if (delta.kind === "delta")
        expect(
          delta.blocks.some(
            (block) => block.id === "first-turn" && block.durationMs != null,
          ),
        ).toBe(true);
    },
  );

  it("serializes concurrent sends and accepts only one approval decision for a run", async () => {
    const { engine, store, turns, provider, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work",
    });
    await expect(
      engine.command({
        type: "send",
        commandId: "other-send",
        sessionId: id,
        text: "More work",
      }),
    ).rejects.toThrow("already running");
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "approval.requested",
      requestId: 7,
      title: "Run a command?",
    });
    const runId = store.session(id).runId!;
    const approval = {
      type: "approve",
      commandId: "approval-1",
      sessionId: id,
      runId,
      requestId: 7,
      decision: "allow",
    };
    await expect(
      engine.command({ ...approval, runId: "stale" }),
    ).rejects.toThrow("finished or replaced");
    await engine.command(approval);
    await engine.command(approval);
    await expect(
      engine.command({
        ...approval,
        commandId: "approval-2",
        decision: "deny",
      }),
    ).rejects.toThrow("already allowed");
    expect(provider.approve).toHaveBeenCalledTimes(1);
    expect(provider.approve).toHaveBeenCalledWith(id, 7, "allow");
  });

  it("stores pending questions and rejects a second device's stale answer", async () => {
    const { engine, store, turns, provider, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "question.asked",
      requestId: 3,
      questions: [
        {
          id: "q1",
          prompt: "Choose",
          multiSelect: false,
          allowCustom: false,
          options: [{ id: "yes", label: "Yes" }],
        },
      ],
    });
    const reply = {
      type: "answer",
      commandId: "answer",
      sessionId: id,
      runId: store.session(id).runId,
      requestId: 3,
      reply: { kind: "answered", answers: { q1: ["yes"] } },
    };
    await engine.command(reply);
    expect(store.session(id).session.pendingQuestion).toBeUndefined();
    await expect(
      engine.command({ ...reply, commandId: "other-answer" }),
    ).rejects.toThrow("already resolved");
    expect(provider.answer).toHaveBeenCalledTimes(1);
  });

  it("recovers interrupted durable state without replaying an uncertain provider send", async () => {
    const { store, provider, id } = await setup();
    const value = store.session(id);
    store.transaction(() =>
      store.save(
        {
          ...value,
          revision: value.revision + 1,
          status: "running",
          runId: "old-run",
          session: {
            ...value.session,
            busy: true,
            providerSessionId: "retained",
            blocks: [
              {
                id: "interrupted-turn",
                role: "user",
                text: "Work",
                startedAt: value.updatedAt - 2_000,
              },
            ],
          },
        },
        { type: "accepted" },
      ),
    );
    const recovered = new HostEngine(store, { codex: provider });
    expect(store.session(id).status).toBe("interrupted");
    expect(store.session(id).session.busy).toBe(false);
    expect(store.session(id).session.blocks[0].durationMs).toBe(2_000);
    expect(provider.send).not.toHaveBeenCalled();
    expect(provider.bind).toHaveBeenCalledWith(
      id,
      "retained",
      value.session.cwd,
    );
    await recovered.close();
  });

  it("recovers running sessions and binds idle sessions from summaries without loading idle snapshots", async () => {
    const { engine, store, provider, project, id: runningId } = await setup();
    const idleBoundId = (
      await engine.command({
        type: "create",
        commandId: "create-idle-bound",
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      })
    ).sessionId;
    const idleUnboundId = (
      await engine.command({
        type: "create",
        commandId: "create-idle-unbound",
        projectId: project.id,
        harness: "claude",
        model: "claude:test",
        runtimeMode: "supervised",
      })
    ).sessionId;

    const runningValue = store.session(runningId);
    store.save(
      {
        ...runningValue,
        revision: runningValue.revision + 1,
        status: "running",
        runId: "running-old-run",
        session: {
          ...runningValue.session,
          busy: true,
          providerSessionId: "running-provider-id",
          blocks: [
            {
              id: "running-turn",
              role: "user",
              text: "Work",
              startedAt: runningValue.updatedAt - 1_500,
            },
          ],
        },
      },
      { type: "accepted" },
    );

    const idleBoundValue = store.session(idleBoundId);
    store.save(
      {
        ...idleBoundValue,
        revision: idleBoundValue.revision + 1,
        session: {
          ...idleBoundValue.session,
          providerSessionId: "idle-provider-id",
        },
      },
      { type: "session.test" },
    );

    vi.mocked(provider.bind).mockClear();
    vi.mocked(provider.send).mockClear();
    const readableSpy = vi.spyOn(store, "readable");

    const recovered = new HostEngine(store, {
      codex: provider,
      claude: provider,
    });
    try {
      expect(readableSpy.mock.calls).toEqual([[runningId]]);
      expect(provider.send).not.toHaveBeenCalled();
      expect(provider.bind).toHaveBeenCalledTimes(2);
      expect(provider.bind).toHaveBeenCalledWith(
        runningId,
        "running-provider-id",
        runningValue.session.cwd,
      );
      expect(provider.bind).toHaveBeenCalledWith(
        idleBoundId,
        "idle-provider-id",
        idleBoundValue.session.cwd,
      );
      expect(provider.bind).not.toHaveBeenCalledWith(
        idleUnboundId,
        expect.anything(),
        expect.anything(),
      );

      const settledRunning = store.session(runningId);
      expect(settledRunning.status).toBe("interrupted");
      expect(settledRunning.session.busy).toBe(false);
      expect(settledRunning.session.blocks.at(-1)).toMatchObject({
        role: "system",
        text: "Host restarted. This turn was interrupted; inspect its work before continuing.",
      });
    } finally {
      await recovered.close();
    }
  });

  it("recovers sessions and backfills summaries when legacy rows have NULL summary or missing cwd", async () => {
    const { engine, store, provider, project, id: runningId } = await setup();
    const legacyCwdId = (
      await engine.command({
        type: "create",
        commandId: "create-legacy-cwd",
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      })
    ).sessionId;

    const runningValue = store.session(runningId);
    store.save(
      {
        ...runningValue,
        revision: runningValue.revision + 1,
        status: "running",
        runId: "legacy-run",
        session: {
          ...runningValue.session,
          busy: true,
          providerSessionId: "null-summary-provider",
        },
      },
      { type: "accepted" },
    );
    store.db
      .prepare("UPDATE sessions SET summary = NULL WHERE id = ?")
      .run(runningId);

    const legacyCwdValue = store.session(legacyCwdId);
    store.save(
      {
        ...legacyCwdValue,
        revision: legacyCwdValue.revision + 1,
        session: {
          ...legacyCwdValue.session,
          providerSessionId: "legacy-cwd-provider",
        },
      },
      { type: "session.test" },
    );
    const legacySummary = {
      ...store.summaries(project.id).find((s) => s.id === legacyCwdId)!,
    };
    delete legacySummary.cwd;
    store.db
      .prepare("UPDATE sessions SET summary = ? WHERE id = ?")
      .run(JSON.stringify(legacySummary), legacyCwdId);

    vi.mocked(provider.bind).mockClear();
    const recovered = new HostEngine(store, {
      codex: provider,
      claude: provider,
    });
    try {
      expect(store.session(runningId).status).toBe("interrupted");
      const repairedRow = store.db
        .prepare("SELECT summary FROM sessions WHERE id = ?")
        .get(runningId)!;
      expect(JSON.parse(String(repairedRow.summary))).toMatchObject({
        id: runningId,
        status: "interrupted",
        providerSessionId: "null-summary-provider",
      });
      expect(provider.bind).toHaveBeenCalledWith(
        runningId,
        "null-summary-provider",
        runningValue.session.cwd,
      );
      expect(provider.bind).toHaveBeenCalledWith(
        legacyCwdId,
        "legacy-cwd-provider",
        legacyCwdValue.session.cwd,
      );
    } finally {
      await recovered.close();
    }
  });

  /** Sessions as a host left them that wrote no complete summaries. */
  async function upgraded(count: number) {
    const base = await setup();
    const { engine, store, project } = base;
    const ids: string[] = [];
    for (let i = 0; i < count; i++) {
      const { sessionId } = await engine.command({
        type: "create",
        commandId: `create-${i}`,
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      });
      const value = store.session(sessionId);
      store.save(
        {
          ...value,
          revision: value.revision + 1,
          updatedAt: 1_000 + i,
          session: { ...value.session, providerSessionId: `provider-${i}` },
        },
        { type: "session.test" },
      );
      ids.push(sessionId);
    }
    const expected = store.allSummaries();
    store.db.exec("UPDATE sessions SET summary = NULL");
    const raw = (id: string) =>
      store.db.prepare("SELECT summary FROM sessions WHERE id=?").get(id)
        ?.summary as string | null | undefined;
    return { ...base, ids, expected, raw };
  }

  it("fills missing summaries after startup, in steps, without holding up lists", async () => {
    const { store, provider, ids, expected, raw } = await upgraded(12);
    vi.mocked(provider.bind).mockClear();
    const reopened = new HostEngine(store, { codex: provider });
    cleanups.push(() => reopened.close());
    // Startup binds every session and writes nothing.
    expect(provider.bind).toHaveBeenCalledTimes(ids.length);
    expect(ids.map(raw)).toEqual(ids.map(() => null));

    // Lists are complete before, during and after, whoever writes the summary.
    expect(store.allSummaries()).toEqual(expected);
    expect(ids.map(raw)).toEqual(ids.map(() => null));
    expect(store.fillSummaries(0)).toBe(true);
    expect(ids.filter((id) => raw(id)).length).toBeLessThanOrEqual(1);
    expect(store.allSummaries()).toEqual(expected);

    reopened.fillSummaries();
    await vi.waitFor(() => expect(ids.every(raw)).toBe(true));
    const byId = new Map(expected.map((entry) => [entry.id, entry]));
    for (const id of ids) expect(JSON.parse(raw(id)!)).toEqual(byId.get(id));
    expect(store.fillSummaries(0)).toBe(false);
  });

  it("never replaces a newer summary while filling old ones", async () => {
    const { store, provider, project, ids, raw } = await upgraded(4);
    const reopened = new HostEngine(store, { codex: provider });
    cleanups.push(() => reopened.close());
    // A list keeps the old summaries in memory until they are written.
    store.summaries(project.id);
    reopened.updateSession(ids[0], { title: "Renamed", pinned: true });
    store.deleteSession(ids[1]);
    // A change that fails is rolled back and leaves the old state.
    vi.spyOn(store, "save").mockImplementationOnce((value, event) => {
      vi.mocked(store.save).mockRestore();
      store.save(value, event);
      throw new Error("disk full");
    });
    expect(() => reopened.updateSession(ids[2], { title: "Lost" })).toThrow(
      "disk full",
    );
    while (store.fillSummaries(0));
    const titles = new Map(
      store.summaries(project.id).map((entry) => [entry.id, entry.title]),
    );
    expect(titles.get(ids[0])).toBe("Renamed");
    expect(JSON.parse(raw(ids[0])!)).toMatchObject({
      title: "Renamed",
      pinned: true,
    });
    expect(titles.has(ids[1])).toBe(false);
    expect(raw(ids[1])).toBeUndefined();
    expect(titles.get(ids[2])).toBe(store.session(ids[2]).session.title);
    expect(titles.get(ids[2])).not.toBe("Lost");
    expect(raw(ids[3])).toBeTruthy();
  });

  it("stops filling summaries when the host closes and resumes on the next start", async () => {
    const { store, provider, ids, raw } = await upgraded(3);
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const closed = new HostEngine(store, { codex: provider });
    closed.fillSummaries();
    await closed.close();
    closed.fillSummaries();
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(ids.map(raw)).toEqual(ids.map(() => null));

    // A failed write is reported and leaves the host running.
    const failing = new HostEngine(store, { codex: provider });
    cleanups.push(() => failing.close());
    store.db.exec(
      "CREATE TRIGGER refuse BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'refused'); END",
    );
    failing.fillSummaries();
    await vi.waitFor(() => expect(errors).toHaveBeenCalledTimes(1));
    expect(store.allSummaries().length).toBeGreaterThanOrEqual(ids.length);
    store.db.exec("DROP TRIGGER refuse");

    const next = new HostEngine(store, { codex: provider });
    cleanups.push(() => next.close());
    next.fillSummaries();
    await vi.waitFor(() => expect(ids.every(raw)).toBe(true));
    errors.mockRestore();
  });

  it("repairs a damaged summary and skips only a session that is damaged itself", async () => {
    const { store, provider, project, ids, expected } = await upgraded(6);
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const [repairable, lost, shapeless, hollow, runningLost, healthy] = ids;
    const damage = (id: string, column: string, text: string) =>
      store.db
        .prepare(`UPDATE sessions SET ${column}=? WHERE id=?`)
        .run(text, id);
    const row = (id: string) =>
      store.db.prepare("SELECT * FROM sessions WHERE id=?").get(id);
    damage(repairable, "summary", '{"id":"');
    damage(lost, "summary", '{"id":"');
    damage(lost, "snapshot", '{"session":{"secret text');
    damage(shapeless, "snapshot", "{}");
    damage(
      hollow,
      "snapshot",
      JSON.stringify({ session: { id: hollow, blocks: [null] } }),
    );
    // Its summary is fine, but the turn it says is running cannot be ended.
    damage(
      runningLost,
      "summary",
      JSON.stringify({
        ...expected.find((entry) => entry.id === runningLost),
        status: "running",
      }),
    );
    damage(runningLost, "snapshot", "");
    const unreadable = [lost, shapeless, hollow, runningLost];
    const before = unreadable.map(row);

    // A store that has these rows in no cache, as after a restart.
    const reopened = new HostStore(join(project.cwd, "host.db"));
    cleanups.push(() => reopened.close());
    vi.mocked(provider.bind).mockClear();
    const engine = new HostEngine(reopened, { codex: provider });
    cleanups.push(() => engine.close());
    expect(
      vi
        .mocked(provider.bind)
        .mock.calls.map(([id]) => id)
        .sort(),
    ).toEqual([healthy, repairable].sort());

    const listed = () =>
      new Map(reopened.summaries(project.id).map((entry) => [entry.id, entry]));
    for (const filled of [false, true]) {
      if (filled) while (reopened.fillSummaries(0));
      const all = listed();
      for (const id of [lost, shapeless, hollow])
        expect(all.has(id)).toBe(false);
      for (const id of [healthy, repairable])
        expect(all.get(id)).toEqual(expected.find((entry) => entry.id === id));
      expect(all.get(runningLost)?.status).toBe("interrupted");
      expect(reopened.sessions(project.id).map((v) => v.session.id)).toEqual(
        expect.arrayContaining([healthy, repairable]),
      );
    }
    expect(JSON.parse(String(row(repairable)!.summary)).id).toBe(repairable);
    // A branch switch is not blocked by the turn nobody is running.
    await expect(
      engine.withIdleProject(project.id, async () => "switched"),
    ).resolves.toBe("switched");
    // Damaged rows are kept as they were, and each is logged once, without
    // any of its text.
    expect(unreadable.map(row)).toEqual(before);
    expect(errors).toHaveBeenCalledTimes(4);
    expect(errors.mock.calls.flat().join()).not.toContain("secret");
    errors.mockRestore();
  });

  it("retries a failed event write and settles the stopped turn", async () => {
    const { engine, store, turns, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const original = store.save.bind(store);
    let failed = false;
    vi.spyOn(store, "save").mockImplementation((value, event) => {
      if (!failed && (event as { type?: string }).type === "events") {
        failed = true;
        throw new Error("temporary storage error");
      }
      return original(value, event);
    });
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      turns[0].input.onEvent({
        type: "message.delta",
        text: "Retained output",
      });
      turns[0].finish();
      await vi.waitFor(
        () => expect(store.session(id).status).toBe("interrupted"),
        {
          timeout: 4_000,
        },
      );
      expect(
        store
          .session(id)
          .session.blocks.some((block) => block.text === "Retained output"),
      ).toBe(true);
      expect(store.session(id).session.busy).toBe(false);
    } finally {
      log.mockRestore();
    }
  });

  it("retries a failed final settlement", async () => {
    const { engine, store, turns, id } = await setup();
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const original = store.save.bind(store);
    let failed = false;
    vi.spyOn(store, "save").mockImplementation((value, event) => {
      if (!failed && (event as { type?: string }).type === "settled") {
        failed = true;
        throw new Error("temporary storage error");
      }
      return original(value, event);
    });
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      turns[0].finish();
      await vi.waitFor(
        () => expect(store.session(id).status).toBe("interrupted"),
        {
          timeout: 4_000,
        },
      );
      expect(store.session(id).session.busy).toBe(false);
    } finally {
      log.mockRestore();
    }
  });

  it("retains a read of the prior reply during a running turn and on reopening", async () => {
    const { engine, store, turns, id, directory } = await setup();
    const send = async (index: number) => {
      await engine.command({
        type: "send",
        commandId: `send-${index}`,
        sessionId: id,
        text: "Work",
      });
      await vi.waitFor(() => expect(turns).toHaveLength(index + 1));
      return turns[index];
    };
    const first = await send(0);
    first.input.onEvent({ type: "message.delta", text: "reply" });
    first.finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    const reply = store.session(id).unreadReplyId;
    if (!reply) throw new Error("Expected an unread reply");
    const second = await send(1);
    second.input.onEvent({ type: "message.delta", text: "partial" });
    expect(engine.markReplyRead(id, reply)).toBe(true);
    expect(store.session(id).unreadReplyId).toBeNull();
    await engine.command({
      type: "cancel",
      commandId: "cancel",
      sessionId: id,
      runId: store.session(id).runId ?? "",
    });
    second.finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    const reopened = new HostStore(join(directory, "host.db"));
    try {
      expect(reopened.session(id).unreadReplyId).toBeNull();
    } finally {
      reopened.close();
    }
  });

  it("batches streamed output and syncs only changed blocks", async () => {
    const { engine, store, turns, id, project } = await setup();
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    // The first output also records the turn's wait, on the user's block.
    const sent = store.session(id).revision;
    turns[0].input.onEvent({ type: "message.delta", text: "First " });
    await vi.waitFor(() => expect(store.session(id).revision).toBe(sent + 1));
    const first = store.sync(id, sent);
    if (first.kind !== "delta") throw new Error("Expected a delta");
    expect(first.blocks.map((block) => block.role)).toEqual([
      "user",
      "assistant",
    ]);
    expect(first.blocks[0].turnMetrics?.firstTokenMs).toBeGreaterThanOrEqual(0);

    const started = store.session(id).revision;
    for (let index = 0; index < 50; index++)
      turns[0].input.onEvent({
        type: "message.delta",
        text: `chunk ${index} `,
      });
    expect(store.session(id).revision).toBe(started);
    await vi.waitFor(() =>
      expect(store.session(id).revision).toBe(started + 1),
    );
    const sync = store.sync(id, started);
    expect(sync.kind).toBe("delta");
    if (sync.kind !== "delta") return;
    expect(sync.blocks.map((block) => block.role)).toEqual(["assistant"]);
    expect(sync.blockIds).toHaveLength(2);

    turns[0].input.onEvent({
      type: "approval.requested",
      requestId: 1,
      title: "Run a command?",
    });
    expect(store.session(id).revision).toBe(started + 2);

    const streamed = store.session(id).revision;
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(id).status).toBe("idle"));
    const settled = store.sync(id, streamed);
    if (settled.kind !== "delta") throw new Error("Expected a delta");
    expect(
      settled.blocks.some(
        (block) => block.role === "user" && block.durationMs != null,
      ),
    ).toBe(true);
    expect(store.sync(id, store.session(id).revision).kind).toBe("unchanged");
    expect(store.sync(id).kind).toBe("snapshot");
    expect(store.summaries(project.id)[0]).toMatchObject({
      id,
      status: "idle",
      title: "codex · Work",
    });
  });

  it("requires snapshot recovery when the client's event cursor is invalid", async () => {
    const { store, id } = await setup();
    expect(store.events(id, 100_000).snapshot?.session.id).toBe(id);
  });

  it("validates untrusted commands before execution", () => {
    expect(() =>
      parseCommand({ type: "send", commandId: "x", sessionId: "y", text: "" }),
    ).toThrow();
    expect(() =>
      parseCommand({
        type: "create",
        commandId: "x",
        projectId: "y",
        harness: "shell",
        model: "x",
        runtimeMode: "auto",
      }),
    ).toThrow();
    expect(() =>
      parseCommand({
        type: "answer",
        commandId: "x",
        sessionId: "y",
        runId: "z",
        requestId: 1,
        reply: { kind: "answered", answers: { a: [42] } },
      }),
    ).toThrow();
  });

  it("acquires keep-awake while a turn runs, releases on settle, and disposes on close", async () => {
    const directory = mkdtempSync(
      join(realpathSync.native(tmpdir()), "natsu-engine-keepawake-"),
    );
    const store = new HostStore(join(directory, "host.db"));
    const project = store.addProject(directory, "Test");
    const turns: Array<{ finish: () => void }> = [];
    const provider: HostProvider = {
      send: vi.fn(
        () =>
          new Promise<void>((resolve) => {
            turns.push({ finish: resolve });
          }),
      ),
      cancel: vi.fn(async () => {
        turns.at(-1)?.finish();
      }),
      stop: vi.fn(async () => {
        turns.at(-1)?.finish();
      }),
      bind: vi.fn(),
      approve: vi.fn(),
      answer: vi.fn(),
    };
    const keepAwake = {
      acquire: vi.fn(),
      release: vi.fn(),
      dispose: vi.fn(),
    };
    const engine = new HostEngine(store, { codex: provider }, keepAwake);
    cleanups.push(async () => {
      store.close();
      rmSync(directory, { recursive: true, force: true });
    });

    const created = await engine.command({
      type: "create",
      commandId: "create-ka",
      projectId: project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    await engine.command({
      type: "send",
      commandId: "send-ka",
      sessionId: created.sessionId,
      text: "Run turn",
    });

    await vi.waitFor(() => expect(turns).toHaveLength(1));
    expect(keepAwake.acquire).toHaveBeenCalledTimes(1);
    expect(keepAwake.release).not.toHaveBeenCalled();

    turns[0].finish();
    await vi.waitFor(() => expect(keepAwake.release).toHaveBeenCalledTimes(1));

    await engine.close();
    expect(keepAwake.dispose).toHaveBeenCalledTimes(1);
  });

  it("recovers mid-stream incremental deltas deterministically after an abrupt crash", async () => {
    const { directory, engine, store, provider, turns, id, project } =
      await setup();
    await engine.command({
      type: "send",
      commandId: "crash-turn",
      sessionId: id,
      text: "Stream and crash",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));

    turns[0].input.onEvent({
      type: "session.providerBound",
      providerSessionId: "provider-crash-id",
    });
    turns[0].input.onEvent({
      type: "tool.started",
      callId: "call-1",
      title: "Read file",
      kind: "read",
      status: "running",
    });
    turns[0].input.onEvent({
      type: "message.delta",
      text: "Partial streamed reply",
    });
    await vi.waitFor(() =>
      expect(
        store
          .session(id)
          .session.blocks.some((b) => b.text === "Partial streamed reply"),
      ).toBe(true),
    );

    const beforeCrash = store.session(id);
    const deltaCountBefore = Number(
      store.db
        .prepare(
          "SELECT COUNT(*) AS count FROM session_deltas WHERE session_id=?",
        )
        .get(id)!.count,
    );
    expect(deltaCountBefore).toBeGreaterThan(0);
    const snapRevBefore = Number(
      store.db
        .prepare("SELECT snapshot_revision FROM sessions WHERE id=?")
        .get(id)!.snapshot_revision,
    );
    expect(snapRevBefore).toBeLessThan(beforeCrash.revision);

    // Simulate abrupt process crash: copy the live DB + WAL/SHM files before closing
    // the original engine so the restarted store sees the exact uncompacted crash state.
    const crashDir = mkdtempSync(join(tmpdir(), "natsu-crash-copy-"));
    cleanups.push(() => rmSync(crashDir, { recursive: true, force: true }));
    const { copyFileSync, existsSync } = await import("node:fs");
    for (const suffix of ["", "-wal", "-shm"]) {
      const src = join(directory, `host.db${suffix}`);
      if (existsSync(src))
        copyFileSync(src, join(crashDir, `host.db${suffix}`));
    }
    const recoveredStore = new HostStore(join(crashDir, "host.db"));
    cleanups.push(() => recoveredStore.close());
    vi.mocked(provider.bind).mockClear();
    const recoveredEngine = new HostEngine(recoveredStore, {
      codex: provider,
      claude: provider,
    });
    cleanups.push(() => recoveredEngine.close());

    const afterRecovery = recoveredStore.session(id);
    expect(afterRecovery.status).toBe("interrupted");
    expect(afterRecovery.session.busy).toBe(false);
    expect(afterRecovery.revision).toBe(beforeCrash.revision + 1);
    expect(afterRecovery.session.providerSessionId).toBe("provider-crash-id");
    // Preserve exact block IDs and contents from before the crash (plus the trailing interrupted system notice).
    expect(
      afterRecovery.session.blocks
        .slice(0, beforeCrash.session.blocks.length)
        .map((b) => ({ id: b.id, role: b.role, text: b.text })),
    ).toEqual(
      beforeCrash.session.blocks.map((b) => ({
        id: b.id,
        role: b.role,
        text: b.text,
      })),
    );
    expect(afterRecovery.session.blocks.at(-1)).toMatchObject({
      role: "system",
      text: "Host restarted. This turn was interrupted; inspect its work before continuing.",
    });
    expect(provider.bind).toHaveBeenCalledWith(
      id,
      "provider-crash-id",
      beforeCrash.session.cwd,
    );
    expect(recoveredStore.summaries(project.id)[0]).toMatchObject({
      id,
      status: "interrupted",
      revision: afterRecovery.revision,
      providerSessionId: "provider-crash-id",
    });
    // Settlement compacted the delta log and advanced snapshot_revision.
    const deltaCountAfter = Number(
      recoveredStore.db
        .prepare(
          "SELECT COUNT(*) AS count FROM session_deltas WHERE session_id=?",
        )
        .get(id)!.count,
    );
    expect(deltaCountAfter).toBe(0);
    const snapRevAfter = Number(
      recoveredStore.db
        .prepare("SELECT snapshot_revision FROM sessions WHERE id=?")
        .get(id)!.snapshot_revision,
    );
    expect(snapRevAfter).toBe(afterRecovery.revision);

    // Clean up original turn promise so setup()'s engine.close() resolves cleanly.
    turns[0].finish();
  });

  it.each([
    "DELETE FROM session_deltas WHERE revision=3",
    "UPDATE session_deltas SET revision=5 WHERE revision=4",
    "UPDATE session_deltas SET payload=json_set(payload,'$.host.revision',4) WHERE revision=3",
    "DELETE FROM session_deltas WHERE revision=4",
    "DELETE FROM session_deltas",
    "UPDATE sessions SET snapshot_revision=2",
    "UPDATE sessions SET snapshot=json_set(snapshot,'$.session.id','wrong')",
    "UPDATE sessions SET snapshot=json_set(snapshot,'$.revision',0)",
    "UPDATE sessions SET snapshot=json_set(snapshot,'$.session.blocks',json('[null]'))",
  ])("isolates a corrupt log without rewriting it: %s", async (sql) => {
    const { store, id, directory } = await setup();
    expect(store.db.prepare("PRAGMA synchronous").get()?.synchronous).toBe(2);
    const initial = store.session(id);
    for (const revision of [2, 3, 4])
      store.save(
        {
          ...initial,
          revision,
          session: { ...initial.session, title: String(revision) },
        },
        {},
        { incremental: true },
      );
    // Simulate on-disk damage beneath the downgrade guard. Reopening restores it.
    if (sql.startsWith("UPDATE sessions SET snapshot="))
      store.db.exec("DROP TRIGGER protect_pending_snapshot");
    store.db.exec(sql);
    store.save(
      { ...initial, session: { ...initial.session, id: "healthy" } },
      {},
    );
    const rows = () =>
      ["sessions", "session_deltas", "events"].map((table) =>
        store.db.prepare(`SELECT * FROM ${table}`).all(),
      );
    const before = rows();
    const reopened = new HostStore(join(directory, "host.db"));
    cleanups.push(() => reopened.close());
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      expect(reopened.recovery().map((s) => s.id)).toEqual(["healthy"]);
      expect(reopened.readable(id)).toBeUndefined();
      expect(reopened.allSummaries().map((s) => s.id)).toEqual(["healthy"]);
      for (const rev of [1, 3, 4])
        expect(() => reopened.sync(id, rev)).toThrow(/damaged/);
      expect(() => reopened.save({ ...initial, revision: 5 }, {})).toThrow(
        /damaged/,
      );
      reopened.fillSummaries(100);
      reopened.compactPending();
      expect(errors).toHaveBeenCalledTimes(1);
      expect(rows()).toEqual(before);
    } finally {
      errors.mockRestore();
    }
  });

  it("counts UTF-8 bytes across restart and preserves appended blocks", async () => {
    const { store, id, directory } = await setup();
    const base = store.session(id);
    const block = {
      id: "a",
      role: "assistant" as const,
      text: "雪".repeat(90000),
    };
    store.save(
      { ...base, revision: 2, session: { ...base.session, blocks: [block] } },
      {},
      { incremental: true },
    );
    const db = new HostStore(join(directory, "host.db"));
    cleanups.push(() => db.close());
    const next = db.session(id);
    expect(next.session.blocks).toEqual([block]);
    expect(db.sync(id, 2).kind).toBe("unchanged");
    const blocks = [block, { ...block, id: "b" }];
    db.save(
      { ...next, revision: 3, session: { ...next.session, blocks } },
      {},
      { incremental: true },
    );
    expect(db.db.prepare("SELECT 1 FROM session_deltas").get()).toBeUndefined();
    const row = db.db.prepare("SELECT snapshot FROM sessions").get();
    expect(JSON.parse(String(row?.snapshot)).session.blocks).toEqual(blocks);
  });

  it("allows old host writes only after compaction and reopens the result", async () => {
    const { store, id, directory } = await setup();
    const next = store.save(
      { ...store.session(id), revision: 2 },
      {},
      { incremental: true },
    );
    const oldWrite = () =>
      store.transaction(() => {
        store.db
          .prepare("UPDATE sessions SET snapshot=?,summary=? WHERE id=?")
          .run(
            JSON.stringify({ ...next, revision: 3 }),
            JSON.stringify({ ...store.allSummaries()[0], revision: 3 }),
            id,
          );
        store.db.prepare("INSERT INTO events VALUES (?,3,'{}')").run(id);
      });
    expect(oldWrite).toThrow(/pending session deltas/);
    store.compactPending();
    oldWrite();
    const db = new HostStore(join(directory, "host.db"));
    cleanups.push(() => db.close());
    expect(db.session(id).revision).toBe(3);
  });

  it("compacts incremental deltas when count or byte thresholds are reached", async () => {
    const { store, id } = await setup();
    let current = store.session(id);
    const baseRev = current.revision;
    // Append 99 tiny incremental deltas -> stays in session_deltas.
    for (let i = 1; i <= 99; i++) {
      current = store.save(
        {
          ...current,
          revision: current.revision + 1,
          updatedAt: current.updatedAt + i,
          session: {
            ...current.session,
            blocks: [{ id: "b1", role: "assistant", text: `tick ${i}` }],
          },
        },
        { type: "events", events: [] },
        { incremental: true },
      );
    }
    expect(
      Number(
        store.db
          .prepare(
            "SELECT COUNT(*) AS count FROM session_deltas WHERE session_id=?",
          )
          .get(id)!.count,
      ),
    ).toBe(99);
    expect(
      Number(
        store.db
          .prepare("SELECT snapshot_revision FROM sessions WHERE id=?")
          .get(id)!.snapshot_revision,
      ),
    ).toBe(baseRev);

    // 100th incremental save triggers compaction.
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: current.updatedAt + 100,
        session: {
          ...current.session,
          blocks: [{ id: "b1", role: "assistant", text: "tick 100" }],
        },
      },
      { type: "events", events: [] },
      { incremental: true },
    );
    expect(
      Number(
        store.db
          .prepare(
            "SELECT COUNT(*) AS count FROM session_deltas WHERE session_id=?",
          )
          .get(id)!.count,
      ),
    ).toBe(0);
    expect(
      Number(
        store.db
          .prepare("SELECT snapshot_revision FROM sessions WHERE id=?")
          .get(id)!.snapshot_revision,
      ),
    ).toBe(current.revision);

    // Large incremental delta exceeding 512 KiB also triggers compaction.
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: current.updatedAt + 101,
        session: {
          ...current.session,
          blocks: [
            { id: "b1", role: "assistant", text: "x".repeat(520 * 1024) },
          ],
        },
      },
      { type: "events", events: [] },
      { incremental: true },
    );
    expect(
      Number(
        store.db
          .prepare(
            "SELECT COUNT(*) AS count FROM session_deltas WHERE session_id=?",
          )
          .get(id)!.count,
      ),
    ).toBe(0);
    expect(
      Number(
        store.db
          .prepare("SELECT snapshot_revision FROM sessions WHERE id=?")
          .get(id)!.snapshot_revision,
      ),
    ).toBe(current.revision);
  });

  it("upgrades a legacy database without snapshot_revision or session_deltas and isolates damaged deltas", async () => {
    const { directory, store, id, project } = await setup();
    const other = store.save(
      {
        ...store.session(id),
        revision: 1,
        session: { ...store.session(id).session, id: "healthy-session" },
      },
      { type: "init" },
    );
    // Simulate legacy row where snapshot_revision is NULL and corrupt one session's delta.
    store.db
      .prepare("UPDATE sessions SET snapshot_revision = NULL WHERE id = ?")
      .run(id);
    store.db
      .prepare("INSERT INTO session_deltas VALUES (?, ?, ?)")
      .run(id, store.session(id).revision + 1, '{"host":');

    const reopened = new HostStore(join(directory, "host.db"));
    cleanups.push(() => reopened.close());
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      expect(reopened.readable(id)).toBeUndefined();
      // Logged once and does not affect healthy sessions.
      expect(reopened.readable(id)).toBeUndefined();
      expect(errors).toHaveBeenCalledTimes(1);
      expect(reopened.readable(other.session.id)?.session.id).toBe(
        other.session.id,
      );
      expect(reopened.summaries(project.id).map((s) => s.id)).toContain(
        other.session.id,
      );
    } finally {
      errors.mockRestore();
    }
  });

  it("pins >32 active streaming sessions in cache so flushes never fall back to JSON.stringify block diffing", async () => {
    const { engine, store, turns, project } = await setup();
    const sessionIds: string[] = [];
    for (let i = 0; i < 36; i++) {
      const created = await engine.command({
        type: "create",
        commandId: `pin-create-${i}`,
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      });
      const base = store.session(created.sessionId);
      store.save(
        {
          ...base,
          revision: base.revision + 1,
          session: {
            ...base.session,
            blocks: Array.from({ length: 10 }, (_, idx) => ({
              id: `hist-${i}-${idx}`,
              role: "assistant" as const,
              text: `history-sentinel-${i}-${idx}`,
            })),
          },
        },
        { type: "seed" },
      );
      await engine.command({
        type: "send",
        commandId: `pin-send-${i}`,
        sessionId: created.sessionId,
        text: `Prompt ${i}`,
      });
      sessionIds.push(created.sessionId);
    }
    await vi.waitFor(() => expect(turns).toHaveLength(36));

    // Flush the very first session (index 0), which would have been evicted from the 32-entry LRU without pinning.
    const spy = vi.spyOn(JSON, "stringify");
    try {
      turns[0].input.onEvent({ type: "message.delta", text: "pinned delta" });
      await vi.waitFor(() =>
        expect(
          store
            .session(sessionIds[0])
            .session.blocks.some((b) => b.text === "pinned delta"),
        ).toBe(true),
      );
      // None of the historical blocks should have been passed to JSON.stringify during the flush.
      const stringifiedHistoryBlock = spy.mock.calls.some(([arg]) => {
        if (!arg || typeof arg !== "object") return false;
        const text = (arg as { text?: unknown }).text;
        return (
          typeof text === "string" && text.startsWith("history-sentinel-0-")
        );
      });
      expect(stringifiedHistoryBlock).toBe(false);
    } finally {
      spy.mockRestore();
      for (const turn of turns) turn.finish();
    }
  });
});

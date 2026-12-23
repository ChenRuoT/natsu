import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../../sessions/model/session";
import type { HarnessEvent } from "../../../integrations/harness/core/types";
import { SwarmEngine, type SwarmHost, type SwarmStore } from "./engine";
import { DEFAULT_LIMITS, type SwarmProposal } from "./plan";
import type { SwarmRun, TurnOutcome } from "./types";

const choices = [
  { harness: "codex" as const, model: "gpt", name: "GPT" },
  { harness: "claude" as const, model: "haiku", name: "Haiku" },
];

const proposal: SwarmProposal = {
  version: 1,
  kind: "swarm",
  leadId: "lead",
  cwd: "/repo",
  request: "Rewrite the parser",
  author: choices[0],
  choices,
  limits: DEFAULT_LIMITS,
  status: "ready",
  title: "Parser rewrite",
  summary: "A writer and a reviewer",
  members: [
    {
      name: "parser",
      role: "Writes the parser",
      brief: "Rewrite src/parse.ts",
      harness: "codex",
      model: "gpt",
      files: ["src/parse.ts"],
      watches: [],
      wake: true,
    },
    {
      name: "review",
      role: "Reviews the parser",
      brief: "Review what parser posts",
      harness: "claude",
      model: "haiku",
      files: [],
      watches: ["parser"],
      wake: false,
    },
  ],
};

const flush = async () => {
  for (let index = 0; index < 20; index++) await new Promise((resolve) => setTimeout(resolve, 0));
};

function fixture(options: { failSave?: () => boolean; isolation?: "worktree" | "shared" } = {}) {
  const sessions = new Map<string, Session>();
  const session = (id: string) =>
    sessions.get(id) ??
    ({
      id,
      cwd: "/repo",
      title: id,
      harness: "codex",
      blocks: [],
      busy: false,
    } as unknown as Session);
  sessions.set("lead", session("lead"));
  const turns: { id: string; text: string; done: (outcome: TurnOutcome) => void }[] = [];
  const saved: SwarmRun[] = [];
  /** What a writer's checkout holds when its turn ends. */
  const changed: string[] = [];
  /** Writers whose checkout currently holds unmerged changes. */
  const dirty = new Set<string>();
  const host: SwarmHost = {
    session: (id) => session(id),
    sessions: () => [...sessions.values()],
    choices: () =>
      choices.map((choice) => ({
        harness: choice.harness,
        models: [{ id: choice.model, name: choice.name }],
      })),
    prepare: vi.fn(async (run, member) => ({
      workspace:
        member.files.length && run.isolation !== "shared"
          ? {
              id: `wt-${member.name}`,
              projectCwd: "/repo",
              checkoutCwd: `/wt/${member.name}`,
              kind: "worktree" as const,
            }
          : run.workspace,
    })),
    merge: vi.fn(async () => ({ files: ["src/parse.ts"] })),
    discard: vi.fn(
      async (_run, entry, onlyIfUnchanged) => !onlyIfUnchanged || !dirty.has(entry.name),
    ),
    changes: vi.fn(async () => changed),
    submit: vi.fn((id, text, done) => {
      turns.push({ id, text, done });
    }),
    stop: vi.fn(async () => {}),
    steer: vi.fn(async () => {}),
    respondApproval: vi.fn(),
    answerQuestion: vi.fn(),
  };
  const store: SwarmStore = {
    save: vi.fn(async (run) => {
      if (options.failSave?.()) throw new Error("disk full");
      saved.push(run);
    }),
    list: vi.fn(async () => []),
    board: vi.fn(async (id) => `/tmp/natsu-swarm-${id}/board.md`),
    enable: vi.fn(async () => "natsu"),
    disable: vi.fn(async () => {}),
    scopes: vi.fn(async (cwd: string, files: string[]) => files.map((file) => `${cwd}/${file}`)),
    resolvePath: vi.fn(async (path) => path),
    isolation: vi.fn(async () => options.isolation ?? "worktree"),
  };
  let now = 1_000;
  const engine = new SwarmEngine(store, () => (now += 1000));
  engine.bind(host);
  const run = () => engine.run("plan")!;
  const pending = (id: string) => turns.filter((turn) => turn.id === id);
  const finish = (id: string, text: string) => {
    const turn = pending(id).at(-1)!;
    turns.splice(turns.indexOf(turn), 1);
    turn.done({ status: "completed", text });
  };
  return {
    engine,
    host,
    store,
    turns,
    saved,
    run,
    pending,
    finish,
    changed,
    dirty,
    session: sessions,
  };
}

describe("Swarm engine", () => {
  beforeEach(() => vi.spyOn(console, "error").mockImplementation(() => {}));

  it("runs a swarm from briefs to posts, wakes, a guarded merge and finish", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const parserId = swarm.run().members[0].sessionId;
    const reviewId = swarm.run().members[1].sessionId;
    expect(swarm.run().posts.map((post) => [post.from, post.to, !!post.quiet])).toEqual([
      ["lead", ["parser"], false],
      ["lead", ["review"], true],
    ]);
    // Only parser starts; review waits for a post that reaches it.
    expect(swarm.pending(parserId)).toHaveLength(1);
    expect(swarm.pending(reviewId)).toHaveLength(0);
    expect(swarm.pending(parserId)[0].text).toContain("Rewrite src/parse.ts");
    expect(swarm.pending(parserId)[0].text).toContain("/tmp/natsu-swarm-plan/board.md");

    swarm.finish(parserId, "The lexer is rewritten. @lead please look.");
    await flush();
    expect(swarm.run().posts.at(-1)).toMatchObject({ n: 3, from: "parser", to: ["lead"] });
    // review watches parser, so the post wakes it; the lead was mentioned.
    expect(swarm.pending(reviewId)).toHaveLength(1);
    expect(swarm.pending(reviewId)[0].text).toContain("#2 lead → review");
    expect(swarm.pending(reviewId)[0].text).toContain("#3 parser → lead");
    expect(swarm.pending("lead")).toHaveLength(1);
    expect(swarm.pending("lead")[0].text).toContain("Posts to you:");

    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).rejects.toThrow(
      /review watches parser and has not/,
    );
    swarm.finish(reviewId, "Looks right. @lead");
    await flush();
    // A closing note that mentions nobody wakes no watcher, so it does not
    // hold the merge either.
    await swarm.engine.post("plan", ["parser"], "Anything left?");
    await flush();
    swarm.finish(parserId, "No open items.");
    await flush();
    expect(swarm.run().posts.at(-1)).toMatchObject({ from: "parser", to: [] });
    expect(swarm.pending(reviewId)).toHaveLength(0);
    // review is read-only: it works in the lead's checkout and has none of its own.
    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).resolves.toMatchObject({
      merged: true,
      note: "/repo now holds parser's changes with everything merged before. No other member has a checkout of its own.",
    });
    expect(swarm.host.merge).toHaveBeenCalledOnce();
    expect(swarm.run().members[0].workspace).toBeUndefined();
    await expect(swarm.engine.act("plan", "finish", {})).resolves.toEqual({ finished: true });
    expect(swarm.run().status).toBe("finished");
    expect(swarm.store.disable).toHaveBeenCalledWith("lead");
    // Members' and the lead's turns all count against the budget.
    expect(swarm.run().turns).toBeGreaterThanOrEqual(3);
  });

  it("tells the lead which checkouts a merge did not reach", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", {
      ...proposal,
      members: [
        proposal.members[0],
        {
          ...proposal.members[0],
          name: "format",
          role: "Writes the formatter",
          brief: "Write src/format.ts",
          files: ["src/format.ts"],
        },
      ],
    });
    await flush();
    const [parser, format] = swarm.run().members;
    swarm.dirty.add("format");
    swarm.finish(parser.sessionId, "Parser done. @lead");
    swarm.finish(format.sessionId, "Formatter done. @lead");
    await flush();
    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).resolves.toMatchObject({
      note: "/repo now holds parser's changes. format has a checkout created before this merge, which does not hold them.",
    });
    swarm.dirty.delete("format");
    await expect(swarm.engine.act("plan", "merge", { member: "format" })).resolves.toMatchObject({
      note: "/repo now holds format's changes with everything merged before. No other member has a checkout of its own.",
    });
  });

  it("outside Git, writers share the lead's folder and nothing is merged", async () => {
    const swarm = fixture({ isolation: "shared" });
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    expect(swarm.run().isolation).toBe("shared");
    const parser = swarm.run().members[0];
    expect(parser.workspace?.checkoutCwd).toBe("/repo");
    expect(parser.writeScopes).toEqual(["/repo/src/parse.ts"]);
    const prompt = swarm.pending(parser.sessionId)[0].text;
    expect(prompt).toContain("You write only src/parse.ts in the project folder /repo");
    expect(prompt).toContain("your writes land in the project as you make them");
    swarm.finish(parser.sessionId, "Done. @lead");
    await flush();
    expect(swarm.pending("lead")[0].text).toContain("the folder every writer edits");
    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).resolves.toMatchObject({
      merged: false,
    });
    expect(swarm.host.merge).not.toHaveBeenCalled();
    // review watches parser and is still in its turn; finish waits for it.
    const reviewId = swarm.run().members[1].sessionId;
    swarm.finish(reviewId, "Fine. @lead");
    await flush();
    await expect(swarm.engine.act("plan", "finish", {})).resolves.toEqual({ finished: true });
    expect(swarm.host.discard).not.toHaveBeenCalled();
  });

  it("applies a lead request once and rejects unknown fields", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const post = { to: ["review"], text: "Start reviewing" };
    const first = await swarm.engine.handle("lead", "req-1", "post", post);
    expect(await swarm.engine.handle("lead", "req-1", "post", post)).toEqual(first);
    expect(swarm.run().posts.filter((entry) => entry.text === "Start reviewing")).toHaveLength(1);
    await expect(
      swarm.engine.handle("lead", "req-1", "post", { ...post, text: "other" }),
    ).rejects.toThrow(/different input/);
    expect(() => swarm.engine.handle("lead", "req-2", "post", { ...post, urgent: true })).toThrow(
      /Unknown post field/,
    );
  });

  it("stops a member that writes outside its files and tells the lead", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const parser = swarm.run().members[0];
    swarm.engine.observe(parser.sessionId, {
      type: "tool.started",
      callId: "c1",
      title: "Edit",
      paths: ["README.md"],
      preview: { kind: "write", path: "README.md" },
    } as unknown as HarnessEvent);
    await flush();
    expect(swarm.run().members[0]).toMatchObject({ state: "stopped", stoppedBy: "boundary" });
    expect(swarm.run().members[0].note).toMatch(/README\.md/);
    expect(swarm.host.stop).toHaveBeenCalledWith(parser.sessionId);
    const wake = swarm.pending("lead").at(-1)!.text;
    expect(wake).toContain("parser was stopped at a boundary");
    // The brief it was already given does not restart it: it waits for the lead.
    expect(swarm.run().members[0].seen).toBe(2);
    expect(swarm.pending(parser.sessionId)).toHaveLength(1);
    await swarm.engine.handle("lead", "fix", "post", {
      to: ["parser"],
      text: "Keep to src/parse.ts",
    });
    await flush();
    expect(swarm.pending(parser.sessionId)).toHaveLength(2);
    expect(swarm.pending(parser.sessionId)[1].text).toContain("Keep to src/parse.ts");
    expect(swarm.pending(parser.sessionId)[1].text).not.toContain("#1 lead");
  });

  it("stops a writer whose checkout holds changes outside its files when its turn ends", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const parser = swarm.run().members[0];
    // No tool event reported this one: a shell command wrote it.
    swarm.changed.push("/wt/parser/src/parse.ts", "/wt/parser/package.json");
    swarm.finish(parser.sessionId, "Done. @lead");
    await flush();
    expect(swarm.host.changes).toHaveBeenCalledOnce();
    expect(swarm.run().posts.at(-1)).toMatchObject({ from: "parser", to: ["lead"] });
    expect(swarm.run().members[0]).toMatchObject({
      state: "stopped",
      stoppedBy: "boundary",
      turns: 1,
    });
    expect(swarm.run().members[0].note).toMatch(
      /changes package\.json, outside its files \(src\/parse\.ts\)/,
    );
    expect(swarm.pending("lead").at(-1)!.text).toContain("parser was stopped at a boundary");
    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).rejects.toThrow(
      /stopped at a boundary/,
    );
    // The read-only reviewer has no checkout of its own to check.
    const reviewId = swarm.run().members[1].sessionId;
    swarm.finish(reviewId, "Seen.");
    await flush();
    expect(swarm.host.changes).toHaveBeenCalledOnce();
  });

  it("raises the budget only by the user's hand and pauses when saving fails", async () => {
    let fail = false;
    const swarm = fixture({ failSave: () => fail });
    await swarm.engine.start("lead", "plan", { ...proposal, limits: { active: 1, turns: 4 } });
    await flush();
    await swarm.engine.extend("plan", 20);
    expect(swarm.run().limits.turns).toBe(24);
    await expect(swarm.engine.extend("plan", 0)).rejects.toThrow(/between/);
    fail = true;
    await expect(swarm.engine.post("plan", ["parser"], "hello")).rejects.toThrow(/disk full/);
    expect(swarm.run().status).toBe("paused");
    expect(swarm.run().error).toMatch(/Could not save/);
    expect(swarm.run().members[0]).toMatchObject({ state: "stopped", stoppedBy: "interrupt" });
  });

  it("unlocks the lead checkout in worktree mode, locks member worktrees, and guards shared folders", async () => {
    const worktreeSwarm = fixture({ isolation: "worktree" });
    await worktreeSwarm.engine.start("lead", "plan", proposal);
    await flush();
    expect(worktreeSwarm.store.enable).toHaveBeenCalledWith("lead", "/repo", false);
    worktreeSwarm.session.set("outsider-lead", {
      id: "outsider-lead",
      cwd: "/repo/src",
      title: "outsider-lead",
      harness: "antigravity",
      blocks: [],
      busy: false,
    } as unknown as Session);
    worktreeSwarm.session.set("outsider-wt", {
      id: "outsider-wt",
      cwd: "/repo",
      worktreeCwd: "/wt/parser",
      title: "outsider-wt",
      harness: "antigravity",
      blocks: [],
      busy: false,
    } as unknown as Session);

    // Worktree mode allows independent work in the lead checkout, while keeping
    // member worktrees strictly exclusive (even in Plan mode).
    expect(worktreeSwarm.engine.submissionError("outsider-lead")).toBeNull();
    expect(worktreeSwarm.engine.submissionError("outsider-wt")).toContain("active swarm member");
    expect(worktreeSwarm.engine.submissionError("outsider-wt", false, true)).toContain(
      "active swarm member",
    );
    expect(worktreeSwarm.engine.submissionError("lead")).toBeNull();

    // Shared-folder mode keeps the lead checkout write-locked, while allowing Plan turns.
    const sharedSwarm = fixture({ isolation: "shared" });
    await sharedSwarm.engine.start("lead", "plan", proposal);
    await flush();
    expect(sharedSwarm.store.enable).toHaveBeenCalledWith("lead", "/repo", true);
    sharedSwarm.session.set("outsider-shared", {
      id: "outsider-shared",
      cwd: "/repo/src",
      title: "outsider-shared",
      harness: "antigravity",
      blocks: [],
      busy: false,
    } as unknown as Session);
    expect(sharedSwarm.engine.submissionError("outsider-shared")).toContain("active swarm");
    expect(sharedSwarm.engine.submissionError("outsider-shared", false, true)).toBeNull();
  });

  it("reopens a finished or stopped swarm with fresh control, budget top-up, and preserved members", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", { ...proposal, limits: { active: 2, turns: 4 } });
    await flush();
    const parser = swarm.run().members[0];
    const review = swarm.run().members[1];
    swarm.finish(parser.sessionId, "Done round 1. @lead");
    await flush();
    swarm.finish(review.sessionId, "Looks good. @lead");
    await flush();
    await swarm.engine.act("plan", "merge", { member: "parser" });
    await swarm.engine.act("plan", "finish", {});
    expect(swarm.run().status).toBe("finished");
    expect(Object.keys(swarm.run().requests).length).toBeGreaterThan(0);

    const epochBefore = swarm.run().epoch;
    const turnsBefore = swarm.run().limits.turns;
    await swarm.engine.reopen("plan", ["lead"], "Now add edge-case handling");
    await flush();
    expect(swarm.run().status).toBe("active");
    expect(swarm.run().epoch).not.toBe(epochBefore);
    expect(swarm.run().limits.turns).toBe(turnsBefore + 20);
    expect(swarm.run().requests).toEqual({});
    expect(swarm.store.enable).toHaveBeenCalledTimes(2);
    expect(swarm.host.stop).toHaveBeenCalledWith("lead");
    expect(swarm.run().members[0].sessionId).toBe(parser.sessionId);
    expect(swarm.pending("lead").at(-1)?.text).toContain("Now add edge-case handling");

    // Stopping mid-turn and reopening resets swarm-stopped members to idle without
    // re-firing pre-stop tasks when only the lead is addressed.
    await swarm.engine.post("plan", ["parser"], "Work on edge cases");
    await flush();
    expect(swarm.run().members[0].state).toBe("running");
    await swarm.engine.stop("plan");
    expect(swarm.run().status).toBe("stopped");
    expect(swarm.run().members[0]).toMatchObject({
      state: "stopped",
      stoppedBy: "lead",
      note: "The swarm was stopped.",
    });

    const parserTurnsBefore = swarm.pending(parser.sessionId).length;
    await swarm.engine.reopen("plan", ["lead"], "Let's try another approach");
    await flush();
    expect(swarm.run().status).toBe("active");
    expect(swarm.run().members[0].state).toBe("idle");
    // Only the lead woke; parser did not spuriously re-run the pre-stop task.
    expect(swarm.pending(parser.sessionId)).toHaveLength(parserTurnsBefore);
    expect(swarm.pending("lead").at(-1)?.text).toContain("Let's try another approach");
  });

  it("persists preferences on board and accepts modelSettings on add", async () => {
    const swarm = fixture();
    const preferences = {
      kinds: {
        execute: {
          harness: "codex" as const,
          model: "gpt",
          name: "GPT",
          modelSettings: { reasoning: "high" },
        },
      },
    };
    await swarm.engine.start("lead", "plan", { ...proposal, preferences });
    await flush();
    const board = (await swarm.engine.handle("lead", "b1", "board", {})) as {
      preferences?: typeof preferences;
    };
    expect(board.preferences).toEqual(preferences);

    await expect(
      swarm.engine.handle("lead", "add-1", "add", {
        name: "tests",
        role: "Writes unit tests",
        brief: "Cover edge cases",
        harness: "codex",
        model: "gpt",
        modelSettings: { reasoning: "high" },
        files: ["tests"],
        wake: false,
      }),
    ).resolves.toMatchObject({ name: "tests" });
    expect(swarm.run().members.find((entry) => entry.name === "tests")?.modelSettings).toEqual({
      reasoning: "high",
    });
    await expect(
      swarm.engine.handle("lead", "add-bad", "add", {
        name: "bad",
        role: "Bad settings",
        brief: "Should fail",
        harness: "codex",
        model: "gpt",
        modelSettings: "not-an-object",
        files: [],
      }),
    ).rejects.toThrow(/Invalid model settings/);
  });

  it("rescopes an idle clean member and blocks busy, overlapping, or dirty rescopes", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const parser = swarm.run().members[0];

    // Refused while running.
    await expect(
      swarm.engine.handle("lead", "sc-busy", "scope", {
        member: "parser",
        files: ["src/lexer.ts"],
      }),
    ).rejects.toThrow(/running/);

    swarm.finish(parser.sessionId, "Checked code.");
    await flush();

    // Refused while dirty.
    swarm.dirty.add("parser");
    await expect(
      swarm.engine.handle("lead", "sc-dirty", "scope", {
        member: "parser",
        files: ["src/lexer.ts"],
      }),
    ).rejects.toThrow(/unmerged changes/);

    // Allowed once clean: recycles stale worktree and updates files/scopes.
    swarm.dirty.delete("parser");
    await expect(
      swarm.engine.handle("lead", "sc-ok", "scope", { member: "parser", files: ["src/lexer.ts"] }),
    ).resolves.toEqual({ member: "parser", files: ["src/lexer.ts"] });
    expect(swarm.run().members[0]).toMatchObject({
      files: ["src/lexer.ts"],
      scopes: ["/repo/src/lexer.ts"],
      workspace: undefined,
      writeScopes: undefined,
    });

    // Overlapping scope with another live member is rejected.
    await expect(
      swarm.engine.handle("lead", "sc-overlap", "scope", {
        member: "review",
        files: ["src/lexer.ts"],
      }),
    ).rejects.toThrow(/already writes/);

    // Read-only member can be promoted to writer, and writer can become read-only.
    await expect(
      swarm.engine.handle("lead", "sc-promote", "scope", { member: "review", files: ["docs"] }),
    ).resolves.toEqual({ member: "review", files: ["docs"] });
    await expect(
      swarm.engine.handle("lead", "sc-ro", "scope", { member: "parser", files: [] }),
    ).resolves.toEqual({ member: "parser", files: [], readOnly: true });
    expect(swarm.run().members[0].files).toEqual([]);
  });

  it("recycles clean idle sibling checkouts on merge while preserving dirty ones", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", {
      ...proposal,
      members: [
        proposal.members[0],
        {
          ...proposal.members[0],
          name: "clean",
          role: "Clean idle writer",
          brief: "Inspect src/clean.ts",
          files: ["src/clean.ts"],
        },
        {
          ...proposal.members[0],
          name: "dirty",
          role: "Dirty idle writer",
          brief: "Edit src/dirty.ts",
          files: ["src/dirty.ts"],
        },
      ],
    });
    await flush();
    const [parser, clean, dirty] = swarm.run().members;
    swarm.dirty.add("dirty");
    swarm.finish(parser.sessionId, "Parser done. @lead");
    swarm.finish(clean.sessionId, "Only read files, no edits. @lead");
    swarm.finish(dirty.sessionId, "Edited src/dirty.ts. @lead");
    await flush();

    await expect(swarm.engine.act("plan", "merge", { member: "parser" })).resolves.toMatchObject({
      merged: true,
      refreshed: ["clean"],
      note: "/repo now holds parser's changes. dirty has a checkout created before this merge, which does not hold them.",
    });
    expect(swarm.run().members.find((entry) => entry.name === "clean")?.workspace).toBeUndefined();
    expect(swarm.run().members.find((entry) => entry.name === "dirty")?.workspace).toBeDefined();
  });

  it("reports member contextPercent on board and rolls request receipts past 500 commands", async () => {
    const swarm = fixture();
    await swarm.engine.start("lead", "plan", proposal);
    await flush();
    const parser = swarm.run().members[0];
    swarm.session.set(parser.sessionId, {
      id: parser.sessionId,
      cwd: "/repo",
      title: "parser",
      harness: "codex",
      blocks: [],
      busy: false,
      context: { used: 120_000, window: 200_000 },
    } as unknown as Session);

    const board = (await swarm.engine.handle("lead", "b-ctx", "board", {})) as {
      members: { name: string; contextPercent?: number }[];
    };
    expect(board.members.find((entry) => entry.name === "parser")?.contextPercent).toBe(60);
    expect(board.members.find((entry) => entry.name === "review")?.contextPercent).toBeUndefined();

    // Seed 520 prior receipts and ensure commands keep succeeding with a rolling window <= 500.
    const seeded = Object.fromEntries(
      Array.from({ length: 520 }, (_, i) => [`old-${i}`, { signature: "s", result: { ok: true } }]),
    );
    (swarm.run() as { requests: Record<string, { signature: string; result: unknown }> }).requests =
      seeded;
    await expect(
      swarm.engine.handle("lead", "req-fresh", "post", {
        to: ["review"],
        text: "Still working past 500 commands",
        quiet: true,
      }),
    ).resolves.toMatchObject({ n: expect.any(Number) });
    expect(Object.keys(swarm.run().requests).length).toBe(500);
    expect(swarm.run().requests["req-fresh"]).toBeDefined();
    expect(swarm.run().requests["old-0"]).toBeUndefined();
  });
});

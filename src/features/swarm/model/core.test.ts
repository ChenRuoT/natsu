import { describe, expect, it } from "vitest";
import {
  addPost,
  boardMarkdown,
  inbox,
  jumpTarget,
  leadRuntime,
  leadWake,
  leadWakeText,
  MAX_BOARD,
  MAX_POST,
  memberTurn,
  mentionSegments,
  mentions,
  meter,
  nextTurns,
  quiet,
  replyPost,
  rounds,
  wanted,
} from "./core";
import type { SwarmMember, SwarmPost, SwarmRun } from "./types";

const at = 1_000_000;

function mate(name: string, patch: Partial<SwarmMember> = {}): SwarmMember {
  return {
    name,
    sessionId: `s-${name}`,
    role: `${name} role`,
    harness: "codex",
    model: "gpt",
    files: [`src/${name}`],
    scopes: [`/repo/src/${name}`],
    watches: [],
    state: "idle",
    seen: 0,
    turns: 0,
    ...patch,
  };
}

function swarmOf(members: SwarmMember[], patch: Partial<SwarmRun> = {}): SwarmRun {
  return {
    version: 1,
    id: "run",
    leadId: "lead-session",
    title: "Parser rewrite",
    goal: "Rewrite the parser",
    workspace: { id: "repo", projectCwd: "/repo", checkoutCwd: "/repo", kind: "main" },
    status: "active",
    limits: { active: 2, turns: 10 },
    choices: [],
    members,
    posts: [],
    turns: 0,
    leadSeen: 0,
    announced: [],
    startedAt: at,
    cli: "natsu",
    epoch: "e",
    requests: {},
    ...patch,
  };
}

describe("Swarm core", () => {
  it("finds only known @mentions, not emails or paths", () => {
    const known = new Set(["parser", "lead", "all"]);
    expect(
      mentions(
        "@parser please. cc mail@parser.dev, see ./@parser and @nobody; @LEAD @parser",
        known,
      ),
    ).toEqual(["parser", "lead"]);
  });

  it("cuts a text into mentions that join back to the original", () => {
    const known = new Set(["parser", "lead", "all"]);
    const text = "@parser see `@lead` and mail@parser.dev, then ping @Lead, @nobody.";
    const segments = mentionSegments(text, known);
    expect(segments.map((entry) => entry.text).join("")).toBe(text);
    expect(segments.filter((entry) => entry.mention)).toEqual([
      { text: "@parser", mention: "parser" },
      { text: "@Lead", mention: "lead" },
    ]);
    expect(mentionSegments("no one here", known)).toEqual([{ text: "no one here" }]);
    expect(mentionSegments("", known)).toEqual([]);
  });

  it("opens a round when the lead or user speaks after members", () => {
    const post = (n: number, from: string): SwarmPost => ({ n, from, to: [], text: "x", at });
    expect(rounds([])).toEqual([]);
    expect(
      rounds([
        post(1, "lead"),
        post(2, "lead"),
        post(3, "parser"),
        post(4, "docs"),
        post(5, "user"),
        post(6, "lead"),
        post(7, "parser"),
        post(8, "lead"),
      ]),
    ).toEqual([1, 1, 1, 1, 2, 2, 2, 3]);
    // A board that starts with a member's post still has a first round.
    expect(rounds([post(1, "parser"), post(2, "lead")])).toEqual([1, 2]);
  });

  it("leads an @name to the member's reply, else its latest earlier post", () => {
    const post = (n: number, from: string): SwarmPost => ({ n, from, to: [], text: "x", at });
    const posts = [post(1, "parser"), post(2, "lead"), post(3, "parser"), post(4, "parser")];
    expect(jumpTarget(posts, "parser", 2)).toBe(3);
    expect(jumpTarget(posts, "parser", 4)).toBe(3);
    expect(jumpTarget(posts, "lead", 1)).toBe(2);
    expect(jumpTarget(posts, "docs", 2)).toBeUndefined();
  });

  it("does not read code or longer tokens as mentions", () => {
    const known = new Set(["types", "app", "param", "lead", "parser"]);
    expect(
      mentions(
        [
          "Installed @types/node and kept @app.route as it was.",
          "```py\n@app\ndef handler(): ...\n```",
          "The `@param` tag is documented. Over to you, @parser.",
          "@lead请看一下",
        ].join("\n"),
        known,
      ),
    ).toEqual(["parser", "lead"]);
  });

  it("refuses a post that would outgrow what the swarm can save", () => {
    let run = swarmOf([mate("parser")]);
    const long = "x".repeat(MAX_POST);
    for (let index = 0; index < MAX_BOARD / MAX_POST; index++)
      run = addPost(run, "lead", { to: ["parser"], text: long }, at);
    expect(() => addPost(run, "lead", { to: ["parser"], text: "one more" }, at)).toThrow(
      /at most 2000000 characters/,
    );
  });

  it("delivers posts by mention, to all, and to watchers, never back to the author", () => {
    let run = swarmOf([mate("parser"), mate("tests", { watches: ["parser"] }), mate("docs")]);
    run = addPost(run, "parser", { to: ["lead"], text: "Done with the lexer" }, at);
    run = addPost(run, "lead", { to: ["all"], text: "Everyone: rebase" }, at);
    run = addPost(run, "docs", { to: ["parser"], text: "Which API?" }, at);
    const [parser, tests, docs] = run.members;
    expect(inbox(run, parser).map((post) => post.n)).toEqual([2, 3]);
    expect(inbox(run, tests).map((post) => post.n)).toEqual([1, 2]);
    expect(inbox(run, docs).map((post) => post.n)).toEqual([2]);
    expect(inbox(run, parser, 2).map((post) => post.n)).toEqual([2]);
  });

  it("rejects posts to unknown, retired or self recipients", () => {
    const run = swarmOf([mate("parser"), mate("old", { state: "retired" })]);
    expect(() => addPost(run, "parser", { to: ["ghost"], text: "x" }, at)).toThrow(
      /Unknown member/,
    );
    expect(() => addPost(run, "parser", { to: ["old"], text: "x" }, at)).toThrow(/retired/);
    expect(() => addPost(run, "parser", { to: ["parser"], text: "x" }, at)).toThrow(/author/);
    expect(() => addPost(run, "parser", { to: [], text: "  " }, at)).toThrow(/text/);
  });

  it("turns a final reply into a post addressed by its mentions", () => {
    const run = swarmOf([mate("parser"), mate("tests"), mate("old", { state: "retired" })]);
    const post = replyPost(run, run.members[0], "@tests the API is ready. @old @parser @lead");
    expect(post.to).toEqual(["tests", "lead"]);
    expect(replyPost(run, run.members[0], "  ").text).toMatch(/without a reply/);
  });

  it("says where and how much it cut from a reply longer than a post", () => {
    const run = swarmOf([mate("parser")]);
    const exact = "a".repeat(MAX_POST);
    expect(replyPost(run, run.members[0], exact).text).toBe(exact);
    const reply = `HEAD${"a".repeat(15_000)} @lead ${"b".repeat(15_000)}TAIL`;
    const { text, to } = replyPost(run, run.members[0], reply);
    expect(text.length).toBeLessThanOrEqual(MAX_POST);
    expect(text.startsWith("HEADaaa")).toBe(true);
    expect(text.endsWith("bbbTAIL")).toBe(true);
    // The mention sat in the part that was cut; it is read from the whole reply.
    expect(text).not.toContain("@lead");
    expect(to).toEqual(["lead"]);
    const [note, omitted] = text.match(
      /\n… \((\d+) characters omitted here: a post holds at most 20000\)\n/,
    )!;
    expect(Number(omitted)).toBe(reply.length - (text.length - note.length));
  });

  it("wakes members for mail, holds quiet posts, and restarts stopped members only for the lead", () => {
    let run = swarmOf([
      mate("parser"),
      mate("tests", { state: "stopped", stoppedBy: "failure" }),
      mate("docs"),
    ]);
    run = addPost(run, "lead", { to: ["docs"], text: "Wait for parser", quiet: true }, at);
    run = addPost(run, "parser", { to: ["tests"], text: "Please rerun" }, at);
    const [parser, tests, docs] = run.members;
    expect(wanted(run, parser)).toBe(false);
    expect(wanted(run, docs)).toBe(false);
    expect(wanted(run, tests)).toBe(false);
    // A post to everyone is not a decision to restart a stopped member.
    run = addPost(run, "lead", { to: ["all"], text: "Status?" }, at);
    expect(wanted(run, run.members[1])).toBe(false);
    expect(wanted(run, run.members[2])).toBe(true);
    run = addPost(run, "user", { to: ["tests"], text: "Try again" }, at);
    expect(wanted(run, run.members[1])).toBe(true);
    expect(wanted(run, mate("x", { retry: "resume" }))).toBe(true);
  });

  it("delivers a post that mentions nobody to watchers without waking them", () => {
    let run = swarmOf([mate("parser"), mate("review", { watches: ["parser"] })]);
    run = addPost(run, "parser", { to: [], text: "No open items." }, at);
    const review = run.members[1];
    expect(inbox(run, review).map((post) => post.n)).toEqual([1]);
    expect(wanted(run, review)).toBe(false);
    run = addPost(run, "parser", { to: ["lead"], text: "Ready for review" }, at);
    expect(wanted(run, run.members[1])).toBe(true);
    expect(inbox(run, run.members[1]).map((post) => post.n)).toEqual([1, 2]);
  });

  it("starts the members waiting longest, within the slots and the budget", () => {
    let run = swarmOf([mate("a"), mate("b"), mate("c"), mate("d", { state: "running" })]);
    run = addPost(run, "lead", { to: ["c"], text: "first" }, at);
    run = addPost(run, "lead", { to: ["b"], text: "second" }, at);
    run = addPost(run, "lead", { to: ["a"], text: "third" }, at);
    expect(nextTurns(run).map((entry) => entry.name)).toEqual(["c"]);
    run = { ...run, members: run.members.map((entry) => ({ ...entry, state: "idle" as const })) };
    expect(nextTurns(run).map((entry) => entry.name)).toEqual(["c", "b"]);
    expect(nextTurns({ ...run, turns: 9 }).map((entry) => entry.name)).toEqual(["c"]);
    expect(nextTurns({ ...run, turns: 10 })).toEqual([]);
    expect(nextTurns({ ...run, status: "paused" })).toEqual([]);
  });

  it("wakes the lead for mail, events and a quiet swarm with unseen posts, once per event", () => {
    let run = swarmOf([mate("parser", { state: "running" })]);
    run = addPost(run, "parser", { to: [], text: "progress note" }, at);
    expect(leadWake(run)).toBeNull();
    run = addPost(run, "parser", { to: ["lead"], text: "Question for you" }, at);
    expect(leadWake(run)?.mail.map((post) => post.n)).toEqual([2]);
    run = {
      ...run,
      leadSeen: 2,
      members: [
        mate("parser", {
          state: "stopped",
          stoppedBy: "boundary",
          stoppedAt: 5,
          note: "wrote README",
        }),
      ],
    };
    const wake = leadWake(run)!;
    expect(wake.events.map((event) => event.key)).toEqual(["stop:parser:5"]);
    expect(wake.quiet).toBe(true);
    expect(leadWake({ ...run, announced: ["stop:parser:5"] })).toBeNull();
    const spent = swarmOf([mate("parser")], { turns: 10 });
    expect(leadWake(spent)?.events.map((event) => event.key)).toEqual(["budget:10"]);
    expect(
      leadWake({ ...spent, announced: ["budget:10"], limits: { active: 2, turns: 30 } }),
    ).toBeNull();
    expect(quiet(spent)).toBe(true);
  });

  it("writes the meter, the member turn and the lead wake as descriptions, not workflows", () => {
    let run = swarmOf([mate("parser", { state: "running" }), mate("tests", { state: "stopped" })], {
      turns: 3,
      boardFile: "/tmp/board.md",
    });
    run = addPost(run, "lead", { to: ["tests"], text: "Cover the lexer" }, at);
    expect(meter(run, at + 18 * 60_000)).toBe(
      "[swarm] turn 3/10 · running: parser · stopped: tests · board #1 · 18m",
    );
    const first = memberTurn(run, run.members[1], { now: at, checkout: "/wt/tests" });
    expect(first.startsWith("[swarm] turn 3/10")).toBe(true);
    expect(first).toContain("#1 lead → tests\nCover the lexer");
    expect(first).toMatch(
      /<natsu_assignment>[\s\S]*You are "tests"[\s\S]*Goal: Rewrite the parser[\s\S]*<\/natsu_assignment>$/,
    );
    expect(first).toContain("You write only src/tests in your own checkout /wt/tests");
    const later = memberTurn(
      run,
      { ...run.members[1], turns: 1, retry: "You were interrupted" },
      { now: at },
    );
    expect(later).toContain("Natsu: You were interrupted");
    expect(later).not.toContain("Goal:");
    expect(later).toContain("/tmp/board.md");
    const wake = leadWakeText(
      run,
      leadWake(addPost(run, "tests", { to: ["lead"], text: "Done" }, at))!,
      at,
    );
    expect(wake).toContain("Posts to you:");
    expect(wake).toContain("#2 tests → lead\nDone");
    expect(boardMarkdown(run)).toContain("### #1 lead → tests");
    const shared = { ...run, isolation: "shared" as const };
    expect(memberTurn(shared, shared.members[0], { now: at })).toContain(
      "in the project folder /repo",
    );
    const runtime = leadRuntime(shared, { command: "natsu swarm", mcp: false });
    expect(runtime).toContain("nothing to merge");
    expect(runtime).toContain("add, scope,");
    expect(runtime).not.toContain("merge, steer");
    expect(runtime).not.toContain("board.preferences");
    expect(leadRuntime(run, { command: "natsu swarm", mcp: false })).toContain("merge, steer");
    const withPrefs = leadRuntime(
      {
        ...run,
        preferences: {
          kinds: { execute: { harness: "codex", model: "gpt", name: "GPT" } },
        },
      },
      { command: "natsu swarm", mcp: false },
    );
    expect(withPrefs).toContain("board.preferences");
  });

  it("tells the lead and every member where the members' work exists together", () => {
    const run = swarmOf([mate("parser"), mate("review", { files: [], watches: ["parser"] })]);
    const together = "The members' work exists together only in";
    const writer = memberTurn(run, run.members[0], { now: at, checkout: "/wt/parser" });
    expect(writer).toContain(
      "Yours started from the lead's checkout as it was when yours was created",
    );
    expect(writer).toContain(`${together} the lead's checkout, once the lead has merged it.`);
    const reader = memberTurn(run, run.members[1], { now: at });
    expect(reader).toContain(
      "You work in the lead's checkout, which holds only what the lead has merged",
    );
    expect(reader).toContain(together);
    expect(writer).toContain("A post holds 20000 characters");
    const lead = leadRuntime(run, { command: "natsu swarm", mcp: false });
    expect(lead).toContain(`${together} your checkout, once you have merged it`);
    // In one shared folder the work is together all along.
    const shared = { ...run, isolation: "shared" as const };
    expect(memberTurn(shared, shared.members[0], { now: at })).not.toContain(together);
    expect(leadRuntime(shared, { command: "natsu swarm", mcp: false })).not.toContain(together);
  });
});

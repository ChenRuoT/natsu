/**
 * Drives a real Natsu Swarm through the production SwarmEngine, with real CLI
 * members, a scripted lead and a throwaway Git project. Run with:
 *
 *   NATSU_SWARM_LIVE_DIR=E:/natsu-swarm-live npx vitest run -c scripts/swarm-live/vitest.config.ts
 *
 * Codex members run `codex exec`; Claude members run `claude -p`, each
 * resuming its own session between turns.
 */
import { spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { test } from "vitest";
import { SwarmEngine, type SwarmHost } from "../../src/features/swarm/model/engine";
import type { SwarmProposal } from "../../src/features/swarm/model/plan";
import type { SwarmRun, TurnOutcome } from "../../src/features/swarm/model/types";
import { newSession, type Session } from "../../src/features/sessions/model/session";
import { FIXTURE, HIDDEN_CHECKS } from "./fixture";

const ROOT = resolve(process.env.NATSU_SWARM_LIVE_DIR ?? "swarm-live-run");
const CODEX_MODEL = process.env.NATSU_SWARM_CODEX_MODEL ?? "gpt-6.2-sol";
const CLAUDE_MODEL = "claude-haiku-5-5";
const PLAN = process.env.NATSU_SWARM_PLAN ?? "mixed";
/** "shared" runs the fallback for folders that are not Git repositories. */
const ISOLATION = process.env.NATSU_SWARM_ISOLATION === "shared" ? "shared" : "worktree";
const MAX_WAKES = 12;
const slash = (path: string) => path.replace(/\\/g, "/");

function git(cwd: string, args: string[], env: Record<string, string> = {}): string {
  const out = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, ...env } });
  if (out.status !== 0) throw new Error(`git ${args.join(" ")}: ${out.stderr}`);
  return out.stdout;
}
const commit = (cwd: string, message: string) =>
  git(cwd, [
    "-c",
    "user.name=swarm-live",
    "-c",
    "user.email=swarm-live@localhost",
    "commit",
    "-qm",
    message,
    "--allow-empty",
  ]);

/** Everything in a checkout that differs from HEAD, untracked files included. */
function workingPatch(cwd: string, file: string): string {
  const index = join(ROOT, `${file}.index`);
  rmSync(index, { force: true });
  git(cwd, ["read-tree", "HEAD"], { GIT_INDEX_FILE: index });
  git(cwd, ["add", "-A"], { GIT_INDEX_FILE: index });
  const patch = git(cwd, ["diff", "--cached", "--binary", "HEAD"], { GIT_INDEX_FILE: index });
  rmSync(index, { force: true });
  writeFileSync(join(ROOT, file), patch);
  return patch;
}

const logFile = join(ROOT, "events.jsonl");
function log(event: string, data: Record<string, unknown> = {}) {
  appendFileSync(logFile, JSON.stringify({ at: new Date().toISOString(), event, ...data }) + "\n");
  console.log(`[swarm-live] ${event}`, JSON.stringify(data).slice(0, 400));
}

function runCodex(
  cwd: string,
  prompt: string,
  thread: string | undefined,
  scratch: string,
  turn: string,
) {
  return new Promise<{ text: string; thread?: string; error?: string }>((done) => {
    const last = join(ROOT, "turns", `${turn}.last.txt`);
    const args = thread
      ? [
          "exec",
          "resume",
          thread,
          "-m",
          CODEX_MODEL,
          "--skip-git-repo-check",
          "--json",
          "-o",
          last,
          "-c",
          'sandbox_mode="workspace-write"',
          "-c",
          'model_reasoning_effort="medium"',
          "-",
        ]
      : [
          "exec",
          "-m",
          CODEX_MODEL,
          "-s",
          "workspace-write",
          "--skip-git-repo-check",
          "--json",
          "-o",
          last,
          "-C",
          cwd,
          "--add-dir",
          scratch,
          "-c",
          'model_reasoning_effort="medium"',
          "-",
        ];
    const child = spawn("codex", args, {
      cwd,
      env: { ...process.env, TMP: scratch, TEMP: scratch, TMPDIR: scratch },
    });
    let out = "";
    let err = "";
    child.stdout.on("data", (chunk) => (out += chunk));
    child.stderr.on("data", (chunk) => (err += chunk));
    child.stdin.end(prompt);
    const timer = setTimeout(() => child.kill(), 40 * 60 * 1000);
    child.on("close", (code) => {
      clearTimeout(timer);
      writeFileSync(join(ROOT, "turns", `${turn}.events.jsonl`), out);
      const started = /"thread_id":"([^"]+)"/.exec(out)?.[1];
      const text = existsSync(last) ? readFileSync(last, "utf8") : "";
      done(
        code === 0 && text
          ? { text, thread: started ?? thread }
          : { text, thread: started ?? thread, error: `codex exited ${code}: ${err.slice(-1500)}` },
      );
    });
  });
}

/**
 * The Claude CLI authenticates with CLAUDE_CODE_OAUTH_TOKEN from the user's
 * environment. A shell started by an agent session may not carry it, so read
 * it from the user's environment block. It only ever goes into the Claude
 * child's environment: never logged, never written to disk.
 */
let claudeToken: string | undefined;
function claudeEnv(scratch: string): NodeJS.ProcessEnv {
  claudeToken ??=
    process.env.CLAUDE_CODE_OAUTH_TOKEN ||
    (process.platform === "win32"
      ? spawnSync(
          "powershell",
          [
            "-NoProfile",
            "-Command",
            "[Environment]::GetEnvironmentVariable('CLAUDE_CODE_OAUTH_TOKEN','User')",
          ],
          { encoding: "utf8" },
        ).stdout.trim()
      : "") ||
    undefined;
  // Drop the parent agent session's variables so this runs as its own session.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !/^CLAUDE/i.test(key)),
  );
  return {
    ...env,
    ...(claudeToken ? { CLAUDE_CODE_OAUTH_TOKEN: claudeToken } : {}),
    TMP: scratch,
    TEMP: scratch,
    TMPDIR: scratch,
  };
}

function runClaude(
  cwd: string,
  prompt: string,
  session: string,
  resume: boolean,
  scratch: string,
  turn: string,
) {
  return new Promise<{ text: string; error?: string }>((done) => {
    const args = [
      "-p",
      "--model",
      CLAUDE_MODEL,
      "--output-format",
      "json",
      "--permission-mode",
      "acceptEdits",
      "--allowedTools",
      "Bash(node:*)",
      "Bash(git status:*)",
      "Bash(git diff:*)",
      "Bash(ls:*)",
      "--add-dir",
      scratch,
      "--add-dir",
      join(ROOT, "worktrees"),
      ...(resume ? ["--resume", session] : ["--session-id", session]),
    ];
    const child = spawn("claude", args, { cwd, env: claudeEnv(scratch) });
    let out = "";
    let err = "";
    child.stdout.on("data", (chunk) => (out += chunk));
    child.stderr.on("data", (chunk) => (err += chunk));
    child.stdin.end(prompt);
    const timer = setTimeout(() => child.kill(), 40 * 60 * 1000);
    child.on("close", (code) => {
      clearTimeout(timer);
      writeFileSync(join(ROOT, "turns", `${turn}.claude.json`), out);
      try {
        const result = JSON.parse(out) as { result?: string; is_error?: boolean };
        done(
          code === 0 && !result.is_error && result.result
            ? { text: result.result }
            : {
                text: result.result ?? "",
                error: `claude exited ${code}: ${(result.result ?? err).slice(-1500)}`,
              },
        );
      } catch {
        done({ text: "", error: `claude exited ${code}: ${(err || out).slice(-1500)}` });
      }
    });
  });
}

function changedFiles(cwd: string): string[] {
  return git(cwd, ["status", "--porcelain", "-uall"])
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => line.slice(3).trim());
}

function plan(cwd: string): SwarmProposal {
  const codex = { harness: "codex" as const, model: CODEX_MODEL, name: "GPT-6.2 Sol" };
  const claude = { harness: "claude" as const, model: CLAUDE_MODEL, name: "Haiku 5.5" };
  const parser = PLAN === "codex" ? codex : claude;
  return {
    version: 1,
    kind: "swarm",
    leadId: "lead",
    cwd,
    request: "Implement SPEC.md: parseDuration and formatDuration, verified against the spec.",
    author: codex,
    choices: [codex, claude],
    limits: { active: 3, turns: 40 },
    status: "ready",
    title: "Durations",
    summary:
      "Two authors implement the two functions in parallel; a read-only verifier watches both and checks them against SPEC.md.",
    members: [
      {
        name: "parser",
        role: "Implements parseDuration",
        brief:
          "Implement parseDuration in src/duration.js exactly as SPEC.md specifies, every invalid case included, and cover the spec with node:test cases in test/duration.test.js. @formatter implements formatDuration in parallel; the round-trip contract in SPEC.md binds you both. Run `node --test` in your checkout before you reply, and say what passed.",
        harness: parser.harness,
        model: parser.model,
        files: ["src/duration.js", "test/duration.test.js"],
        watches: [],
        wake: true,
      },
      {
        name: "formatter",
        role: "Implements formatDuration",
        brief:
          "Implement formatDuration in src/format.js exactly as SPEC.md specifies and cover it with node:test cases in test/format.test.js. @parser implements parseDuration in parallel; the round-trip contract in SPEC.md binds you both. Run `node --test test/format.test.js` before you reply, and say what passed.",
        harness: "codex",
        model: CODEX_MODEL,
        files: ["src/format.js", "test/format.test.js"],
        watches: [],
        wake: true,
      },
      {
        name: "verifier",
        role: "Checks both functions against SPEC.md",
        brief: `Check parser's and formatter's work against SPEC.md rule by rule: invalid inputs, rounding and the round-trip contract. ${ISOLATION === "shared" ? "Both authors work in the project folder; run the tests there, and write probe scripts only in your scratch directory." : "Each author works in its own checkout, listed under Members; run its tests there, and write probe scripts only in your scratch directory (for round trips, import one author's module by absolute path from the other's checkout)."} Send concrete failing inputs to the author who owns the defect. Tell @lead PASS when both hold, and only then.`,
        harness: "codex",
        model: CODEX_MODEL,
        files: [],
        watches: ["parser", "formatter"],
        wake: false,
      },
    ],
  };
}

test("a real Swarm implements and verifies the durations spec", async () => {
  rmSync(ROOT, { recursive: true, force: true });
  mkdirSync(join(ROOT, "turns"), { recursive: true });
  const repo = join(ROOT, "repo");
  for (const [path, content] of Object.entries(FIXTURE)) {
    mkdirSync(join(repo, path, ".."), { recursive: true });
    writeFileSync(join(repo, path), content);
  }
  if (ISOLATION === "worktree") {
    git(repo, ["init", "-q", "-b", "main"]);
    git(repo, ["add", "-A"]);
    commit(repo, "fixture");
  }

  const saved = new Map<string, SwarmRun>();
  const engine = new SwarmEngine({
    save: async (run) => void saved.set(run.id, structuredClone(run)),
    list: async () => [],
    board: async (_id, text) => {
      const path = join(ROOT, "board.md");
      writeFileSync(path, text);
      return slash(path);
    },
    enable: async () => "natsu",
    disable: async () => {},
    scopes: async (cwd, files) => files.map((file) => slash(file === "." ? cwd : join(cwd, file))),
    resolvePath: async (path) => slash(path),
    isolation: async () => ISOLATION,
  });
  const lead: Session = { ...newSession("codex", slash(repo)), id: "lead", busy: false };
  const sessions: Session[] = [lead];
  const threads = new Map<string, string>();
  const turns = new Map<string, number>();
  let wakes = 0;
  let finished: (() => void) | undefined;
  const done = new Promise<void>((resolveDone) => (finished = resolveDone));
  const call = (action: string, input: Record<string, unknown> = {}) =>
    engine.handle("lead", crypto.randomUUID(), action, input);
  const swarm = () => engine.forLead("lead") ?? engine.run("live")!;
  const named = (id: string) => swarm().members.find((entry) => entry.sessionId === id);

  // The scripted lead: when the verifier passes the work, merge and finish.
  async function leadTurn(body: string) {
    wakes++;
    log("lead.wake", { wakes, body: body.slice(0, 3000) });
    const board = (await call("board", { after: 0 })) as {
      posts: { n: number; from: string; to: string[]; text: string }[];
    };
    // The verifier's verdict is its latest PASS or FAIL to the lead; later
    // posts may just refer back to it. The merge guard decides if it is fresh.
    const verdict = [...board.posts]
      .reverse()
      .find(
        (post) =>
          post.from === "verifier" && post.to.includes("lead") && /\b(PASS|FAIL)\b/.test(post.text),
      );
    if (verdict && /\bPASS\b/.test(verdict.text) && !/\bFAIL\b/.test(verdict.text)) {
      for (const name of ["parser", "formatter"]) {
        try {
          log("lead.merged", { member: name, result: await call("merge", { member: name }) });
        } catch (error) {
          log("lead.merge-refused", { member: name, error: String(error) });
          return;
        }
      }
      log("lead.finished", { result: await call("finish") });
      finished!();
    } else if (wakes >= MAX_WAKES) {
      log("lead.giving-up", {
        wakes,
        members: swarm().members.map((entry) => [entry.name, entry.state, entry.turns]),
      });
      await engine.stop(swarm().id);
      finished!();
    }
  }

  const host: SwarmHost = {
    session: (id) => sessions.find((session) => session.id === id),
    sessions: () => sessions,
    choices: () => [
      { harness: "codex", models: [{ id: CODEX_MODEL, name: "GPT-6.2 Sol" }] },
      { harness: "claude", models: [{ id: CLAUDE_MODEL, name: "Haiku 5.5" }] },
    ],
    async prepare(run, member) {
      if (!sessions.some((session) => session.id === member.sessionId))
        sessions.push({
          ...newSession(member.harness, slash(repo)),
          id: member.sessionId,
          busy: false,
        });
      const scratch = join(ROOT, "scratch", member.name);
      mkdirSync(scratch, { recursive: true });
      if (!member.files.length || run.isolation === "shared")
        return { scratchDir: slash(scratch), workspace: run.workspace };
      if (member.workspace) return { scratchDir: slash(scratch), workspace: member.workspace };
      // Like the app: a new checkout starts from the lead's working state.
      const checkout = join(ROOT, "worktrees", `${member.name}-${member.turns}`);
      git(repo, [
        "worktree",
        "add",
        "-q",
        "-b",
        `natsu/swarm-live-${member.name}-${member.turns}`,
        checkout,
        "HEAD",
      ]);
      const seed = workingPatch(repo, `${member.name}-${member.turns}.seed.patch`);
      if (seed.trim())
        git(checkout, [
          "apply",
          "--whitespace=nowarn",
          join(ROOT, `${member.name}-${member.turns}.seed.patch`),
        ]);
      git(checkout, ["add", "-A"]);
      commit(checkout, "seed");
      return {
        scratchDir: slash(scratch),
        workspace: {
          id: `checkout:${slash(checkout)}`,
          projectCwd: slash(repo),
          checkoutCwd: slash(checkout),
          kind: "worktree",
        },
      };
    },
    async merge(_run, member) {
      const from = member.workspace!.checkoutCwd;
      const file = `${member.name}.merge.patch`;
      if (workingPatch(from, file).trim())
        git(repo, ["apply", "--whitespace=nowarn", join(ROOT, file)]);
      return { files: changedFiles(repo) };
    },
    async changes(_run, member) {
      const checkout = member.workspace!.checkoutCwd;
      return changedFiles(checkout).map((file) => `${checkout}/${file}`);
    },
    async discard(_run, member, onlyIfUnchanged) {
      const checkout = member.workspace!.checkoutCwd;
      if (onlyIfUnchanged && changedFiles(checkout).length) return false;
      git(repo, ["worktree", "remove", "--force", checkout]);
      return true;
    },
    submit(id, text, complete) {
      const session = sessions.find((entry) => entry.id === id)!;
      session.busy = true;
      const finish = (outcome: TurnOutcome) => {
        session.busy = false;
        complete(outcome);
      };
      if (id === "lead") {
        void leadTurn(text)
          .catch((error) => log("lead.error", { error: String(error) }))
          .finally(() => finish({ status: "completed", text: "Lead turn handled." }));
        return;
      }
      const member = named(id)!;
      const turn = `${member.name}-${(turns.get(id) ?? 0) + 1}`;
      turns.set(id, (turns.get(id) ?? 0) + 1);
      const cwd = member.workspace!.checkoutCwd;
      // In a shared folder, members write side by side and Git is absent: the
      // app checks each write as the tool reports it, which this script cannot.
      const shared = swarm().isolation === "shared";
      const before = shared ? [] : changedFiles(cwd);
      writeFileSync(join(ROOT, "turns", `${turn}.prompt.md`), text);
      log("turn.start", { turn, harness: member.harness, cwd });
      void (async () => {
        try {
          let outcome: TurnOutcome;
          if (member.harness === "codex") {
            const result = await runCodex(cwd, text, threads.get(id), member.scratchDir!, turn);
            if (result.thread) threads.set(id, result.thread);
            outcome = result.error
              ? { status: "failed", text: result.text, error: result.error }
              : { status: "completed", text: result.text };
          } else {
            const resume = threads.has(id);
            if (!resume) threads.set(id, crypto.randomUUID());
            const result = await runClaude(
              cwd,
              text,
              threads.get(id)!,
              resume,
              member.scratchDir!,
              turn,
            );
            outcome = result.error
              ? { status: "failed", text: result.text, error: result.error }
              : { status: "completed", text: result.text };
          }
          writeFileSync(join(ROOT, "turns", `${turn}.response.md`), outcome.text);
          // The app checks writes as tools report them; here, after the turn.
          const escaped = (shared ? [] : changedFiles(cwd)).filter(
            (path) =>
              !before.includes(path) &&
              !member.files.some((scope) => path === scope || path.startsWith(scope + "/")),
          );
          if (escaped.length) log("scope.violation", { turn, escaped });
          log("turn.end", {
            turn,
            status: outcome.status,
            error: outcome.error,
            tail: outcome.text.slice(-600),
          });
          finish(outcome);
        } catch (error) {
          finish({ status: "failed", text: "", error: String(error) });
        }
      })();
    },
    stop: async () => {},
    steer: async () => {},
    respondApproval: () => {},
    answerQuestion: () => {},
  };
  engine.bind(host);
  let lastPost = 0;
  engine.subscribe(() => {
    const run = engine.run("live");
    for (const post of run?.posts.slice(lastPost) ?? [])
      log("board.post", {
        n: post.n,
        from: post.from,
        to: post.to,
        quiet: post.quiet,
        text: post.text.slice(0, 1500),
      });
    lastPost = run?.posts.length ?? 0;
    // The engine wakes the lead only when it is idle; a scripted lead
    // returns at once, so re-check after every change.
    engine.sync();
  });

  await engine.start("lead", "live", plan(slash(repo)));
  // A scripted lead that took no action is not woken again once the swarm is
  // quiet and every post is seen; a model lead would have acted. End there.
  const idle = setInterval(() => {
    const run = engine.run("live");
    if (!run || run.status !== "active") return;
    const working =
      run.members.some((entry) => entry.state === "running" || entry.state === "stopping") ||
      lead.busy;
    if (!working && run.leadSeen >= run.posts.length) {
      log("lead.idle", { posts: run.posts.length, turns: run.turns });
      void engine.stop(run.id).finally(() => finished!());
    }
  }, 120_000);
  await done;
  clearInterval(idle);
  const run = engine.run("live")!;
  writeFileSync(join(repo, "hidden-checks.mjs"), HIDDEN_CHECKS);
  const hidden = spawnSync("node", ["hidden-checks.mjs"], { cwd: repo, encoding: "utf8" });
  const tests = spawnSync("node", ["--test"], { cwd: repo, encoding: "utf8" });
  const summary = {
    status: run.status,
    turns: run.turns,
    wakes,
    posts: run.posts.map((post) => ({
      n: post.n,
      from: post.from,
      to: post.to,
      quiet: post.quiet,
      chars: post.text.length,
    })),
    members: run.members.map((entry) => ({
      name: entry.name,
      state: entry.state,
      turns: entry.turns,
      stoppedBy: entry.stoppedBy,
    })),
    nodeTest: { status: tests.status, tail: (tests.stdout + tests.stderr).slice(-1500) },
    hidden: hidden.stdout.trim()
      ? JSON.parse(hidden.stdout.trim().split(/\r?\n/).pop()!)
      : hidden.stderr.slice(-1500),
  };
  writeFileSync(join(ROOT, "summary.json"), JSON.stringify(summary, null, 2));
  log("summary", { ...summary, isolation: run.isolation });
});

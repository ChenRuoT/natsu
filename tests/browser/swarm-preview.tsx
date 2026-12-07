import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import type { SwarmMember, SwarmPost, SwarmRun } from "../../src/features/swarm/model/types";
import { SwarmBoard } from "../../src/features/swarm/ui/SwarmBoard";
import "../../src/styles/index.css";

/**
 * Hand-run preview of the Swarm board in a plain browser (no Tauri):
 * `npm run dev -- --port 1436`, then open /tests/browser/swarm-preview.html.
 * Not part of the Playwright suite.
 */
const now = Date.now();
const min = (n: number) => now - (60 - n) * 60_000;

const member = (name: string, role: string, patch: Partial<SwarmMember> = {}): SwarmMember => ({
  name,
  sessionId: `s-${name}`,
  role,
  harness: "codex",
  model: "codex:test",
  files: [`src/${name}`],
  scopes: [],
  watches: [],
  state: "idle",
  seen: 0,
  turns: 3,
  ...patch,
});

const members: SwarmMember[] = [
  member("parser", "Rewrites the tokenizer", { state: "running" }),
  member("lexer", "Owns the lexer tables"),
  member("tests", "Reviews and adds tests", { files: [], harness: "claude", model: "claude:test", watches: ["parser"] }),
  member("docs", "Keeps the docs in step", { state: "stopped", stoppedBy: "boundary", note: "it wrote README.md, outside its files (src/docs)." }),
  member("bench", "Benchmarks hot paths", { harness: "claude", model: "claude:test" }),
  member("cli", "Wires the CLI flags"),
  member("types", "Tightens the public types"),
  member("old", "Was the first prototype", { state: "retired" }),
];

const text: [string, string[], string][] = [
  ["lead", ["parser", "lexer"], "@parser rewrite the tokenizer in src/parser. @lexer you own the tables in src/lexer."],
  ["lead", ["tests"], "@tests wait until @parser posts, then review it."],
  ["parser", ["lead", "lexer"], "Tokenizer rewritten, 212 → 140 lines. @lexer I need `TOKEN_TABLE` to expose `kind`; @lead nothing else blocks me."],
  ["lexer", ["parser"], "Done: `TOKEN_TABLE` now exports `kind`. See src/lexer/table.ts and @types/node for the typings. @parser go ahead."],
  ["parser", ["tests"], "@tests ready for review. All 48 existing cases pass.\n" + "Notes line.\n".repeat(12)],
  ["user", ["lead"], "Also keep the public API stable please."],
  ["lead", ["parser", "bench"], "@parser keep the API stable. @bench measure before/after on the 2 MB fixture."],
  ["bench", ["lead", "parser"], "Before 41 ms, after 27 ms. @parser the regression is gone; @lead safe to merge from my side."],
  ["tests", ["parser", "lead"], "Found 2 failing edge cases: unterminated strings and CRLF. @parser please fix; @lead FYI."],
  ["parser", ["tests"], "Fixed both. @tests re-run please."],
  ["tests", ["lead"], "All green. @lead nothing left on my side."],
  ["lead", ["cli", "docs"], "@cli add --strict. @docs describe it once @cli lands."],
  ["cli", ["lead", "docs"], "--strict added. @docs it is `natsu parse --strict`, @lead done."],
];

const posts: SwarmPost[] = text.map(([from, to, body], index) => ({
  n: index + 1,
  from,
  to,
  text: body,
  at: min(index * 4),
  ...(index === 1 ? { quiet: true } : {}),
}));

const initial: SwarmRun = {
  version: 1,
  id: "run",
  leadId: "lead",
  title: "Parser rewrite",
  goal: "Rewrite the parser",
  workspace: { id: "demo", projectCwd: "/demo", checkoutCwd: "/demo", kind: "main" },
  status: "active",
  limits: { active: 3, turns: 40 },
  choices: [],
  members,
  posts,
  turns: 17,
  leadSeen: posts.length,
  announced: [],
  startedAt: now - 60 * 60_000,
  cli: "natsu",
  epoch: "e",
  requests: {},
};

const replies: [string, string[], string][] = [
  ["types", ["lead", "cli"], "Public types tightened. @cli your flag type is now `StrictMode`; @lead done."],
  ["parser", ["lead"], "Merged cleanly on my side. @lead go ahead, @docs can start."],
  ["docs", ["cli"], "@cli which flag spelling should I document?"],
];

function Preview() {
  const [run, setRun] = useState(initial);
  const [light, setLight] = useState(false);
  const [width, setWidth] = useState<number | "full">(760);
  const [next, setNext] = useState(0);
  useEffect(() => {
    document.documentElement.classList.toggle("theme-light", light);
  }, [light]);
  const add = (from: string, to: string[], body: string) =>
    setRun((current) => ({
      ...current,
      turns: current.turns + (from === "user" ? 0 : 1),
      posts: [...current.posts, { n: current.posts.length + 1, from, to, text: body, at: Date.now() }],
    }));
  const button = "rounded-md border border-content/15 px-2 py-1 text-[12px] hover:bg-content/8";
  return (
    <div className="space-y-3 p-4 text-content">
      <div className="flex flex-wrap items-center gap-2">
        <button className={button} onClick={() => setLight(!light)}>
          Theme: {light ? "light" : "dark"}
        </button>
        {([390, 560, 760, "full"] as const).map((w) => (
          <button key={w} className={`${button} ${width === w ? "bg-content/10" : ""}`} onClick={() => setWidth(w)}>
            {w === "full" ? "Full" : `${w}px`}
          </button>
        ))}
        <button
          className={button}
          onClick={() => {
            const [from, to, body] = replies[next % replies.length];
            add(from, to, body);
            setNext(next + 1);
          }}
        >
          Simulate a member reply
        </button>
      </div>
      <div
        data-board
        className="overflow-hidden rounded-xl border border-content/10"
        style={{ width: width === "full" ? "100%" : width, maxWidth: "100%" }}
      >
        <SwarmBoard
          run={run}
          post={async (to, body) => add("user", to, body)}
          act={async (action, input) => {
            if (action !== "retire") throw new Error(`${action} is not part of this preview`);
            setRun((current) => ({
              ...current,
              members: current.members.map((entry) => (entry.name === input.member ? { ...entry, state: "retired" } : entry)),
            }));
          }}
          extend={async (turns) => setRun((current) => ({ ...current, limits: { ...current.limits, turns: current.limits.turns + turns } }))}
        />
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Preview />);

import { useState } from "react";
import { createRoot } from "react-dom/client";
import type { Block } from "../../src/features/sessions/model/session";
import { setLocale } from "../../src/shared/i18n/i18n";
import { swarm } from "../../src/features/swarm/model/engine";
import type { SwarmProposal } from "../../src/features/swarm/model/plan";
import { setSwarmModelPreference } from "../../src/features/swarm/model/preferences";
import type { SwarmMember, SwarmRun } from "../../src/features/swarm/model/types";
import { SwarmActions } from "../../src/features/swarm/ui/SwarmActions";
import { SwarmBoard } from "../../src/features/swarm/ui/SwarmBoard";
import { SwarmCard } from "../../src/features/swarm/ui/SwarmCard";
import "../../src/styles/index.css";

const params = new URLSearchParams(window.location.search);
if (params.get("lang") === "zh-CN") {
  setLocale("zh-CN");
} else {
  setLocale("en");
}

// The card restores saved swarms through Tauri; there is none in a browser.
swarm.hydrate = async () => {};

const member = (name: string, patch: Partial<SwarmMember> = {}): SwarmMember => ({
  name,
  sessionId: `s-${name}`,
  role: `Owns the ${name} work`,
  harness: "codex",
  model: "codex:test",
  files: [`src/${name}`],
  scopes: [],
  watches: [],
  state: "idle",
  seen: 0,
  turns: 1,
  ...patch,
});

const started = Date.now() - 18 * 60_000;
const initial: SwarmRun = {
  version: 1,
  id: "run",
  leadId: "lead",
  title: "Typed API",
  goal: "Type the API end to end",
  workspace: { id: "demo", projectCwd: "/demo", checkoutCwd: "/demo", kind: "main" },
  status: "active",
  limits: { active: 2, turns: 12 },
  choices: [],
  members: [
    member("api", { state: "running", workspace: { id: "wt", projectCwd: "/demo", checkoutCwd: "/demo-worktrees/api", kind: "worktree" } }),
    member("tests", { files: [], harness: "claude", model: "claude:test", watches: ["api"] }),
    member("docs", { state: "stopped", stoppedBy: "boundary", note: "it wrote README.md, outside its files (src/docs)." }),
  ],
  posts: [
    { n: 1, from: "lead", to: ["api"], text: "Type every handler in src/api.", at: started },
    { n: 2, from: "api", to: ["lead", "tests"], text: `Handlers typed. @tests please review the error types, @lead FYI.\n${"Detail line.\n".repeat(14)}`, at: started + 60_000 },
    { n: 3, from: "tests", to: ["api"], text: "Reviewed. @api two handlers still return any; @types/node and `@lead` are untouched, @nobody is not a member.", at: started + 120_000 },
    { n: 4, from: "lead", to: ["api"], text: "@api remove the last any returns; @docs waits for that.", at: started + 180_000 },
  ],
  turns: 11,
  leadSeen: 4,
  announced: [],
  startedAt: started,
  cli: "natsu",
  epoch: "e",
  requests: {},
};

const proposal: SwarmProposal = {
  version: 1,
  kind: "swarm",
  leadId: "lead",
  cwd: "/demo",
  request: "Type the API",
  author: { harness: "codex", model: "codex:test", name: "Codex test" },
  choices: [
    { harness: "codex", model: "codex:test", name: "Codex test" },
    { harness: "claude", model: "claude:test", name: "Claude test" },
  ],
  limits: { active: 3, turns: 40 },
  status: "ready",
  title: "Typed API",
  summary: "api types the handlers; tests reviews what api posts.",
  members: [
    { name: "api", role: "Types the handlers", brief: "Type every handler in src/api.", harness: "codex", model: "codex:test", files: ["src/api"], watches: [], wake: true },
    { name: "tests", role: "Reviews api", brief: "Review what api posts.", harness: "claude", model: "claude:test", files: [], watches: ["api"], wake: false },
  ],
};

function Fixture() {
  const [run, setRun] = useState(initial);
  const [plan, setPlan] = useState(proposal);
  const [openedPrefs, setOpenedPrefs] = useState(0);
  const block: Block = { id: "plan", role: "plan", text: "", swarm: plan };
  const mixedPrefProposal: SwarmProposal = {
    ...proposal,
    preferences: {
      kinds: {
        decide: { harness: "claude", model: "claude:test", name: "Claude test" },
        investigate: { harness: "codex", model: "codex:test", name: "Codex test" },
      },
      specialties: {
        frontend: { harness: "claude", model: "claude:test", name: "Claude test" },
        backend: { harness: "codex", model: "codex:test", name: "Codex test" },
      },
      unavailable: {
        execute: { harness: "cursor", model: "cursor:legacy" },
      },
    },
  };
  const unavailableOnlyProposal: SwarmProposal = {
    ...proposal,
    preferences: {
      kinds: {},
      unavailable: {
        execute: { harness: "cursor", model: "cursor:legacy" },
      },
    },
  };
  return (
    <div className="mx-auto max-w-3xl space-y-3 p-3 text-content">
      <div className="overflow-hidden rounded-xl border border-content/10" data-board>
        <SwarmBoard
          run={run}
          post={async (to, text) =>
            setRun((current) => ({
              ...current,
              posts: [...current.posts, { n: current.posts.length + 1, from: "user", to, text, at: Date.now() }],
            }))
          }
          act={async (action, input) => {
            if (action !== "retire") throw new Error(`${action} is not part of this fixture`);
            setRun((current) => ({
              ...current,
              members: current.members.map((entry) =>
                entry.name === input.member ? { ...entry, state: "retired" } : entry,
              ),
            }));
          }}
          extend={async (turns) =>
            setRun((current) => ({ ...current, limits: { ...current.limits, turns: current.limits.turns + turns } }))
          }
        />
      </div>
      <SwarmActions.Provider
        value={{
          update: (_lead, _block, next) => setPlan(next),
          confirm: async () => {},
          retry: () => {},
          openPreferences: () => setOpenedPrefs((count) => count + 1),
        }}
      >
        <SwarmCard block={block} />
        <div data-pref-card>
          <SwarmCard
            block={{
              id: "pref-mixed",
              role: "plan",
              text: "",
              swarm: mixedPrefProposal,
            }}
          />
        </div>
        <div data-unavailable-card>
          <SwarmCard
            block={{
              id: "pref-unavailable",
              role: "plan",
              text: "",
              swarm: unavailableOnlyProposal,
            }}
          />
        </div>
        <div data-auto-card>
          <SwarmCard
            block={{
              id: "auto",
              role: "plan",
              text: "",
              swarm: { ...proposal, status: "approved", autoStarted: "full-access" },
            }}
          />
        </div>
      </SwarmActions.Provider>
      <button
        type="button"
        data-mutate-global-prefs
        onClick={() =>
          setSwarmModelPreference("decide", {
            harness: "codex",
            model: "codex:test",
          })
        }
      >
        Mutate global prefs
      </button>
      <output data-opened-prefs>{openedPrefs}</output>
      <output data-plan>
        {plan.limits.active} at once · {plan.limits.turns} turns · {plan.members[1].brief}
      </output>
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<Fixture />);

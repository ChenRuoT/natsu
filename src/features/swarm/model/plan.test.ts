import { describe, expect, it } from "vitest";
import {
  completeSwarmProposal,
  DEFAULT_LIMITS,
  restoreSwarmProposal,
  startsWithoutConfirmation,
  swarmPlanningPrompt,
  swarmRepairPrompt,
  validateLimits,
  validateSwarmMembers,
  type SwarmProposal,
} from "./plan";

const choices = [
  { harness: "codex" as const, model: "gpt", name: "GPT" },
  { harness: "claude" as const, model: "haiku", name: "Haiku" },
];

const draft: SwarmProposal = {
  version: 1,
  kind: "swarm",
  leadId: "lead",
  cwd: "/repo",
  request: "Rewrite the parser",
  author: choices[0],
  choices,
  limits: DEFAULT_LIMITS,
  status: "planning",
  title: "",
  summary: "",
  members: [],
};

const member = (patch: Record<string, unknown> = {}) => ({
  name: "parser",
  role: "Owns the parser",
  brief: "Rewrite src/parse.ts",
  harness: "codex",
  model: "gpt",
  files: ["src/parse.ts"],
  ...patch,
});

describe("Swarm plan", () => {
  it("validates the limits the user picks", () => {
    expect(validateLimits({ active: 2, turns: 80 })).toEqual({ active: 2, turns: 80 });
    expect(() => validateLimits({ active: 5, turns: 40 })).toThrow(/1 to 4/);
    expect(() => validateLimits({ active: 2, turns: 2 })).toThrow(/budget/);
  });

  it("gives each file one owner and lets members watch only each other", () => {
    expect(() =>
      validateSwarmMembers([member(), member({ name: "tests", files: ["src"] })], choices, "/repo"),
    ).toThrow(/both write/);
    expect(() => validateSwarmMembers([member({ watches: ["ghost"] })], choices, "/repo")).toThrow(
      /not another member/,
    );
    expect(() => validateSwarmMembers([member({ name: "lead" })], choices)).toThrow(/handle/);
    expect(() => validateSwarmMembers([member({ model: "missing" })], choices)).toThrow(/catalog/);
    expect(() => validateSwarmMembers([member({ wake: false })], choices)).toThrow(/start at once/);
  });

  it("fills defaults: read-only members, inferred harness, watchers wait", () => {
    const [parser, review] = validateSwarmMembers(
      [
        member({ harness: undefined }),
        member({
          name: "review",
          harness: "claude",
          model: "haiku",
          files: [],
          watches: ["parser"],
        }),
      ],
      choices,
      "/repo",
    );
    expect(parser).toMatchObject({ harness: "codex", wake: true, watches: [] });
    expect(review).toMatchObject({ files: [], wake: false, watches: ["parser"] });
  });

  it("describes the runtime in the planning prompt instead of prescribing a workflow", () => {
    const prompt = swarmPlanningPrompt("Rewrite the parser", draft);
    expect(prompt).toContain("final reply each turn is its post");
    expect(prompt).toContain("at most 3 members run at once");
    expect(prompt).toContain("<user_request>\nRewrite the parser\n</user_request>");
    expect(prompt).toContain("its own checkout of");
    const shared = swarmPlanningPrompt("Rewrite the parser", { ...draft, isolation: "shared" });
    expect(shared).toContain("not a Git repository with a commit");
    expect(shared).not.toContain("merge members' checkouts");
  });

  it("completes a tagged response and keeps an invalid one for repair", () => {
    const ready = completeSwarmProposal(
      draft,
      `Plan:\n<natsu_proposal>${JSON.stringify({ title: "Parser", summary: "One member", members: [member()] })}</natsu_proposal>`,
    );
    expect(ready).toMatchObject({ status: "ready", title: "Parser", error: undefined });
    expect(ready.members[0].name).toBe("parser");
    const invalid = completeSwarmProposal(draft, "no json here");
    expect(invalid.status).toBe("invalid");
    expect(invalid.response).toBe("no json here");
    expect(completeSwarmProposal(draft, "", "Provider failed").error).toBe("Provider failed");
  });

  it("never restores a half-made card as runnable", () => {
    expect(restoreSwarmProposal({ ...draft, status: "planning" }).status).toBe("invalid");
    expect(restoreSwarmProposal({ ...draft, status: "starting" }).status).toBe("ready");
  });

  it("starts without the card only where the lead's mode already acts without asking", () => {
    for (const isolation of ["worktree", "shared", undefined] as const) {
      expect(startsWithoutConfirmation("full-access", isolation)).toBe(true);
      expect(startsWithoutConfirmation("supervised", isolation)).toBe(false);
      expect(startsWithoutConfirmation("auto-accept-edits", isolation)).toBe(false);
      expect(startsWithoutConfirmation(undefined, isolation)).toBe(false);
    }
    expect(startsWithoutConfirmation("auto", "worktree")).toBe(true);
    expect(startsWithoutConfirmation("auto", undefined)).toBe(true);
    // In a shared folder writes land unreviewed; Auto still asks.
    expect(startsWithoutConfirmation("auto", "shared")).toBe(false);
  });

  it("leaves the planning prompt byte-for-byte unchanged without available preferences", () => {
    const baseline = swarmPlanningPrompt("Rewrite the parser", draft);
    const unavailableOnly = swarmPlanningPrompt("Rewrite the parser", {
      ...draft,
      preferences: {
        kinds: {},
        unavailable: { decide: { harness: "claude", model: "missing" } },
      },
    });
    expect(unavailableOnly).toBe(baseline);
    expect(baseline).not.toContain("<user_model_preferences>");
    expect(baseline).not.toContain('"modelSettings"');
  });

  it("injects available role preferences as non-binding guidance and reuses them on repair", () => {
    const withPrefs: SwarmProposal = {
      ...draft,
      preferences: {
        kinds: {
          decide: {
            harness: "codex",
            model: "gpt",
            name: "GPT",
            modelSettings: { reasoning: "high" },
          },
          investigate: {
            harness: "claude",
            model: "haiku",
            name: "Haiku",
          },
        },
        unavailable: {
          execute: { harness: "cursor", model: "cursor:gone" },
        },
      },
    };
    const prompt = swarmPlanningPrompt("Rewrite the parser", withPrefs);
    expect(prompt).toContain("<user_model_preferences>");
    expect(prompt).toContain("preferences, not rules");
    expect(prompt).toContain(
      '- decision (planning, design, review, judging results): {"harness":"codex","model":"gpt","modelSettings":{"reasoning":"high"}}',
    );
    expect(prompt).toContain(
      '- investigation (read-only research: reading code, docs and logs): {"harness":"claude","model":"haiku"}',
    );
    expect(prompt).not.toContain("cursor:gone");
    expect(prompt).toContain('"modelSettings" is optional');
    expect(prompt.indexOf("<available_models>")).toBeLessThan(
      prompt.indexOf("<user_model_preferences>"),
    );
    expect(prompt.indexOf("<user_model_preferences>")).toBeLessThan(
      prompt.indexOf("<user_request>"),
    );

    const repair = swarmRepairPrompt({
      ...withPrefs,
      status: "invalid",
      error: "Invalid JSON",
      response: "oops",
    });
    expect(repair).toContain("<user_model_preferences>");
    expect(repair).toContain('"reasoning":"high"');
  });

  it("omits modelSettings schema hint when preferences have no modelSettings", () => {
    const prompt = swarmPlanningPrompt("Rewrite the parser", {
      ...draft,
      preferences: {
        kinds: {
          execute: { harness: "codex", model: "gpt", name: "GPT" },
        },
      },
    });
    expect(prompt).toContain("<user_model_preferences>");
    expect(prompt).not.toContain('"modelSettings"');
  });

  it("injects specialty overrides with precedence guidance over execution", () => {
    const prompt = swarmPlanningPrompt("Build dashboard and docs", {
      ...draft,
      preferences: {
        kinds: {
          execute: { harness: "codex", model: "gpt", name: "GPT" },
        },
        specialties: {
          frontend: {
            harness: "claude",
            model: "haiku",
            name: "Haiku",
            modelSettings: { effort: "high" },
          },
          backend: { harness: "codex", model: "gpt", name: "GPT" },
        },
      },
    });
    expect(prompt).toContain(
      "By specialty (takes precedence over execution when a member's work matches):",
    );
    expect(prompt).toContain(
      '- frontend coding (UI, components, styling, client interactions): {"harness":"claude","model":"haiku","modelSettings":{"effort":"high"}}',
    );
    expect(prompt).toContain(
      '- backend coding (business logic, APIs, data, systems code): {"harness":"codex","model":"gpt"}',
    );
    expect(prompt).toContain('"modelSettings" is optional');
  });
});

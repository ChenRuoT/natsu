// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  resetHarnessModelOverlays,
  setHarnessModels,
} from "../../sessions/model/models";
import {
  loadSwarmModelPreferences,
  parseSwarmModelPreferences,
  resetSwarmModelPreferencesCache,
  resolveSwarmModelPreference,
  resolveSwarmPreferences,
  saveSwarmModelPreferences,
  setSwarmModelPreference,
  setSwarmSpecialtyPreference,
  subscribeSwarmModelPreferences,
  SWARM_MODEL_PREFERENCES_KEY,
} from "./preferences";

const choices = [
  { harness: "codex" as const, model: "codex:gpt", name: "GPT" },
  { harness: "claude" as const, model: "claude:opus", name: "Opus" },
  { harness: "antigravity" as const, model: "shared:model", name: "Shared AGY" },
];

beforeEach(() => {
  localStorage.clear();
  resetSwarmModelPreferencesCache();
  resetHarnessModelOverlays();
});

afterEach(() => {
  localStorage.clear();
  resetSwarmModelPreferencesCache();
  resetHarnessModelOverlays();
});

describe("Swarm model preferences", () => {
  it("parses leniently, dropping bad entries without losing valid ones", () => {
    expect(parseSwarmModelPreferences(null)).toEqual({ version: 1, kinds: {} });
    expect(parseSwarmModelPreferences({ version: 2, kinds: {} })).toEqual({
      version: 1,
      kinds: {},
    });
    expect(
      parseSwarmModelPreferences({
        version: 1,
        kinds: {
          decide: {
            harness: "claude",
            model: "claude:opus",
            modelSettings: { reasoning: "high" },
          },
          investigate: {
            harness: "unknown-harness",
            model: "x",
          },
          execute: {
            harness: "codex",
            model: "codex:gpt",
            modelSettings: { bad: 123 },
          },
          extra: {
            harness: "codex",
            model: "codex:gpt",
          },
        },
      }),
    ).toEqual({
      version: 1,
      kinds: {
        decide: {
          harness: "claude",
          model: "claude:opus",
          modelSettings: { reasoning: "high" },
        },
        execute: {
          harness: "codex",
          model: "codex:gpt",
        },
      },
    });
  });

  it("handles corrupt JSON, returns stable snapshots, and clears storage when empty", () => {
    localStorage.setItem(SWARM_MODEL_PREFERENCES_KEY, "{not-json");
    resetSwarmModelPreferencesCache();
    expect(loadSwarmModelPreferences()).toEqual({ version: 1, kinds: {} });

    const listener = vi.fn();
    const unsub = subscribeSwarmModelPreferences(listener);
    setSwarmModelPreference("decide", {
      harness: "claude",
      model: "claude:opus",
    });
    expect(listener).toHaveBeenCalledTimes(1);
    const first = loadSwarmModelPreferences();
    const second = loadSwarmModelPreferences();
    expect(first).toBe(second);
    expect(first.kinds.decide).toEqual({
      harness: "claude",
      model: "claude:opus",
    });

    setSwarmModelPreference("decide", null);
    expect(localStorage.getItem(SWARM_MODEL_PREFERENCES_KEY)).toBeNull();
    expect(loadSwarmModelPreferences()).toEqual({ version: 1, kinds: {} });
    expect(listener).toHaveBeenCalledTimes(2);
    unsub();
  });

  it("resolves all four states and matches strictly by harness + model", () => {
    expect(resolveSwarmModelPreference(undefined, choices, false)).toEqual({
      status: "unset",
    });

    // Same model ID under a different harness must NOT match antigravity/shared:model.
    const wrongHarness = { harness: "claude" as const, model: "shared:model" };
    expect(resolveSwarmModelPreference(wrongHarness, choices, true)).toEqual({
      status: "checking",
      pref: wrongHarness,
    });
    expect(resolveSwarmModelPreference(wrongHarness, choices, false)).toEqual({
      status: "unavailable",
      pref: wrongHarness,
    });

    const exact = {
      harness: "antigravity" as const,
      model: "shared:model",
      modelSettings: { effort: "high" },
    };
    expect(resolveSwarmModelPreference(exact, choices, false)).toEqual({
      status: "available",
      choice: choices[2],
      modelSettings: { effort: "high" },
    });
  });

  it("normalizes saved modelSettings against catalog definitions and supports per-kind effort on one model", () => {
    setHarnessModels("codex", [
      {
        id: "codex:gpt",
        harness: "codex",
        name: "GPT",
        settings: [
          {
            id: "reasoning",
            kind: "select",
            label: "Reasoning",
            value: "medium",
            options: [
              { value: "low", label: "Low" },
              { value: "medium", label: "Medium" },
              { value: "high", label: "High" },
            ],
          },
        ],
      },
    ]);

    saveSwarmModelPreferences({
      version: 1,
      kinds: {
        decide: {
          harness: "codex",
          model: "codex:gpt",
          modelSettings: { reasoning: "high" },
        },
        execute: {
          harness: "codex",
          model: "codex:gpt",
          modelSettings: { reasoning: "invalid-value" },
        },
      },
    });

    const snapshot = resolveSwarmPreferences(loadSwarmModelPreferences(), [
      choices[0],
    ]);
    expect(snapshot).toEqual({
      kinds: {
        decide: {
          harness: "codex",
          model: "codex:gpt",
          name: "GPT",
          modelSettings: { reasoning: "high" },
        },
        execute: {
          harness: "codex",
          model: "codex:gpt",
          name: "GPT",
          modelSettings: { reasoning: "medium" },
        },
      },
    });
  });

  it("builds snapshots for empty, mixed, and unavailable-only preferences", () => {
    expect(
      resolveSwarmPreferences({ version: 1, kinds: {} }, choices),
    ).toBeUndefined();

    expect(
      resolveSwarmPreferences(
        {
          version: 1,
          kinds: {
            decide: { harness: "claude", model: "claude:opus" },
            execute: { harness: "cursor", model: "cursor:missing" },
          },
        },
        choices,
      ),
    ).toEqual({
      kinds: {
        decide: { harness: "claude", model: "claude:opus", name: "Opus" },
      },
      unavailable: {
        execute: { harness: "cursor", model: "cursor:missing" },
      },
    });

    expect(
      resolveSwarmPreferences(
        {
          version: 1,
          kinds: {
            investigate: { harness: "cursor", model: "cursor:missing" },
          },
        },
        choices,
      ),
    ).toEqual({
      kinds: {},
      unavailable: {
        investigate: { harness: "cursor", model: "cursor:missing" },
      },
    });
  });

  it("persists, resolves, and clears specialty overrides alongside roles", () => {
    setSwarmSpecialtyPreference("frontend", {
      harness: "claude",
      model: "claude:opus",
      modelSettings: { effort: "high" },
    });
    setSwarmSpecialtyPreference("backend", {
      harness: "codex",
      model: "codex:gpt",
    });
    setSwarmSpecialtyPreference("text", {
      harness: "cursor",
      model: "cursor:missing",
    });

    const snapshot = resolveSwarmPreferences(loadSwarmModelPreferences(), choices);
    expect(snapshot).toEqual({
      kinds: {},
      specialties: {
        frontend: {
          harness: "claude",
          model: "claude:opus",
          name: "Opus",
          modelSettings: { effort: "high" },
        },
        backend: {
          harness: "codex",
          model: "codex:gpt",
          name: "GPT",
        },
      },
      unavailable: {
        text: { harness: "cursor", model: "cursor:missing" },
      },
    });

    setSwarmSpecialtyPreference("frontend", null);
    setSwarmSpecialtyPreference("backend", null);
    setSwarmSpecialtyPreference("text", null);
    expect(localStorage.getItem(SWARM_MODEL_PREFERENCES_KEY)).toBeNull();
  });
});

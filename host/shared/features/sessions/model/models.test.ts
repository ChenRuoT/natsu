import { describe, expect, it } from "vitest";
import { newSession } from "../../../testSession";
import {
  MODELS,
  nativeModelId,
  resolveModel,
  setHarnessModels,
  type AgentModel,
} from "./models";

describe("live catalog overlays", () => {
  it("keeps Opus 5.5 when the live catalog drops it", () => {
    // The CLI no longer advertises claude-opus-5-5, so every lookup for the
    // saved id misses. `opus-5-5` prefix-matches both `opus` and `opus-5`;
    // it must not settle for the alias, which silently ran Opus 5.
    setHarnessModels("claude", [
      {
        id: "claude:opus",
        harness: "claude" as const,
        name: "Opus",
        nativeId: "opus",
      },
      {
        id: "claude:opus-5",
        harness: "claude" as const,
        name: "Opus 5",
        nativeId: "claude-opus-5",
      },
      {
        id: "claude:sonnet",
        harness: "claude" as const,
        name: "Sonnet",
        nativeId: "sonnet",
      },
    ]);

    expect(resolveModel("claude", "claude:opus-5-5").id).toBe(
      "claude:opus-5-5",
    );
    expect(nativeModelId("claude:opus-5-5")).toBe("claude-opus-5-5");
  });

  it("gives a saved version the settings of the alias that launches it", () => {
    // Claude lists Opus 5.5 only as the `opus` alias. The saved concrete id
    // must keep its effort and fast options in the picker.
    const effort = {
      id: "effort",
      label: "Reasoning",
      kind: "select" as const,
      value: "high",
      options: [{ value: "high", label: "High" }],
    };
    setHarnessModels("claude", [
      {
        id: "claude:opus",
        harness: "claude" as const,
        name: "Opus 5.5",
        nativeId: "opus",
        aliasTarget: "claude-opus-5-5",
        settings: [effort],
      },
    ]);

    const saved = resolveModel("claude", "claude:opus-5-5");
    expect(saved.id).toBe("claude:opus-5-5");
    expect(saved.settings).toEqual([effort]);
    expect(resolveModel("claude", "claude:opus-5").settings).toBeUndefined();
  });

  it("prefers the bundled versioned model over a singleton fuzzy match", () => {
    // Live catalog has only Opus 5, so `opus-5-5` prefix-matches that one
    // row. Returning it would give ModelSettings the wrong AgentModel for a
    // session saved on 5.5.
    setHarnessModels("claude", [
      {
        id: "claude:opus-5",
        harness: "claude" as const,
        name: "Opus 5",
        nativeId: "claude-opus-5",
      },
    ]);
    expect(resolveModel("claude", "claude:opus-5-5").id).toBe(
      "claude:opus-5-5",
    );
  });

  it("keeps a saved Claude version missing from both catalogs", () => {
    setHarnessModels("claude", [
      {
        id: "claude:sonnet",
        harness: "claude",
        name: "Sonnet",
        nativeId: "sonnet",
      },
      {
        id: "claude:opus-5",
        harness: "claude",
        name: "Opus 5",
        nativeId: "claude-opus-5",
      },
    ]);

    const model = resolveModel("claude", "claude:opus-5-6");
    expect(model).toMatchObject({
      id: "claude:opus-5-6",
      harness: "claude",
      nativeId: "claude-opus-5-6",
    });
    expect(newSession("claude", "/repo", "claude:opus-5-6").model).toBe(
      "claude:opus-5-6",
    );
    expect(nativeModelId(model)).toBe("claude-opus-5-6");

    const dotted = resolveModel("claude", "claude:opus-4.8");
    expect(dotted).toMatchObject({
      id: "claude:opus-4.8",
      nativeId: "claude-opus-4-8",
    });
    expect(nativeModelId("claude:opus-4.8")).toBe("claude-opus-4-8");
  });

  it("prefixes a short live-catalog native id before launching", () => {
    setHarnessModels("claude", [
      {
        id: "claude:opus-5-5",
        harness: "claude" as const,
        name: "Opus 5.5",
        nativeId: "opus-5-5",
      },
    ]);
    expect(nativeModelId("claude:opus-5-5")).toBe("claude-opus-5-5");
    expect(
      nativeModelId({
        id: "claude:opus-5-5",
        harness: "claude",
        name: "Opus 5.5",
        nativeId: "opus-5-5",
      }),
    ).toBe("claude-opus-5-5");
  });

  it("rebuilds a Claude native id for a key no list knows", () => {
    expect(nativeModelId("claude:opus-4-8")).toBe("claude-opus-4-8");
    expect(nativeModelId("claude:opus-4-7")).toBe("claude-opus-4-7");
    expect(nativeModelId("claude:haiku-4-5")).toBe("claude-haiku-4-5");
    expect(nativeModelId("claude:opus-6")).toBe("claude-opus-6");
  });

  it("leaves a bare Claude alias and other providers alone", () => {
    expect(nativeModelId("claude:opus")).toBe("opus");
    expect(nativeModelId("claude:sonnet")).toBe("sonnet");
    expect(nativeModelId("codex:gpt-5.6-unreleased")).toBe(
      "gpt-5.6-unreleased",
    );
  });

  it("keeps a lone fuzzy match for a versioned id", () => {
    setHarnessModels("claude", [
      {
        id: "claude:opus-4-6",
        harness: "claude" as const,
        name: "Opus 4.6",
        nativeId: "claude-opus-4-6",
      },
    ]);
    expect(resolveModel("claude", "claude-opus-4-6").nativeId).toBe(
      "claude-opus-4-6",
    );
  });

  it("keeps a saved alias when live discovery lists only versions", () => {
    setHarnessModels("claude", [
      {
        id: "claude:opus-5-20260101",
        harness: "claude" as const,
        name: "Opus 5",
        nativeId: "claude-opus-5-20260101",
      },
      {
        id: "claude:opus-5-5",
        harness: "claude" as const,
        name: "Opus 5.5",
        nativeId: "claude-opus-5-5",
      },
    ]);
    const alias = resolveModel("claude", "claude:opus");
    expect(alias.id).toBe("claude:opus");
    expect(nativeModelId(alias)).toBe("opus");
  });
});

/**
 * A bundled entry may omit `nativeId`, which means "the key minus the harness
 * prefix is the native id" (`opencode:glm-5` → `glm-5`). An explicit `""` means
 * "omit --model and let the CLI choose", which is a real value.
 */
function expectedNative(id: string, nativeId?: string): string {
  if (nativeId !== undefined) return nativeId;
  const colon = id.indexOf(":");
  return colon >= 0 ? id.slice(colon + 1) : id;
}

function bundledByHarness(): Map<string, AgentModel[]> {
  const grouped = new Map<string, AgentModel[]>();
  for (const model of MODELS) {
    const list = grouped.get(model.harness) ?? [];
    list.push(model);
    grouped.set(model.harness, list);
  }
  return grouped;
}

describe("every bundled model resolves to its own native id", () => {
  it("with no live catalog (first turn after launch)", () => {
    const wrong: string[] = [];
    for (const [harness, models] of bundledByHarness()) {
      for (const model of models) {
        const got = nativeModelId(model.id);
        const want = expectedNative(model.id, model.nativeId);
        if (got !== want) {
          wrong.push(`${harness}  ${model.id}  want ${want}  got ${got}`);
        }
      }
    }
    expect(wrong).toEqual([]);
  });
});

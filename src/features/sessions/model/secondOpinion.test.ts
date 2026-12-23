import { describe, expect, it } from "vitest";
import type { Block, HarnessId } from "./session";
import {
  buildSecondOpinionCard,
  buildSecondOpinionPrompt,
  buildTurnHarnessMap,
  harnessForTurn,
  secondOpinionTargets,
  turnEditedFiles,
  turnReport,
  turnUserRequest,
} from "./secondOpinion";

function user(id: string, text: string): Block {
  return { id, role: "user", text };
}

function assistant(id: string, text: string): Block {
  return { id, role: "assistant", text };
}

function edit(id: string, path: string): Block {
  return {
    id,
    role: "tool",
    text: `Edited ${path}`,
    tool: {
      kind: "edit",
      title: `Edited ${path}`,
      status: "completed",
      preview: { kind: "write", path, fileName: path.split("/").pop() },
    },
  };
}

describe("harnessForTurn", () => {
  it("prefers provider provenance recorded on the turn", () => {
    const turn: Block[] = [
      {
        ...user("u", "go"),
        turnModel: {
          harness: "claude",
          id: "claude:opus-5",
          name: "Claude Opus 5",
        },
      },
      assistant("a", "done"),
    ];
    expect(harnessForTurn(turn, turn, "codex")).toBe("claude");
  });

  it("uses the session harness when there was no handoff", () => {
    const turn = [user("u", "go"), assistant("a", "done")];
    expect(harnessForTurn(turn, turn, "claude")).toBe("claude");
  });

  it("attributes a turn before a handoff to the outgoing provider", () => {
    const first = [user("u1", "go"), assistant("a1", "working")];
    const blocks: Block[] = [
      ...first,
      {
        id: "h",
        role: "handoff",
        text: "",
        handoff: { from: "claude", to: "codex", status: "ready" },
      },
      user("u2", "keep going"),
    ];
    expect(harnessForTurn(blocks, first, "codex")).toBe("claude");
  });

  it("attributes a turn after a handoff to the incoming provider", () => {
    const second = [user("u2", "keep going"), assistant("a2", "ok")];
    const blocks: Block[] = [
      user("u1", "go"),
      {
        id: "h",
        role: "handoff",
        text: "",
        handoff: { from: "claude", to: "codex", status: "ready" },
      },
      ...second,
    ];
    expect(harnessForTurn(blocks, second, "codex")).toBe("codex");
  });
});

describe("buildTurnHarnessMap", () => {
  function handoff(id: string, from: HarnessId, to: HarnessId): Block {
    return {
      id,
      role: "handoff",
      text: "",
      handoff: { from, to, status: "ready" },
    };
  }

  function resolveFromMap(
    map: ReadonlyMap<string, HarnessId>,
    turn: Block[],
    sessionHarness: HarnessId,
  ): HarnessId {
    const recorded = turn.find((block) => block.role === "user")?.turnModel;
    if (recorded) return recorded.harness;
    return map.get(turn[0].id) ?? sessionHarness;
  }

  it("matches harnessForTurn for legacy turns without handoffs", () => {
    const t1 = [user("u1", "first"), assistant("a1", "reply 1")];
    const t2 = [user("u2", "second"), assistant("a2", "reply 2")];
    const blocks = [...t1, ...t2];
    const map = buildTurnHarnessMap(blocks, "claude");

    for (const turn of [t1, t2]) {
      expect(resolveFromMap(map, turn, "claude")).toBe(
        harnessForTurn(blocks, turn, "claude"),
      );
    }
  });

  it("matches harnessForTurn across pre-handoff turns, multiple handoffs, and standalone Mono replies", () => {
    const preHandoffLegacy = [user("u1", "start"), assistant("a1", "working")];
    const standaloneMono = [assistant("m1", "standalone status update")];
    const h1 = handoff("h1", "claude", "codex");
    const postFirstHandoff = [
      user("u2", "continue"),
      assistant("a2", "on codex"),
    ];
    const recordedTurn: Block[] = [
      {
        ...user("u3", "explicit model"),
        turnModel: {
          harness: "cursor",
          id: "cursor:composer-1",
          name: "Composer 1",
        },
      },
      assistant("a3", "done"),
    ];
    const h2 = handoff("h2", "codex", "pi");
    const postSecondHandoff = [assistant("m2", "post-handoff standalone")];

    const blocks: Block[] = [
      ...preHandoffLegacy,
      ...standaloneMono,
      h1,
      ...postFirstHandoff,
      ...recordedTurn,
      h2,
      ...postSecondHandoff,
    ];
    const turns = [
      preHandoffLegacy,
      standaloneMono,
      [h1],
      postFirstHandoff,
      recordedTurn,
      [h2],
      postSecondHandoff,
    ];

    const map = buildTurnHarnessMap(blocks, "pi");
    expect(resolveFromMap(map, preHandoffLegacy, "pi")).toBe("claude");
    expect(resolveFromMap(map, standaloneMono, "pi")).toBe("claude");
    expect(resolveFromMap(map, postFirstHandoff, "pi")).toBe("codex");
    expect(resolveFromMap(map, recordedTurn, "pi")).toBe("cursor");
    expect(resolveFromMap(map, postSecondHandoff, "pi")).toBe("pi");

    for (const turn of turns) {
      expect(resolveFromMap(map, turn, "pi")).toBe(
        harnessForTurn(blocks, turn, "pi"),
      );
    }
  });

  it("handles an empty blocks array", () => {
    expect(buildTurnHarnessMap([], "claude").size).toBe(0);
  });

  it("scales linearly on 50 turns and 2,000 blocks compared to per-turn harnessForTurn", () => {
    const turnCount = 50;
    const blocksPerTurn = 40; // 50 * 40 = 2,000 blocks
    const blocksWithHandoffs: Block[] = [];
    const blocksWithoutHandoffs: Block[] = [];
    const turns: Block[][] = [];

    for (let t = 0; t < turnCount; t++) {
      if (t === 20) {
        blocksWithHandoffs.push(handoff("h-1", "claude", "codex"));
      }
      if (t === 35) {
        blocksWithHandoffs.push(handoff("h-2", "codex", "cursor"));
      }
      const turn: Block[] = [user(`u-${t}`, `prompt ${t}`)];
      for (let b = 1; b < blocksPerTurn; b++) {
        turn.push(assistant(`a-${t}-${b}`, `chunk ${b}`));
      }
      blocksWithHandoffs.push(...turn);
      blocksWithoutHandoffs.push(...turn);
      turns.push(turn);
    }

    // Verify exact parity for all 50 turns both with and without handoffs.
    const handoffMap = buildTurnHarnessMap(blocksWithHandoffs, "cursor");
    const plainMap = buildTurnHarnessMap(blocksWithoutHandoffs, "cursor");
    expect(plainMap.size).toBe(0);
    for (const turn of turns) {
      expect(handoffMap.get(turn[0].id) ?? "cursor").toBe(
        harnessForTurn(blocksWithHandoffs, turn, "cursor"),
      );
      expect(plainMap.get(turn[0].id) ?? "cursor").toBe(
        harnessForTurn(blocksWithoutHandoffs, turn, "cursor"),
      );
    }

    // Warm up JIT before timing 30 simulated foreground frames.
    const frames = 30;
    for (let w = 0; w < 5; w++) {
      for (const turn of turns) {
        harnessForTurn(blocksWithoutHandoffs, turn, "cursor");
      }
      const warmMap = buildTurnHarnessMap(blocksWithoutHandoffs, "cursor");
      for (const turn of turns) warmMap.get(turn[0].id);
    }

    const beforeStart = performance.now();
    let beforeHits = 0;
    for (let f = 0; f < frames; f++) {
      for (const turn of turns) {
        if (harnessForTurn(blocksWithoutHandoffs, turn, "cursor")) beforeHits++;
      }
    }
    const beforeMs = performance.now() - beforeStart;

    const afterStart = performance.now();
    let afterHits = 0;
    for (let f = 0; f < frames; f++) {
      const frameMap = buildTurnHarnessMap(blocksWithoutHandoffs, "cursor");
      for (const turn of turns) {
        if (frameMap.get(turn[0].id) ?? "cursor") afterHits++;
      }
    }
    const afterMs = performance.now() - afterStart;

    expect(beforeHits).toBe(frames * turnCount);
    expect(afterHits).toBe(frames * turnCount);
    expect(afterMs).toBeLessThan(beforeMs);
  });
});

describe("turn extracts", () => {
  it("reads the user request, report, and edited files", () => {
    const turn = [
      user("u", "fix the footer"),
      assistant("a1", "I'll patch UsageFooter."),
      edit("e", "/repo/src/chrome/UsageFooter.tsx"),
      { id: "p", role: "plan" as const, text: "## Plan\n\n- edit the chip" },
      assistant("a2", "Done."),
    ];
    expect(turnUserRequest(turn)).toBe("fix the footer");
    expect(turnReport(turn)).toBe(
      "I'll patch UsageFooter.\n\n## Plan\n\n- edit the chip\n\nDone.",
    );
    expect(turnEditedFiles(turn, "/repo")).toEqual([
      "src/chrome/UsageFooter.tsx",
    ]);
  });

  it("dedupes edited paths", () => {
    expect(
      turnEditedFiles(
        [edit("a", "src/App.tsx"), edit("b", "src/App.tsx")],
        "/repo",
      ),
    ).toEqual(["src/App.tsx"]);
  });
});

describe("secondOpinionTargets", () => {
  const all: HarnessId[] = [
    "claude",
    "codex",
    "cursor",
    "opencode",
    "pi",
    "omp",
    "fx",
    "grok",
  ];
  const installed = (id: HarnessId) => id === "claude" || id === "codex";
  const visible = (id: HarnessId) => all.includes(id);

  it("drops the provider that did the work", () => {
    expect(
      secondOpinionTargets("claude", {
        installed,
        visible,
        probed: true,
      }),
    ).toEqual(["codex"]);
  });

  it("hides providers the user turned off in the picker", () => {
    expect(
      secondOpinionTargets("claude", {
        installed: () => true,
        visible: (id) => id === "codex",
        probed: true,
      }),
    ).toEqual(["codex"]);
  });

  it("keeps unprobed visible providers so the menu can open", () => {
    expect(
      secondOpinionTargets("claude", {
        installed: () => false,
        visible: (id) => id === "codex" || id === "cursor",
        probed: false,
      }),
    ).toEqual(["codex", "cursor"]);
  });

  it("can include the current provider for choosing another model", () => {
    expect(
      secondOpinionTargets("codex", {
        installed,
        visible,
        probed: true,
        includeCurrent: true,
      }),
    ).toEqual(["codex", "claude"]);
  });
});

describe("buildSecondOpinionPrompt", () => {
  it("asks the next agent to review and names the files", () => {
    const prompt = buildSecondOpinionPrompt({
      from: "claude",
      userRequest: "fix the footer",
      report: "Updated the usage chip.",
      files: ["src/chrome/UsageFooter.tsx"],
    });
    expect(prompt).toContain("Claude Code");
    expect(prompt).toContain("fix the footer");
    expect(prompt).toContain("Updated the usage chip.");
    expect(prompt).toContain("- src/chrome/UsageFooter.tsx");
    expect(prompt).toContain("Do not redo the task from scratch");
  });

  it("still builds a prompt when the turn left no summary or edits", () => {
    const prompt = buildSecondOpinionPrompt({
      from: "codex",
      userRequest: "",
      report: "",
      files: [],
    });
    expect(prompt).toContain("Codex");
    expect(prompt).toContain("(no user message on this turn)");
    expect(prompt).toContain("(no written summary");
    expect(prompt).toContain("(none recorded on this turn)");
  });
});

describe("buildSecondOpinionCard", () => {
  it("keeps a short request and the file count", () => {
    expect(
      buildSecondOpinionCard({
        from: "claude",
        to: "codex",
        userRequest: "  fix the footer\nplease  ",
        files: ["a.ts", "b.ts"],
      }),
    ).toEqual({
      from: "claude",
      to: "codex",
      request: "fix the footer please",
      files: 2,
    });
  });

  it("omits empty request and file fields", () => {
    expect(
      buildSecondOpinionCard({
        from: "cursor",
        to: "pi",
        userRequest: "   ",
        files: [],
      }),
    ).toEqual({ from: "cursor", to: "pi" });
  });

  it("marks a split-pane continue as a handoff", () => {
    expect(
      buildSecondOpinionCard({
        from: "claude",
        to: "codex",
        userRequest: "fix the footer",
        files: ["a.ts"],
        kind: "handoff",
      }),
    ).toEqual({
      from: "claude",
      to: "codex",
      request: "fix the footer",
      files: 1,
      kind: "handoff",
    });
  });
});

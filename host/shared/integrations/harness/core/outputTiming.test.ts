import { describe, expect, it } from "vitest";
import type { TurnMetrics } from "../../../features/sessions/model/session";
import { timeClaudeOutput } from "../providers/claude/claudeProtocol";
import {
  codexCallOutputTokens,
  SHORTEST_TIMED_CODEX_MS,
  timeCodexOutput,
} from "../providers/codex/codexProtocol";
import {
  type OpenCodePart,
  type OpenCodeWriting,
  openCodeTimedCalls,
  timeOpenCodePart,
} from "../providers/opencode/opencodeProtocol";
import { timePiOutput } from "../providers/pi/piProtocol";
import { OutputTiming } from "./outputTiming";

const timed = (timedOutputTokens: number, timedOutputMs: number) => ({
  timedOutputTokens,
  timedOutputMs,
});

describe("OutputTiming", () => {
  it("announces the first output once and has no figures without a call", () => {
    const timing = new OutputTiming();
    expect(timing.takeFirst()).toBeNull();
    timing.seen(5);
    timing.wrote(9);
    expect(timing.takeFirst()).toEqual({ type: "output.started", at: 5 });
    expect(timing.takeFirst()).toBeNull();
    expect(timing.metrics()).toEqual({});
  });

  it("times each Claude call from its first block to its last token", () => {
    const timing = new OutputTiming();
    const at = (time: number, event: object, parent?: string) =>
      timeClaudeOutput(
        timing,
        { type: "stream_event", event, parent_tool_use_id: parent ?? null },
        time,
      );
    const start = { type: "message_start" };
    const block = { type: "content_block_start" };
    const end = (tokens: number) => ({
      type: "message_delta",
      usage: { output_tokens: tokens },
    });
    at(2500, start);
    at(3000, block);
    at(3400, block);
    at(5000, end(300));
    // The tool runs for a minute, and its subagent writes meanwhile.
    at(6000, block, "toolu_agent");
    at(65_000, start);
    at(66_000, block);
    at(67_000, end(150));
    // An answer in one piece and a call that broke off have no speed.
    at(70_000, start);
    at(70_000, block);
    at(70_100, end(80));
    at(80_000, start);
    at(80_100, block);
    at(90_000, start);
    at(91_000, end(40));
    expect(timing.takeFirst()?.at).toBe(3000);
    expect(timing.metrics()).toEqual(timed(450, 3000));
  });

  it("takes a Claude reply that was not streamed as the first output", () => {
    const timing = new OutputTiming();
    timeClaudeOutput(
      timing,
      { type: "assistant", parent_tool_use_id: "toolu_agent" },
      10,
    );
    timeClaudeOutput(timing, { type: "assistant" }, 20);
    expect(timing.takeFirst()?.at).toBe(20);
  });

  it("times a Codex call until its first tool starts", () => {
    const timing = new OutputTiming(SHORTEST_TIMED_CODEX_MS);
    // Frames can be handled later than Codex says they happened.
    const item = (method: "started" | "completed", type: string, at: number) =>
      timeCodexOutput(
        timing,
        `item/${method}`,
        { [`${method}AtMs`]: at, item: { type } },
        at + 5000,
      );
    const bill = (outputTokens: number) =>
      timing.billed(
        codexCallOutputTokens({ tokenUsage: { last: { outputTokens } } }),
      );
    item("started", "userMessage", 1500);
    item("started", "reasoning", 2200);
    item("completed", "reasoning", 3000);
    item("started", "commandExecution", 4200);
    item("completed", "commandExecution", 50_000);
    bill(100);
    expect(timing.takeFirst()?.at).toBe(2200);
    expect(timing.metrics()).toEqual(timed(100, 2000));
    // A patch is still being written when its item starts.
    item("started", "reasoning", 51_000);
    item("started", "fileChange", 53_000);
    bill(3000);
    // Too short to tell.
    item("started", "agentMessage", 60_000);
    item("completed", "agentMessage", 60_900);
    bill(700);
    // The interrupted call is made again.
    item("started", "reasoning", 61_000);
    timeCodexOutput(timing, "error", {}, 65_000);
    item("started", "agentMessage", 70_000);
    item("completed", "agentMessage", 71_000);
    bill(50);
    expect(timing.metrics()).toEqual(timed(150, 3000));
  });

  it("uses the arrival time when Codex gives none", () => {
    const timing = new OutputTiming(SHORTEST_TIMED_CODEX_MS);
    const item = { type: "agentMessage" };
    timeCodexOutput(timing, "item/started", { item }, 1000);
    timeCodexOutput(timing, "item/completed", { item }, 3000);
    timing.billed(80);
    expect(timing.metrics()).toEqual(timed(80, 2000));
  });

  it("times what Pi showed", () => {
    const timing = new OutputTiming();
    const start = { type: "message_start", message: { role: "assistant" } };
    const update = (type: string) => ({
      type: "message_update",
      assistantMessageEvent: { type },
    });
    const end = (output: number, reasoning: number) => ({
      type: "message_end",
      message: { role: "assistant", usage: { output, reasoning } },
    });
    timePiOutput(timing, start, 1500);
    timePiOutput(timing, update("start"), 1500);
    timePiOutput(timing, update("thinking_start"), 4000);
    timePiOutput(timing, update("toolcall_end"), 5000);
    timePiOutput(timing, end(120, 100), 5200);
    // Thinking that was billed but not shown took an unknown time.
    timePiOutput(timing, start, 20_000);
    timePiOutput(timing, update("text_start"), 29_000);
    timePiOutput(timing, update("text_end"), 30_000);
    timePiOutput(timing, end(900, 800), 30_000);
    expect(timing.takeFirst()?.at).toBe(4000);
    expect(timing.metrics()).toEqual(timed(120, 1000));
  });

  it("times an OpenCode message until its tool starts", () => {
    const writing = new Map<string, OpenCodeWriting>();
    const parts = new Map<string, OpenCodePart>();
    const at = (time: number, part: OpenCodePart) => {
      const wrote = timeOpenCodePart(writing, part, parts.get(part.id), time);
      parts.set(part.id, part);
      return wrote;
    };
    const text = (value: string): OpenCodePart => ({
      id: "text",
      messageID: "one",
      type: "text",
      text: value,
    });
    const tool = (status: string): OpenCodePart => ({
      id: "tool",
      messageID: "one",
      type: "tool",
      state: { status },
    });
    expect(at(900, { id: "step", messageID: "one", type: "step-start" })).toBe(
      false,
    );
    expect(at(1000, text("a"))).toBe(true);
    expect(at(1500, text("ab"))).toBe(true);
    expect(at(1700, text("ab"))).toBe(false);
    expect(at(2000, tool("pending"))).toBe(true);
    expect(at(3000, tool("running"))).toBe(true);
    expect(at(4000, tool("running"))).toBe(false);
    expect(at(9000, tool("completed"))).toBe(false);
    const metrics = new Map<string, TurnMetrics>([
      ["one", { outputTokens: 60 }],
      ["never-seen", { outputTokens: 500 }],
    ]);
    const timing = new OutputTiming();
    // OpenCode repeats its messages, so the same call is given again.
    timing.setCalls(openCodeTimedCalls(writing, metrics));
    timing.setCalls(openCodeTimedCalls(writing, metrics));
    expect(timing.metrics()).toEqual(timed(60, 2000));
  });
});

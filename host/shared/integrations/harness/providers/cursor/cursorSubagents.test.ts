import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StoredCursorSubagentRun } from "./cursorStore";
import { cursorAgentLabel } from "./cursorSubagents";

const read = vi.hoisted(() => vi.fn());
vi.mock("./cursorStore", () => ({ readStoredCursorSubagentRuns: read }));

const run: StoredCursorSubagentRun = {
  agentId: "child",
  toolCallId: "spawn",
  revision: "7",
  agentType: "generalPurpose",
  prompt:
    "Perform a read-only, defect-first code review of OpenCode subagent work in /repo.\nInspect the diff.",
  steps: [
    { id: "child:blob:0", kind: "message", text: "Inspecting the diff." },
    {
      id: "child:tool:shell",
      kind: "tool",
      text: "",
      toolName: "Shell",
      args: { command: "git diff" },
      status: "completed",
      output: "diff --git a/a.ts b/a.ts",
    },
    { id: "child:last:0", kind: "message", text: "One finding." },
  ],
};

beforeEach(() => {
  read.mockReset().mockResolvedValue([run]);
});

describe("Cursor stored subagents", () => {
  it.each([
    "Task: Subagent task",
    ": Subagent task",
    "Subagent",
    "Task",
    "Agent",
  ])("rejects the placeholder %s as a name", (title) => {
    expect(cursorAgentLabel(title)).toBeUndefined();
  });
});

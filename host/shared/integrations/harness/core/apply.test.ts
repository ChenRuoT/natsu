import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../../../features/sessions/model/session";
import { newSession } from "../../../testSession";
import { previewFromTool } from "../providers/claude/claudeProtocol";
import { applyHarnessEvent, stopStreaming } from "./apply";

let now = 0;

beforeEach(() => {
  now = 0;
  vi.spyOn(Date, "now").mockImplementation(() => now);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("approval lifetime", () => {
  function waitingForApproval() {
    let session: Session = { ...newSession("codex", "/tmp"), busy: true };
    session = applyHarnessEvent(session, {
      type: "tool.started",
      callId: "shell-1",
      title: "Run npm test",
      kind: "execute",
      status: "pending",
    });
    return applyHarnessEvent(session, {
      type: "approval.requested",
      requestId: 7,
      callId: "shell-1",
      title: "Run npm test",
      kind: "execute",
    });
  }

  it("cancels an unresolved request when its turn stops", () => {
    const session = stopStreaming(waitingForApproval());
    const tool = session.blocks.find(
      (block) => block.tool?.callId === "shell-1",
    );

    expect(session.busy).toBe(false);
    expect(tool).toMatchObject({
      streaming: false,
      tool: { status: "cancelled" },
      approval: { requestId: 7, decided: "cancelled" },
    });
  });
});

describe("turn timing", () => {
  function sent(): Session {
    const session = newSession("claude", "/tmp");
    return {
      ...session,
      busy: true,
      blocks: [{ id: "u", role: "user", text: "hello", startedAt: 1000 }],
    };
  }

  it("keeps the selected route when dsh reports its resolved model", () => {
    const session = sent();
    session.blocks[0].turnModel = {
      harness: "dsh",
      id: "dsh:route/alias",
      name: "Alias",
    };
    const result = applyHarnessEvent(session, {
      type: "turn.metrics",
      resolvedModel: "flash",
      outputTokens: 10,
    });
    expect(result.blocks[0].turnModel).toMatchObject({
      id: "dsh:route/alias",
      resolvedId: "dsh:flash",
    });
  });

  it("records the wait for the first output only", () => {
    now = 3500;
    let session = applyHarnessEvent(sent(), {
      type: "status",
      text: "Connecting",
    });
    expect(session.blocks[0].turnMetrics).toBeUndefined();
    session = applyHarnessEvent(session, { type: "message.delta", text: "a" });
    now = 9000;
    session = applyHarnessEvent(session, { type: "message.delta", text: "b" });
    expect(session.blocks[0].turnMetrics).toEqual({ firstTokenMs: 2500 });
  });

  it("prefers what the adapter saw and keeps it with the usage", () => {
    now = 9000;
    let session = applyHarnessEvent(sent(), {
      type: "output.started",
      at: 1800,
    });
    session = applyHarnessEvent(session, { type: "message.delta", text: "a" });
    session = applyHarnessEvent(session, {
      type: "turn.metrics",
      outputTokens: 500,
      timedOutputTokens: 450,
      timedOutputMs: 3000,
    });
    session = applyHarnessEvent(session, {
      type: "turn.metrics",
      outputTokens: 520,
    });
    expect(session.blocks[0].turnMetrics).toEqual({
      firstTokenMs: 800,
      outputTokens: 520,
      timedOutputTokens: 450,
      timedOutputMs: 3000,
    });
  });
});

describe("streamed markdown", () => {
  it("keeps heading breaks, tables, and doubled letters", () => {
    const chunks = [
      "# Result",
      "\n",
      "\n",
      "book",
      "keeper..\n",
      "\n",
      "| a | b |\n",
      "| --- | --- |\n",
      "| 1 | 2 |",
    ];
    const session = chunks.reduce(
      (current, text) =>
        applyHarnessEvent(current, { type: "message.delta", text }),
      newSession("pi", "/tmp"),
    );
    expect(session.blocks[0]?.text).toBe(chunks.join(""));
  });

  it("stores generated images as standalone blocks without assistant text", () => {
    const session = applyHarnessEvent(newSession("codex", "/tmp"), {
      type: "image.generated",
      itemId: "image_1",
      path: "/app-data/generated-images/image.png",
      name: "generated-image",
      mimeType: "image/png",
      size: 8,
      alt: "A clean product photo",
    });

    expect(session.blocks).toMatchObject([
      {
        role: "image",
        text: "",
        image: {
          path: "/app-data/generated-images/image.png",
          name: "generated-image",
          mimeType: "image/png",
          size: 8,
          alt: "A clean product photo",
        },
      },
    ]);
  });

  it("does not double an assistant block when a completed snapshot repeats it", () => {
    let session = newSession("claude", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "I'll read the file",
    });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "I'll read the file",
    });
    expect(session.blocks).toHaveLength(1);
    expect(session.blocks[0]?.text).toBe("I'll read the file");
  });

  it("continues open prose through status rows, then completes it", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "contributor（",
    });
    const id = session.blocks[0].id;
    session = applyHarnessEvent(session, {
      type: "status",
      text: "Advisor reviewed this turn",
    });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "邮箱归属链已验证）",
    });
    expect(session.blocks.map((block) => block.text)).toEqual([
      "contributor（邮箱归属链已验证）",
      "Advisor reviewed this turn",
    ]);
    expect(session.blocks[0]).toMatchObject({ id, streaming: true });
    session = applyHarnessEvent(session, { type: "message.completed" });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "Next message.",
    });
    expect(session.blocks[0].streaming).toBe(false);
    expect(session.blocks[2]).toMatchObject({
      role: "assistant",
      text: "Next message.",
    });
  });

  it("keeps adjacent completed assistant messages in separate blocks", () => {
    let session = newSession("codex", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "- update the notes and commit",
    });
    session = applyHarnessEvent(session, { type: "message.completed" });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "Connect returned an empty file for one image.",
    });
    session = applyHarnessEvent(session, { type: "message.completed" });

    expect(session.blocks).toMatchObject([
      {
        role: "assistant",
        text: "- update the notes and commit",
        streaming: false,
      },
      {
        role: "assistant",
        text: "Connect returned an empty file for one image.",
        streaming: false,
      },
    ]);
    expect(session.blocks[0].id).not.toBe(session.blocks[1].id);
  });

  it.each([false, true])(
    "seals open prose at an interjection, with preceding status: %s",
    (status) => {
      let session = newSession("omp", "/tmp");
      session = applyHarnessEvent(session, {
        type: "message.delta",
        text: "contributor（",
      });
      const id = session.blocks[0].id;
      if (status)
        session = applyHarnessEvent(session, {
          type: "status",
          text: "Reviewed",
        });
      session = applyHarnessEvent(session, {
        type: "interjection",
        text: "Review",
        customType: "advisor",
      });
      expect(session.blocks[0]).toMatchObject({ id, streaming: false });
      session = applyHarnessEvent(session, {
        type: "message.delta",
        text: "邮箱归属链已验证）",
      });
      expect(session.blocks.map((block) => block.text)).toEqual([
        "contributor（",
        ...(status ? ["Reviewed"] : []),
        "Review",
        "邮箱归属链已验证）",
      ]);
      expect(session.blocks.at(-1)).toMatchObject({
        role: "assistant",
        streaming: true,
      });
      expect(session.blocks.at(-1)!.id).not.toBe(id);
    },
  );

  it("does not resume a sealed assistant through status after an interjection", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "First.",
    });
    const id = session.blocks[0].id;
    session = applyHarnessEvent(session, {
      type: "interjection",
      text: "Review",
      customType: "advisor",
    });
    session = applyHarnessEvent(session, {
      type: "status",
      text: "Advisor reviewed this turn",
    });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "Second.",
    });
    expect(session.blocks.map((block) => block.text)).toEqual([
      "First.",
      "Review",
      "Advisor reviewed this turn",
      "Second.",
    ]);
    expect(session.blocks[0]).toMatchObject({
      id,
      streaming: false,
      text: "First.",
    });
    expect(session.blocks.at(-1)!.id).not.toBe(id);
  });

  it("keeps stacked interjections as hard boundaries", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "First.",
    });
    session = applyHarnessEvent(session, {
      type: "interjection",
      text: "One",
      customType: "advisor",
    });
    session = applyHarnessEvent(session, {
      type: "interjection",
      text: "Two",
      customType: "advisor",
    });
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "Second.",
    });
    expect(session.blocks.map((block) => [block.role, block.text])).toEqual([
      ["assistant", "First."],
      ["system", "One"],
      ["system", "Two"],
      ["assistant", "Second."],
    ]);
  });

  it("seals open reasoning at an interjection", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "reasoning.delta",
      text: "Think",
    });
    const id = session.blocks[0].id;
    session = applyHarnessEvent(session, {
      type: "interjection",
      text: "Review",
      customType: "advisor",
    });
    session = applyHarnessEvent(session, {
      type: "reasoning.delta",
      text: " more",
    });
    expect(session.blocks[0]).toMatchObject({
      id,
      text: "Think",
      streaming: false,
    });
    expect(session.blocks.at(-1)).toMatchObject({
      role: "reasoning",
      text: " more",
      streaming: true,
    });
    expect(session.blocks.at(-1)!.id).not.toBe(id);
  });

  it("continues open prose through many status rows", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "message.delta",
      text: "Hel",
    });
    const id = session.blocks[0].id;
    for (const text of ["A", "B", "C", "D", "E"]) {
      session = applyHarnessEvent(session, { type: "status", text });
    }
    session = applyHarnessEvent(session, { type: "message.delta", text: "lo" });
    expect(session.blocks[0]).toMatchObject({
      id,
      text: "Hello",
      streaming: true,
    });
    expect(
      session.blocks.filter((block) => block.role === "system"),
    ).toHaveLength(5);
  });

  it("continues reasoning across status but seals it when a tool starts", () => {
    let session = newSession("omp", "/tmp");
    session = applyHarnessEvent(session, {
      type: "reasoning.delta",
      text: "Think",
    });
    session = applyHarnessEvent(session, { type: "status", text: "Reviewing" });
    session = applyHarnessEvent(session, {
      type: "reasoning.delta",
      text: " more",
    });
    expect(session.blocks[0]).toMatchObject({
      text: "Think more",
      streaming: true,
    });
    session = applyHarnessEvent(session, {
      type: "tool.started",
      callId: "call",
      title: "Read",
    });
    expect(session.blocks[0].streaming).toBe(false);
    session = applyHarnessEvent(session, { type: "status", text: "Waiting" });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "call",
      status: "completed",
    });
    expect(
      session.blocks.filter((block) => block.role === "tool"),
    ).toMatchObject([
      { streaming: false, tool: { callId: "call", status: "completed" } },
    ]);
    session = applyHarnessEvent(session, {
      type: "reasoning.delta",
      text: "New thought",
    });
    expect(session.blocks.at(-1)).toMatchObject({
      role: "reasoning",
      text: "New thought",
    });
  });
});

describe("usage limits", () => {
  it("records when a limited turn can resume", () => {
    const limited = applyHarnessEvent(newSession("codex", "/tmp"), {
      type: "usage.limited",
      resetsAt: 5_000,
    });
    expect(limited.usageLimit).toEqual({ resetsAt: 5_000 });
    expect(
      applyHarnessEvent(newSession("codex", "/tmp"), { type: "usage.limited" })
        .usageLimit,
    ).toEqual({});
  });
});

describe("applyHarnessEvent context", () => {
  it("tracks the newest level instead of summing turns", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, {
      type: "context",
      used: 30_000,
      window: 200_000,
    });
    session = applyHarnessEvent(session, { type: "context", used: 55_000 });
    expect(session.context).toEqual({ used: 55_000, window: 200_000 });
  });

  it("keeps the level when only a window arrives", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, { type: "context", used: 12_000 });
    session = applyHarnessEvent(session, { type: "context", window: 400_000 });
    expect(session.context).toEqual({ used: 12_000, window: 400_000 });
  });

  it("leaves blocks alone", () => {
    const session = applyHarnessEvent(newSession("codex", "/repo"), {
      type: "context",
      used: 1_000,
      window: 200_000,
    });
    expect(session.blocks).toEqual([]);
  });
});

describe("tool enrichment", () => {
  it("retains Edit and Write previews when a tool completes without repeating its input", () => {
    for (const [name, input] of [
      [
        "Edit",
        { file_path: "/notes.md", old_string: "old", new_string: "new" },
      ],
      ["Write", { file_path: "/notes.md", content: "  content\n" }],
      ["Write", { file_path: "/notes.md", content: "" }],
    ] as const) {
      const preview = previewFromTool(name, input)!;
      let session = applyHarnessEvent(newSession("claude", "/repo"), {
        type: "tool.started",
        callId: "edit",
        title: name,
        kind: "edit",
        status: "pending",
        preview,
      });
      session = applyHarnessEvent(session, {
        type: "tool.updated",
        callId: "edit",
        status: "completed",
      });
      expect(session.blocks[0].tool?.preview).toMatchObject(preview);
      expect(session.blocks[0].tool?.preview?.lines).toEqual(preview.lines);
    }
  });

  it("fills in a bare Read row when approval carries the path", () => {
    let session = newSession("cursor", "/repo");
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "call_1",
      title: "Read",
      kind: "read",
      status: "pending",
    });
    session = applyHarnessEvent(session, {
      type: "approval.requested",
      requestId: 1,
      title: "Read src/App.tsx",
      kind: "read",
      callId: "call_1",
      preview: { kind: "read", path: "src/App.tsx", fileName: "App.tsx" },
    });
    const tool = session.blocks.find(
      (block) => block.tool?.callId === "call_1",
    );
    expect(tool?.text).toBe("Read src/App.tsx");
    expect(tool?.tool?.preview?.path).toBe("src/App.tsx");
  });

  it("replaces a bare Bash label with the command once input arrives", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, {
      type: "tool.started",
      callId: "call_1",
      title: "Bash",
      kind: "execute",
      status: "pending",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "call_1",
      title: "ls",
      kind: "execute",
      status: "pending",
    });
    const tool = session.blocks.find(
      (block) => block.tool?.callId === "call_1",
    );
    expect(tool?.text).toBe("ls");
  });

  it("keeps a long shell command instead of the earlier Shell placeholder", () => {
    const command = `npm run check:web 2>&1 | grep -E "${"test output".repeat(28)}"`;
    expect(command.length).toBeGreaterThan(240);
    let session = applyHarnessEvent(newSession("claude", "/repo"), {
      type: "tool.started",
      callId: "call_1",
      title: "Shell",
      kind: "execute",
      status: "pending",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "call_1",
      title: command,
      kind: "execute",
      status: "pending",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "call_1",
      status: "completed",
    });
    expect(session.blocks[0].text).toBe(command);
    expect(session.blocks[0].tool?.status).toBe("completed");
  });
});

describe("clarifying questions", () => {
  const questions = [
    {
      id: "Which file?",
      prompt: "Which file?",
      multiSelect: false,
      allowCustom: true,
      options: [
        { id: "a.ts", label: "a.ts" },
        { id: "b.ts", label: "b.ts" },
      ],
    },
  ];

  it("parks the prompt on the session instead of an Allow/Deny row", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, {
      type: "question.asked",
      requestId: 3,
      title: "Which file?",
      questions,
    });
    expect(session.pendingQuestion).toEqual({
      requestId: 3,
      title: "Which file?",
      questions,
    });
    expect(session.blocks).toEqual([]);
  });

  it("clears the prompt when the user answers or skips", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, {
      type: "question.asked",
      requestId: 3,
      questions,
    });
    session = applyHarnessEvent(session, {
      type: "question.resolved",
      requestId: 3,
      decision: "answered",
    });
    expect(session.pendingQuestion).toBeUndefined();
  });

  it("drops a parked prompt when the turn stops", () => {
    let session = newSession("claude", "/repo");
    session = applyHarnessEvent(session, {
      type: "question.asked",
      requestId: 3,
      questions,
    });
    session = stopStreaming(session);
    expect(session.pendingQuestion).toBeUndefined();
  });
});

describe("subagent steps", () => {
  it("keeps model metadata before steps arrive and preserves it through later updates", () => {
    let session = applyHarnessEvent(newSession("codex", "/tmp"), {
      type: "tool.started",
      callId: "spawn",
      kind: "agent",
      title: "Review",
      agentModel: "gpt-5.6-sol",
    });
    expect(session.blocks[0].agentRun).toEqual({
      name: "Review",
      model: "gpt-5.6-sol",
      steps: [],
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "spawn",
      title: "Review auth",
    });
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "spawn",
      stepId: "s1",
      kind: "message",
      text: "Checking auth",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "spawn",
      agentModel: "gpt-5.6-terra",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "spawn",
      status: "completed",
    });
    expect(session.blocks[0].agentRun).toMatchObject({
      name: "Review auth",
      model: "gpt-5.6-terra",
      steps: [{ text: "Checking auth" }],
    });
    expect(session.blocks[0].tool?.status).toBe("completed");
  });

  const spawn = () =>
    applyHarnessEvent(newSession("claude", "/tmp"), {
      type: "tool.started",
      callId: "agent-1",
      title: "Correctness review",
      kind: "agent",
      status: "in_progress",
    });

  it("mirrors a subagent's work onto the call that spawned it", () => {
    let session = spawn();
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "Read src/App.tsx",
      toolKind: "read",
      status: "in_progress",
    });
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "m1",
      kind: "message",
      text: "Two regressions stand out.",
    });

    const run = session.blocks[0].agentRun;
    expect(run?.name).toBe("Correctness review");
    expect(run?.steps).toHaveLength(2);
    expect(run?.steps[0]).toMatchObject({
      kind: "tool",
      text: "Read src/App.tsx",
      status: "in_progress",
    });
    expect(run?.steps[1]).toMatchObject({ kind: "message" });
  });

  it("settles a step in place instead of repeating it", () => {
    let session = spawn();
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "Read src/App.tsx",
      status: "in_progress",
    });
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "",
      status: "completed",
    });

    const steps = session.blocks[0].agentRun?.steps ?? [];
    expect(steps).toHaveLength(1);
    // The result renames nothing: the row keeps the label the call announced.
    expect(steps[0]).toMatchObject({
      text: "Read src/App.tsx",
      status: "completed",
    });
  });

  it("drops a step with no parent call to hang it on", () => {
    const session = spawn();
    expect(
      applyHarnessEvent(session, {
        type: "agent.step",
        callId: "agent-missing",
        stepId: "t1",
        kind: "tool",
        text: "Read src/App.tsx",
      }),
    ).toBe(session);
  });

  it("caps a failed step's error output like the parent's own", () => {
    let session = spawn();
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "npm test",
      status: "failed",
      detail: "boom ".repeat(4_000),
    });

    const detail = session.blocks[0].agentRun?.steps[0].detail ?? "";
    expect(detail.length).toBeLessThanOrEqual(8_002);
    expect(detail.endsWith("…")).toBe(true);
  });

  it("drops a blank error output rather than carrying it around", () => {
    let session = spawn();
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "npm test",
      status: "failed",
      detail: "   ",
    });

    expect(session.blocks[0].agentRun?.steps[0]).not.toHaveProperty("detail");
  });

  it("keeps the parent tool block's own identity", () => {
    let session = spawn();
    session = applyHarnessEvent(session, {
      type: "agent.step",
      callId: "agent-1",
      stepId: "t1",
      kind: "tool",
      text: "Read src/App.tsx",
    });
    session = applyHarnessEvent(session, {
      type: "tool.updated",
      callId: "agent-1",
      title: "Correctness review",
      kind: "agent",
      status: "completed",
      detail: "No regressions found.",
    });

    expect(session.blocks[0].tool?.status).toBe("completed");
    expect(session.blocks[0].agentRun?.steps).toHaveLength(1);
  });
});

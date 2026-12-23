import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HarnessEvent, SendTurnInput } from "../../core/types";
import { modelsFor, resetHarnessModelOverlays } from "../../../../features/sessions/model/models";

const V4_FLASH = String.raw`["deepseek-official","deepseek-v4-flash"]`;
const V4_PRO = String.raw`["deepseek-official","deepseek-v4-pro"]`;

const mock = vi.hoisted(() => {
  const listeners = new Map<string, (line: string) => void>();
  const exits = new Map<string, (code: number | null) => void>();
  return {
    listeners,
    exits,
    sent: [] as {
      thread: string;
      id?: number;
      method?: string;
      params?: Record<string, unknown>;
      result?: unknown;
    }[],
    spawn: vi.fn(async (_id: string, ..._rest: unknown[]): Promise<void> => undefined),
    kill: vi.fn(async (id: string) => {
      listeners.delete(id);
      exits.delete(id);
    }),
    writeAttachment: vi.fn(async (name: string, _data: string) => `/tmp/natsu-attachments/${name}`),
    failures: new Map<string, { code: number; message: string }>(),
    autoPrompt: false,
    images: false,
  };
});

vi.mock("../../core/child", () => ({
  resolveDshBinary: async () => ({ path: "C:/dsh/bin/dsh.cmd", args: ["--profile", "acp"] }),
  harnessScratchDir: async () => "C:/Temp/natsu-harness-scratch",
  writeHarnessAttachment: mock.writeAttachment,
  spawnChild: mock.spawn,
  killChild: mock.kill,
  unwatchChild: (id: string) => {
    mock.listeners.delete(id);
    mock.exits.delete(id);
  },
  watchChild: (id: string, line: (line: string) => void, exit?: (code: number | null) => void) => {
    mock.listeners.set(id, line);
    if (exit) mock.exits.set(id, exit);
  },
  writeChild: async (thread: string, line: string) => {
    const message = JSON.parse(line);
    mock.sent.push({ thread, ...message });
    if (!message.method || message.id == null) return;
    if (message.method === "session/prompt" && !mock.autoPrompt) return;
    queueMicrotask(() => {
      const reply = (body: Record<string, unknown>) =>
        mock.listeners.get(thread)?.(JSON.stringify({ jsonrpc: "2.0", id: message.id, ...body }));
      const failure = mock.failures.get(message.method);
      if (failure) return reply({ error: failure });
      // The shapes `dsh --profile acp` 0.2.x returns.
      const configOptions = [
        {
          id: "model",
          name: "Model",
          category: "model",
          type: "select",
          currentValue: V4_FLASH,
          options: [
            {
              group: "deepseek-official",
              name: "DeepSeek",
              options: [
                { value: V4_FLASH, name: "deepseek-v4-flash" },
                { value: V4_PRO, name: "deepseek-v4-pro" },
              ],
            },
          ],
        },
        {
          id: "reasoning_effort",
          name: "Reasoning effort",
          category: "thought_level",
          type: "select",
          currentValue: "high",
          options: [
            { value: "off", name: "Off" },
            { value: "low", name: "Low" },
            { value: "high", name: "High" },
            { value: "max", name: "Max" },
          ],
        },
      ];
      switch (message.method) {
        case "initialize":
          return reply({
            result: {
              protocolVersion: 1,
              agentInfo: { name: "deepseek-harness-acp", version: "0.0.1" },
              agentCapabilities: {
                mcpCapabilities: { http: true },
                promptCapabilities: { image: mock.images, audio: false, embeddedContext: false },
                sessionCapabilities: { close: {}, list: {}, resume: {} },
              },
              authMethods: [],
            },
          });
        case "session/new":
          return reply({ result: { sessionId: "dsh-session", configOptions } });
        case "session/resume":
          return reply({ result: { configOptions } });
        case "session/prompt":
          return reply({ result: { stopReason: "end_turn" } });
        default:
          return reply({ result: {} });
      }
    });
  },
}));

const dsh = await import("./dsh");
const { refreshDshCatalog } = await import("./dshCatalog");
const { generateDshSessionTitle, runDshTextPrompt, stopDshTextPrompt } = await import("./dshText");

const childKeys = () => [...mock.listeners.keys()].filter((key) => key.startsWith("thread#"));
const childListener = () => mock.listeners.get(childKeys().at(-1)!)!;
const sent = (method: string) => mock.sent.filter((message) => message.method === method);
const waitPrompt = () => vi.waitFor(() => expect(sent("session/prompt").length).toBeGreaterThan(0));
const response = (id: number) =>
  [...mock.sent].reverse().find((message) => message.id === id && message.result)?.result;
function emit(update: Record<string, unknown>) {
  childListener()(
    JSON.stringify({
      jsonrpc: "2.0",
      method: "session/update",
      params: { sessionId: "dsh-session", update },
    }),
  );
}
function askPermission(id = 7) {
  childListener()(
    JSON.stringify({
      jsonrpc: "2.0",
      id,
      method: "session/request_permission",
      params: {
        sessionId: "dsh-session",
        toolCall: { toolCallId: "call_00_write" },
        options: [
          { optionId: "allow-once", name: "Allow once", kind: "allow_once" },
          { optionId: "reject-once", name: "Reject", kind: "reject_once" },
        ],
      },
    }),
  );
}
function finishPrompt(stopReason = "end_turn") {
  const prompt = sent("session/prompt").at(-1)!;
  childListener()(JSON.stringify({ jsonrpc: "2.0", id: prompt.id, result: { stopReason } }));
}

describe("dsh ACP transport", () => {
  let events: HarnessEvent[];
  let input: SendTurnInput;

  beforeEach(() => {
    mock.sent.length = 0;
    mock.failures.clear();
    mock.autoPrompt = false;
    mock.images = false;
    mock.spawn.mockClear();
    mock.kill.mockClear();
    mock.writeAttachment.mockClear();
    events = [];
    input = {
      sessionId: "thread",
      cwd: "/repo",
      model: "dsh:default",
      text: "hi",
      runtimeMode: "supervised",
      onEvent: (event) => events.push(event),
    };
  });
  afterEach(async () => {
    await dsh.forgetDshSession("thread");
    resetHarnessModelOverlays();
  });

  it("launches the acp profile, opens a session and completes a turn", async () => {
    mock.autoPrompt = true;
    await dsh.sendDshTurn(input);
    expect(mock.spawn).toHaveBeenCalledWith(
      expect.stringMatching(/^thread#\d+$/),
      "C:/dsh/bin/dsh.cmd",
      ["--profile", "acp"],
      "/repo",
      undefined,
      "dsh",
    );
    expect(sent("session/new")[0].params).toEqual({ cwd: "/repo", mcpServers: [] });
    expect(sent("session/prompt")[0].params).toEqual({
      sessionId: "dsh-session",
      prompt: [{ type: "text", text: "hi" }],
    });
    // The default model leaves dsh's own selection alone.
    expect(sent("session/set_config_option")).toEqual([]);
    expect(events).toContainEqual({
      type: "session.providerBound",
      providerSessionId: "dsh-session",
    });
    expect(events).toContainEqual({ type: "message.completed" });
  });

  it("publishes the live model list and sends route tuples back verbatim", async () => {
    mock.autoPrompt = true;
    await dsh.sendDshTurn({
      ...input,
      model: "dsh:deepseek-official/deepseek-v4-pro",
      modelSettings: { effort: "max" },
    });
    expect(modelsFor("dsh").map((model) => model.id)).toContain(
      "dsh:deepseek-official/deepseek-v4-pro",
    );
    expect(sent("session/set_config_option").map((message) => message.params)).toEqual([
      { sessionId: "dsh-session", configId: "model", value: V4_PRO },
      { sessionId: "dsh-session", configId: "reasoning_effort", value: "max" },
    ]);
  });

  it("refuses a model dsh does not offer", async () => {
    await expect(dsh.sendDshTurn({ ...input, model: "dsh:other-route/ghost" })).rejects.toThrow(
      /does not offer model "other-route\/ghost"/,
    );
    expect(sent("session/prompt")).toEqual([]);
  });

  it("renders dsh tool calls with real kinds and unwrapped results", async () => {
    const turn = dsh.sendDshTurn(input);
    await waitPrompt();
    emit({
      sessionUpdate: "tool_call",
      toolCallId: "call_00_read",
      title: "read",
      kind: "other",
      status: "in_progress",
      rawInput: { file_path: "hello.txt" },
    });
    emit({
      sessionUpdate: "tool_call_update",
      toolCallId: "call_00_read",
      status: "completed",
      content: [
        {
          type: "content",
          content: {
            type: "text",
            text: "<path>/repo/hello.txt</path>\n<type>file</type>\n<content>\n1: blue heron\n</content>",
          },
        },
      ],
    });
    emit({ sessionUpdate: "usage_update", used: 6964, size: 1000000 });
    emit({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: "done" } });
    finishPrompt();
    await turn;
    const tools = events.filter((event) => event.type === "tool.updated");
    expect(tools[0]).toMatchObject({ callId: "call_00_read", kind: "read" });
    expect(tools[1]).toMatchObject({
      callId: "call_00_read",
      status: "completed",
      detail: "1: blue heron",
    });
    expect(events).toContainEqual({ type: "context", used: 6964, window: 1000000 });
    expect(events).toContainEqual({ type: "message.delta", text: "done" });
  });

  it("asks before an escalation, titled from the streamed call", async () => {
    const turn = dsh.sendDshTurn(input);
    await waitPrompt();
    emit({
      sessionUpdate: "tool_call",
      toolCallId: "call_00_write",
      title: "write",
      kind: "other",
      status: "in_progress",
      rawInput: { file_path: "/etc/outside.md", content: "x" },
    });
    askPermission(7);
    await vi.waitFor(() =>
      expect(events.some((event) => event.type === "approval.requested")).toBe(true),
    );
    const request = events.find((event) => event.type === "approval.requested");
    expect(request).toMatchObject({ requestId: 7, callId: "call_00_write", kind: "edit" });
    // Edit rows name the file through their preview, like every other harness.
    expect(request?.type === "approval.requested" && request.title).toBe("write");
    expect(request?.type === "approval.requested" && request.preview?.path).toBe("/etc/outside.md");
    expect(response(7)).toBeUndefined();
    dsh.respondDshApproval("thread", 7, "deny");
    await vi.waitFor(() =>
      expect(response(7)).toEqual({ outcome: { outcome: "selected", optionId: "reject-once" } }),
    );
    finishPrompt();
    await turn;
  });

  it("allows escalations on its own only in full access", async () => {
    const turn = dsh.sendDshTurn({ ...input, runtimeMode: "full-access" });
    await waitPrompt();
    askPermission(8);
    await vi.waitFor(() =>
      expect(response(8)).toEqual({ outcome: { outcome: "selected", optionId: "allow-once" } }),
    );
    expect(events.some((event) => event.type === "approval.requested")).toBe(false);
    finishPrompt();
    await turn;
  });

  it("resumes a bound conversation with session/resume", async () => {
    mock.autoPrompt = true;
    dsh.bindDshSession("thread", "saved-session", "/repo");
    await dsh.sendDshTurn(input);
    expect(sent("session/resume")[0].params).toEqual({
      sessionId: "saved-session",
      cwd: "/repo",
      mcpServers: [],
    });
    expect(sent("session/new")).toEqual([]);
    expect(sent("session/prompt")[0].params?.sessionId).toBe("saved-session");
  });

  it("explains a conversation dsh can no longer resume", async () => {
    mock.failures.set("session/resume", {
      code: -32602,
      message: "Invalid params: session is not resumable: saved-session",
    });
    dsh.bindDshSession("thread", "saved-session", "/repo");
    await expect(dsh.sendDshTurn(input)).rejects.toThrow(/could not find the saved conversation/);
  });

  it("adds the key fix to dsh's missing-key error", async () => {
    mock.failures.set("session/prompt", {
      code: -32603,
      message:
        'Internal error: turn failed: llm-deepseek: no API key for provider route "deepseek-official"; export DEEPSEEK_API_KEY in the launching environment',
    });
    mock.autoPrompt = true;
    await expect(dsh.sendDshTurn(input)).rejects.toThrow(/Set DEEPSEEK_API_KEY and restart Natsu/);
    const error = events.find((event) => event.type === "session.error");
    expect(error?.type === "session.error" && error.message).toContain("no API key");
  });

  it("cancels a running turn on the wire", async () => {
    const turn = dsh.sendDshTurn(input);
    await waitPrompt();
    await dsh.cancelDshTurn("thread");
    await turn;
    expect(sent("session/cancel")[0].params).toEqual({ sessionId: "dsh-session" });
  });

  it("sends images inline only when dsh says the model takes them", async () => {
    const image = {
      id: "i",
      name: "a.png",
      kind: "image" as const,
      mimeType: "image/png",
      size: 4,
      data: "aGV5",
      path: "/repo/a.png",
    };
    mock.autoPrompt = true;
    await dsh.sendDshTurn({ ...input, attachments: [image] });
    expect(sent("session/prompt")[0].params?.prompt).toEqual([
      { type: "text", text: "hi" },
      { type: "text", text: 'Attached file (read from disk): "/repo/a.png"' },
    ]);
    await dsh.forgetDshSession("thread");
    mock.sent.length = 0;
    mock.images = true;
    await dsh.sendDshTurn({ ...input, attachments: [image] });
    expect(sent("session/prompt")[0].params?.prompt).toMatchObject([
      { type: "text", text: "hi" },
      { type: "image", data: "aGV5" },
    ]);
  });

  it("persists a pasted image without a path when the model refuses inline images", async () => {
    const pasted = {
      id: "p",
      name: "clip.png",
      kind: "image" as const,
      mimeType: "image/png",
      size: 4,
      data: "aGV5",
    };
    mock.autoPrompt = true;
    await dsh.sendDshTurn({ ...input, attachments: [pasted] });
    expect(mock.writeAttachment).toHaveBeenCalledWith("clip.png", "aGV5");
    expect(sent("session/prompt")[0].params?.prompt).toEqual([
      { type: "text", text: "hi" },
      { type: "text", text: 'Attached file (read from disk): "/tmp/natsu-attachments/clip.png"' },
    ]);
  });

  it("clears streamed tool metadata between turns so reused call ids do not bleed", async () => {
    const first = dsh.sendDshTurn(input);
    await waitPrompt();
    emit({
      sessionUpdate: "tool_call",
      toolCallId: "call_00_write",
      title: "write",
      kind: "other",
      status: "in_progress",
      rawInput: { file_path: "/repo/turn1.md", content: "1" },
    });
    finishPrompt();
    await first;

    events.length = 0;
    const second = dsh.sendDshTurn(input);
    await vi.waitFor(() => expect(sent("session/prompt").length).toBe(2));
    askPermission(11);
    await vi.waitFor(() =>
      expect(events.some((event) => event.type === "approval.requested")).toBe(true),
    );
    const request = events.find((event) => event.type === "approval.requested");
    expect(request?.type === "approval.requested" && request.preview).toBeUndefined();
    dsh.respondDshApproval("thread", 11, "deny");
    await vi.waitFor(() =>
      expect(response(11)).toEqual({ outcome: { outcome: "selected", optionId: "reject-once" } }),
    );
    finishPrompt();
    await second;
  });
});

describe("dsh side runs", () => {
  beforeEach(() => {
    mock.sent.length = 0;
    mock.failures.clear();
    mock.autoPrompt = false;
    mock.spawn.mockClear();
    resetHarnessModelOverlays();
  });

  it("probes the catalog in the scratch directory and closes the session", async () => {
    await refreshDshCatalog();
    expect(mock.spawn.mock.calls[0][3]).toBe("C:/Temp/natsu-harness-scratch");
    expect(sent("session/new")[0].params?.cwd).toBe("C:/Temp/natsu-harness-scratch");
    expect(sent("session/close")[0].params).toEqual({ sessionId: "dsh-session" });
    expect(modelsFor("dsh").map((model) => model.name)).toEqual([
      "deepseek-v4-flash",
      "deepseek-v4-pro",
    ]);
  });

  it("titles a session from the scratch directory with reasoning off and tools refused", async () => {
    const title = generateDshSessionTitle({
      sessionId: "thread",
      cwd: "/repo",
      message: "Fix the login redirect loop",
    });
    await vi.waitFor(() => expect(sent("session/prompt").length).toBe(1));
    const child = mock.sent.find((message) => message.method === "session/prompt")!.thread;
    expect(mock.spawn.mock.calls[0][3]).toBe("C:/Temp/natsu-harness-scratch");
    expect(sent("session/set_config_option")[0].params).toMatchObject({
      configId: "reasoning_effort",
      value: "off",
    });
    mock.listeners.get(child)!(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 99,
        method: "session/request_permission",
        params: {
          toolCall: { toolCallId: "c" },
          options: [
            { optionId: "allow-once", kind: "allow_once" },
            { optionId: "reject-once", kind: "reject_once" },
          ],
        },
      }),
    );
    await vi.waitFor(() =>
      expect(response(99)).toEqual({ outcome: { outcome: "selected", optionId: "reject-once" } }),
    );
    mock.listeners.get(child)!(
      JSON.stringify({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: "Fix login redirect loop" },
          },
        },
      }),
    );
    const prompt = sent("session/prompt")[0];
    mock.listeners.get(child)!(
      JSON.stringify({ jsonrpc: "2.0", id: prompt.id, result: { stopReason: "end_turn" } }),
    );
    await expect(title).resolves.toMatchObject({ title: expect.stringContaining("login") });
    expect(sent("session/close")[0].params).toEqual({ sessionId: "dsh-session" });
  });

  it("unwinds an in-flight text prompt immediately when stopped", async () => {
    const running = runDshTextPrompt({ prompt: "title" });
    await vi.waitFor(() => expect(sent("session/prompt").length).toBe(1));
    await stopDshTextPrompt();
    await expect(running).rejects.toThrow(/stopped/i);
  });
});

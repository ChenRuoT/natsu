import { describe, expect, it } from "vitest";
import type { Attachment } from "../../../../features/sessions/model/session";
import { permissionRequestFromAcp } from "../antigravity/antigravityProtocol";
import {
  dshAcceptsImages,
  dshCurrentSelection,
  dshError,
  dshEventsFromUpdate,
  dshModelKey,
  dshModelsFromSession,
  dshModelValue,
  dshPromptBlocks,
  dshToolKind,
  dshVersionTooOld,
  DSH_API_KEY_HELP,
  isDshMissingApiKey,
  isMissingDshSession,
  normalizeDshUpdate,
  unwrapDshToolText,
} from "./dshProtocol";

// Real lines from `dsh --profile acp` (0.2.1-rc.3 / 0.2.2-rc.2), ids shortened.
const line = (raw: string) => JSON.parse(raw).params;

const READ_CALL = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"call_00_read","title":"read","kind":"other","status":"in_progress","rawInput":{"file_path":"hello.txt"}}}}`,
);
const READ_DONE = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_00_read","status":"completed","content":[{"type":"content","content":{"type":"text","text":"<path>C:\\work\\hello.txt</path>\n<type>file</type>\n<content>\n1: blue heron\n\n(End of file - total 1 lines)\n</content>"}}]}}}`,
);
const WRITE_CALL = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"call_00_write","title":"write","kind":"other","status":"in_progress","rawInput":{"file_path":"escalated.md","content":"escalated","sandbox_permissions":"danger-full-access","justification":"the user asked to escalate this write"}}}}`,
);
const WRITE_DONE = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_00_write","status":"completed","content":[{"type":"content","content":{"type":"text","text":"<path>/work/escalated.md</path>\n<type>file</type>\n<content>\nCreated file\n</content>"}}]}}}`,
);
const BASH_CALL = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"call_00_bash","title":"bash","kind":"other","status":"in_progress","rawInput":{"command":"git status --short"}}}}`,
);
const USAGE = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"usage_update","used":6964,"size":1000000}}}`,
);
const THOUGHT = line(
  String.raw`{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_thought_chunk","messageId":"m1","content":{"type":"text","text":"Let me check."}}}}`,
);
const PERMISSION = line(
  String.raw`{"jsonrpc":"2.0","id":1,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"call_00_write"},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}}`,
);

const SESSION_NEW = JSON.parse(
  String.raw`{"sessionId":"ff8dab6c","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"[\"deepseek-official\",\"deepseek-v4-flash\"]","options":[{"group":"deepseek-official","name":"DeepSeek","options":[{"value":"[\"deepseek-official\",\"deepseek-v4-flash\"]","name":"deepseek-v4-flash"},{"value":"[\"deepseek-official\",\"deepseek-flash\"]","name":"DeepSeek-V4.1-Flash"}]}]},{"id":"reasoning_effort","name":"Reasoning effort","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"off","name":"Off"},{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"max","name":"Max"}]}]}`,
);

const INITIALIZE = JSON.parse(
  String.raw`{"protocolVersion":1,"agentInfo":{"name":"deepseek-harness-acp","version":"0.0.1"},"agentCapabilities":{"mcpCapabilities":{"http":true},"promptCapabilities":{"image":false,"audio":false,"embeddedContext":false},"sessionCapabilities":{"close":{},"list":{},"resume":{}}},"authMethods":[]}`,
);

describe("dsh tool calls", () => {
  it("maps dsh tool names to the kinds Natsu renders", () => {
    expect(dshToolKind("read")).toBe("read");
    expect(dshToolKind("read_image")).toBe("read");
    expect(dshToolKind("write")).toBe("edit");
    expect(dshToolKind("str_replace_editor")).toBe("edit");
    expect(dshToolKind("apply_patch")).toBe("edit");
    expect(dshToolKind("Bash")).toBe("execute");
    expect(dshToolKind("pwsh")).toBe("execute");
    expect(dshToolKind("grep")).toBe("search");
    expect(dshToolKind("web")).toBeUndefined();
    expect(dshToolKind("constructor")).toBeUndefined();
    expect(dshToolKind("toString")).toBeUndefined();
    expect(dshToolKind(undefined)).toBeUndefined();
  });

  it("turns a read call into a read tool on the file it names", () => {
    const [event] = dshEventsFromUpdate(READ_CALL);
    expect(event).toMatchObject({
      type: "tool.updated",
      callId: "call_00_read",
      kind: "read",
      status: "in_progress",
    });
    expect(event.type === "tool.updated" && event.preview?.path).toBe("hello.txt");
  });

  it("strips the result wrapper and keeps the absolute path it reports", () => {
    const [event] = dshEventsFromUpdate(READ_DONE);
    expect(event).toMatchObject({
      type: "tool.updated",
      callId: "call_00_read",
      status: "completed",
    });
    if (event.type !== "tool.updated") throw new Error("expected a tool update");
    expect(event.detail).toBe("1: blue heron\n\n(End of file - total 1 lines)");
    expect(event.detail).not.toContain("<path>");
    expect(event.preview?.path).toBe("C:\\work\\hello.txt");
  });

  it("classifies writes as edits and shell calls as commands", () => {
    expect(dshEventsFromUpdate(WRITE_CALL)[0]).toMatchObject({ kind: "edit" });
    const [done] = dshEventsFromUpdate(WRITE_DONE);
    expect(done).toMatchObject({ detail: "Created file" });
    const [shell] = dshEventsFromUpdate(BASH_CALL);
    expect(shell).toMatchObject({ kind: "execute" });
    expect(shell.type === "tool.updated" && shell.title).toContain("git status");
  });

  it("leaves non-tool updates and unknown kinds alone", () => {
    expect(normalizeDshUpdate(USAGE)).toBe(USAGE);
    const custom = {
      update: { sessionUpdate: "tool_call", toolCallId: "c", title: "x", kind: "fetch" },
    };
    expect(normalizeDshUpdate(custom)).toMatchObject({ update: { kind: "fetch" } });
  });

  it("unwraps only the dsh result envelope", () => {
    expect(unwrapDshToolText("plain output")).toEqual({ text: "plain output" });
    expect(unwrapDshToolText("<path>/a</path>\n<content>\nx\n</content>")).toEqual({
      path: "/a",
      text: "x",
    });
  });

  it("reports context use and reasoning through the shared parser", () => {
    expect(dshEventsFromUpdate(USAGE)).toEqual([{ type: "context", used: 6964, window: 1000000 }]);
    expect(dshEventsFromUpdate(THOUGHT)).toEqual([
      { type: "reasoning.delta", text: "Let me check." },
    ]);
  });

  it("reads one-shot permission options from an escalation request", () => {
    const request = permissionRequestFromAcp(PERMISSION);
    expect(request.callId).toBe("call_00_write");
    expect(request.optionIds).toEqual(["allow-once", "reject-once"]);
    expect(request.optionKinds).toEqual({
      "allow-once": "allow_once",
      "reject-once": "reject_once",
    });
  });
});

describe("dsh models", () => {
  it("keys route tuples as route/model and round-trips them", () => {
    const value = String.raw`["deepseek-official","deepseek-v4-flash"]`;
    expect(dshModelKey(value)).toBe("deepseek-official/deepseek-v4-flash");
    expect(dshModelKey("plain")).toBe("plain");
    expect(dshModelKey("[not json")).toBe("[not json");
    expect(dshModelValue("deepseek-official/deepseek-v4-flash", [value])).toBe(value);
    expect(dshModelValue("deepseek-official/deepseek-v4-flash")).toBe(value);
    expect(dshModelValue("openrouter/anthropic/claude")).toBe(
      String.raw`["openrouter","anthropic/claude"]`,
    );
    expect(dshModelValue("default")).toBe("default");
  });

  it("builds the catalog with provider groups and the effort control", () => {
    const models = dshModelsFromSession(SESSION_NEW);
    expect(models.map((model) => model.id)).toEqual([
      "dsh:deepseek-official/deepseek-v4-flash",
      "dsh:deepseek-official/deepseek-flash",
    ]);
    expect(models[1]).toMatchObject({
      harness: "dsh",
      name: "DeepSeek-V4.1-Flash",
      nativeId: "deepseek-official/deepseek-flash",
      provider: { id: "deepseek-official", name: "DeepSeek" },
    });
    expect(models[0].settings).toEqual([
      {
        id: "effort",
        label: "Effort",
        kind: "select",
        value: "high",
        options: [
          { value: "off", label: "Off" },
          { value: "low", label: "Low" },
          { value: "high", label: "High" },
          { value: "max", label: "Max" },
        ],
      },
    ]);
    expect(dshModelsFromSession({})).toEqual([]);
  });

  it("reports the session's current selection", () => {
    expect(dshCurrentSelection(SESSION_NEW)).toEqual({
      model: "deepseek-official/deepseek-v4-flash",
      effort: "high",
    });
  });
});

describe("dsh prompts", () => {
  const image: Attachment = {
    id: "1",
    name: "shot.png",
    mimeType: "image/png",
    kind: "image",
    size: 3,
    path: "/tmp/shot.png",
    data: "AAA",
  };
  const doc: Attachment = {
    id: "2",
    name: "spec.pdf",
    mimeType: "application/pdf",
    kind: "file",
    size: 9,
    path: "/tmp/spec.pdf",
  };

  it("sends files as paths, and images inline only when the model takes them", () => {
    expect(dshPromptBlocks("look", [image, doc])).toEqual([
      { type: "text", text: "look" },
      { type: "text", text: 'Attached file (read from disk): "/tmp/shot.png"' },
      { type: "text", text: 'Attached file (read from disk): "/tmp/spec.pdf"' },
    ]);
    const withImages = dshPromptBlocks("look", [image], true);
    expect(withImages[1]).toMatchObject({ type: "image", mimeType: "image/png", data: "AAA" });
  });

  it("reads image support from initialize", () => {
    expect(dshAcceptsImages(INITIALIZE)).toBe(false);
    expect(dshAcceptsImages({ agentCapabilities: { promptCapabilities: { image: true } } })).toBe(
      true,
    );
  });
});

describe("dsh errors and versions", () => {
  const missingKey = new Error(
    String.raw`Internal error: turn failed: llm-deepseek: no API key for provider route "deepseek-official"; store DEEPSEEK_API_KEY through the credentials service (the web Models page writes it), or export DEEPSEEK_API_KEY in the launching environment`,
  );

  it("adds the fix to a missing-key failure without rewriting dsh's message", () => {
    expect(isDshMissingApiKey(missingKey)).toBe(true);
    const error = dshError(missingKey);
    expect(error.message.startsWith(missingKey.message)).toBe(true);
    expect(error.message.endsWith(DSH_API_KEY_HELP)).toBe(true);
    expect(dshError(error).message).toBe(error.message);
    expect(dshError(new Error("boom")).message).toBe("boom");
  });

  it("recognizes a conversation dsh can no longer resume", () => {
    expect(isMissingDshSession(new Error("Invalid params: session is not resumable: 0000"))).toBe(
      true,
    );
    expect(isMissingDshSession(new Error("Invalid params: unknown model option: nope"))).toBe(
      false,
    );
  });

  it("flags versions older than the supported ACP server", () => {
    expect(dshVersionTooOld("0.2.1-rc.3")).toBeNull();
    expect(dshVersionTooOld("0.2.2-rc.2")).toBeNull();
    expect(dshVersionTooOld("0.1.9")).toBe("0.1.9");
    expect(dshVersionTooOld("garbage")).toBeNull();
  });
});

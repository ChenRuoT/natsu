import { describe, expect, it } from "vitest";
import {
  codexApprovalInput,
  mapApprovalRequest,
} from "../providers/codex/codexProtocol";
import {
  acpApprovalRequest,
  acpToolInput,
  approvalRequest,
  MAX_APPROVAL_DETAIL,
} from "./approvalRequest";

describe("what an approval shows away from the desktop", () => {
  it("puts the whole command first and names every other field", () => {
    const command = `echo ${"x".repeat(400)}\nrm -rf build`;
    expect(
      approvalRequest({
        description: "Clean",
        command,
        timeout: 5,
        unused: null,
      }),
    ).toEqual({
      detail: `${command}\ndescription: Clean\ntimeout: 5`,
      complete: true,
    });
  });

  it("says so when it was cut or there is nothing to show", () => {
    const long = approvalRequest({
      command: "x".repeat(MAX_APPROVAL_DETAIL + 1),
    });
    expect(long.complete).toBe(false);
    expect(long.detail.endsWith("…")).toBe(true);
    expect(approvalRequest({})).toEqual({ detail: "", complete: false });
    expect(approvalRequest(undefined)).toEqual({ detail: "", complete: false });
  });

  it("spells out characters that hide what runs", () => {
    expect(
      approvalRequest({ command: "ls \u202egpj.exe\u200b\u001b[8m\r\n\tok" })
        .detail,
    ).toBe("ls \\u202egpj.exe\\u200b\\u001b[8m\n\tok");
  });
});

describe("ACP permission prompts", () => {
  const options = [
    { optionId: "a", kind: "allow_once" },
    { optionId: "r", kind: "reject_once" },
  ];
  it("reads the raw input and the change beside it", () => {
    const request = acpApprovalRequest({
      options,
      toolCall: {
        toolCallId: "1",
        title: "Edit a.ts",
        rawInput: { file_path: "a.ts" },
        content: [
          { type: "diff", path: "a.ts", oldText: "one", newText: "two" },
        ],
      },
    });
    expect(request.complete).toBe(true);
    expect(request.once).toBeUndefined();
    expect(request.detail).toContain("file_path: a.ts");
    expect(request.detail).toContain('"after": "two"');
  });

  it("never treats a label as the request, but takes the streamed input", () => {
    const cites = {
      options,
      toolCall: { toolCallId: "1", title: "Run something" },
    };
    expect(acpApprovalRequest(cites)).toEqual({
      detail: "Run something",
      complete: false,
    });
    expect(
      acpApprovalRequest(
        cites,
        acpToolInput({ rawInput: { command: "make" } }),
      ),
    ).toEqual({
      detail: "make",
      complete: true,
    });
  });

  it("marks an agent that can only allow for good", () => {
    const request = acpApprovalRequest({
      options: [{ optionId: "allow-always", kind: "allow_always" }],
      toolCall: { rawInput: { command: "make" } },
    });
    expect(request.once).toBe(false);
  });
});

describe("Codex approvals", () => {
  it("keeps the command its friendlier title replaces", () => {
    const params = {
      threadId: "t",
      itemId: "i",
      command: "sed -n '1,20p' secrets.txt",
      cwd: "/work",
      reason: "Look",
    };
    const mapped = mapApprovalRequest(
      "item/commandExecution/requestApproval",
      params,
      1,
    );
    expect(mapped?.event.request).toEqual({
      detail: "sed -n '1,20p' secrets.txt\ncwd: /work\nreason: Look",
      complete: true,
    });
  });

  it("needs the announced changes before a file change can be allowed", () => {
    const method = "item/fileChange/requestApproval";
    expect(
      codexApprovalInput(method, { itemId: "i", reason: "Fix" }).complete,
    ).toBe(false);
    const known = codexApprovalInput(method, { itemId: "i" }, [
      { path: "a.ts", diff: "-1\n+2" },
    ]);
    expect(known.complete).toBe(true);
    expect(known.detail).toContain("a.ts");
  });
});

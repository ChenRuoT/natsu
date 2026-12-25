import type { ApprovalRequest } from "../../../features/sessions/model/session";

const asRecord = (value: unknown): Record<string, unknown> | null =>
  value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;

/** What fits on a card and in a frame; a longer request is cut and says so. */
export const MAX_APPROVAL_DETAIL = 16 * 1024;

/**
 * Characters that make text read differently from what runs: controls, bidi
 * overrides and zero-width marks. They are spelled out instead.
 */
const HIDDEN =
  // biome-ignore lint/suspicious/noControlCharactersInRegex: intentionally matches control characters to make hidden characters visible
  /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/g;

function visible(text: string): string {
  return text
    .replace(/\r\n/g, "\n")
    .replace(
      HIDDEN,
      (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, "0")}`,
    );
}

function field(key: string, value: unknown): string {
  const text =
    typeof value === "string" ? value : JSON.stringify(value, null, 2);
  return text.includes("\n") ? `${key}:\n${text}` : `${key}: ${text}`;
}

const present = (value: unknown) =>
  value !== undefined &&
  value !== null &&
  value !== "" &&
  !(Array.isArray(value) && value.length === 0) &&
  !(typeof value === "object" && Object.keys(value as object).length === 0);

/**
 * Everything the agent asked to do, from the provider's own request rather
 * than from the transcript's preview, which is shortened and retitled. The
 * command comes first and bare; every other field follows by name, so nothing
 * that changes what runs is left out. `complete` is false when the provider
 * gave nothing to show or it had to be cut.
 */
export function approvalRequest(
  input: unknown,
  options: { complete?: boolean; once?: boolean } = {},
): ApprovalRequest {
  let detail = "";
  if (typeof input === "string") detail = input;
  else if (Array.isArray(input))
    detail = present(input) ? JSON.stringify(input, null, 2) : "";
  else {
    const rec = asRecord(input) ?? {};
    const parts: string[] = [];
    if (typeof rec.command === "string" && rec.command) parts.push(rec.command);
    for (const [key, value] of Object.entries(rec)) {
      if (!present(value)) continue;
      if (key === "command" && typeof value === "string") continue;
      parts.push(field(key, value));
    }
    detail = parts.join("\n");
  }
  const text = visible(detail);
  const cut = text.length > MAX_APPROVAL_DETAIL;
  return {
    detail: cut ? `${text.slice(0, MAX_APPROVAL_DETAIL)}\n…` : text,
    complete: !cut && text.trim() !== "" && options.complete !== false,
    ...(options.once === false ? { once: false as const } : {}),
  };
}

/** An ACP tool call as `session/request_permission` or an earlier update gave it. */
function toolCallOf(params: unknown): Record<string, unknown> {
  const rec = asRecord(params);
  const subject = asRecord(rec?.subject);
  return (
    asRecord(rec?.toolCall) ??
    asRecord(rec?.tool_call) ??
    asRecord(subject?.toolCall) ??
    subject ??
    {}
  );
}

/** The parts of an ACP tool call that say what it will do. */
export function acpToolInput(tool: unknown): Record<string, unknown> {
  const rec = asRecord(tool) ?? {};
  const raw = rec.rawInput ?? rec.raw_input ?? rec.input;
  const input = asRecord(raw) ?? (present(raw) ? { input: raw } : {});
  const command =
    typeof rec.command === "string" && !present(input.command)
      ? { command: rec.command }
      : {};
  const changes = (Array.isArray(rec.content) ? rec.content : []).flatMap(
    (entry) => {
      const item = asRecord(entry);
      if (item?.type !== "diff") return [];
      return [
        {
          path: item.path,
          before: item.oldText ?? null,
          after: item.newText ?? null,
        },
      ];
    },
  );
  return {
    ...command,
    ...input,
    // Shown even beside a raw input, which may name only the file.
    ...(changes.length ? { changes } : {}),
  };
}

/**
 * The request behind an ACP permission prompt. `streamed` is the input the
 * call was announced with, for agents whose prompt only cites the call.
 * Without either there is only a label, which nobody should approve from.
 */
export function acpApprovalRequest(
  params: unknown,
  streamed?: Record<string, unknown>,
): ApprovalRequest {
  const rec = asRecord(params);
  const tool = toolCallOf(params);
  const asked = acpToolInput(tool);
  const input = present(asked) ? asked : (streamed ?? {});
  const options = (Array.isArray(rec?.options) ? rec.options : [])
    .map(asRecord)
    .filter((option) => option !== null && option !== undefined);
  const once =
    options.length === 0 ||
    options.some((option) => {
      const kind = String(option?.kind ?? "").replace(/-/g, "_");
      if (kind) return kind === "allow_once";
      const id = String(option?.optionId ?? option?.option_id ?? "").replace(
        /-/g,
        "_",
      );
      return id === "allow_once" || id === "allow";
    });
  if (present(input)) return approvalRequest(input, { once });
  const title = typeof tool.title === "string" ? tool.title : "";
  return approvalRequest(title, { complete: false, once });
}

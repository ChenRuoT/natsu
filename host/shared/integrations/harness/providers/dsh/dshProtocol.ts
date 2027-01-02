import {
  attachmentPathText,
  type PromptContentBlock,
  promptBlocks,
} from "../../../../features/sessions/model/attachments";
import type {
  AgentModel,
  ModelSetting,
  ModelSettingChoice,
} from "../../../../features/sessions/model/models";
import type { Attachment } from "../../../../features/sessions/model/session";
import type { HarnessEvent } from "../../core/types";
import {
  asRecord,
  eventsFromAcpUpdate,
  stringField,
} from "../antigravity/antigravityProtocol";

/**
 * Pure parsing for DeepSeek Harness (`dsh --profile acp`). dsh speaks standard
 * ACP, so the shared Antigravity parser does most of the work; this module
 * covers where dsh differs: every tool call is `kind: "other"`, tool results
 * come wrapped in `<path>/<type>/<content>` tags, and model values are JSON
 * route tuples such as `["deepseek-official","deepseek-v4-flash"]`.
 */

/** dsh's built-in tool names mapped to the ACP kinds Natsu renders. */
const TOOL_KINDS = new Map<string, string>([
  ["read", "read"],
  ["read_image", "read"],
  ["write", "edit"],
  ["edit", "edit"],
  ["apply_patch", "edit"],
  ["str_replace_editor", "edit"],
  ["bash", "execute"],
  ["pwsh", "execute"],
  ["grep", "search"],
  ["glob", "search"],
]);

/** The ACP kind for a dsh tool name, or undefined for tools Natsu shows as-is. */
export function dshToolKind(title: string | undefined): string | undefined {
  if (!title) return undefined;
  return TOOL_KINDS.get(title.trim().toLowerCase());
}

const WRAPPED_RESULT =
  /^\s*<path>([\s\S]*?)<\/path>\s*(?:<type>[\s\S]*?<\/type>\s*)?<content>\n?([\s\S]*?)\n?<\/content>\s*$/;

/** Unwrap dsh's `<path>…</path><type>…</type><content>…</content>` tool result. */
export function unwrapDshToolText(text: string): {
  path?: string;
  text: string;
} {
  const match = WRAPPED_RESULT.exec(text);
  if (!match) return { text };
  const path = match[1].trim();
  return { ...(path ? { path } : {}), text: match[2] };
}

/**
 * Rewrite one dsh `session/update` into the shape the shared ACP parser
 * understands: a real tool kind from the tool name, and result text without
 * the tag wrapper. Everything else passes through untouched.
 */
export function normalizeDshUpdate(params: unknown): unknown {
  const rec = asRecord(params);
  const update = asRecord(rec?.update);
  if (!rec || !update) return params;
  const kind = update.sessionUpdate;
  if (kind !== "tool_call" && kind !== "tool_call_update") return params;

  const next: Record<string, unknown> = { ...update };
  const title = stringField(update, "title");
  const mapped = dshToolKind(title);
  if (mapped && (update.kind == null || update.kind === "other")) {
    next.kind = mapped;
  }
  if (Array.isArray(update.content)) {
    let resultPath: string | undefined;
    next.content = update.content.map((item) => {
      const entry = asRecord(item);
      const inner = asRecord(entry?.content);
      if (!entry || inner?.type !== "text" || typeof inner.text !== "string") {
        return item;
      }
      const unwrapped = unwrapDshToolText(inner.text);
      resultPath ??= unwrapped.path;
      return { ...entry, content: { ...inner, text: unwrapped.text } };
    });
    // A result names the file it touched even when the call's input did not
    // reach this update; keep it so previews and file links still resolve.
    if (resultPath && next.locations == null) {
      next.locations = [{ path: resultPath }];
    }
  }
  return { ...rec, update: next };
}

export function dshEventsFromUpdate(params: unknown): HarnessEvent[] {
  return eventsFromAcpUpdate(normalizeDshUpdate(params));
}

/**
 * Prompt content dsh accepts: text always, inline images only when the active
 * model takes them. Everything else travels as a path its own tools can read
 * (`read`, `read_image`), since dsh does not advertise embedded context.
 */
export function dshPromptBlocks(
  text: string,
  attachments: Attachment[] = [],
  images = false,
): PromptContentBlock[] {
  const blocks = promptBlocks(text, attachments);
  // promptBlocks emits the body first (when present), then one block per
  // attachment in order.
  const offset = blocks.length - attachments.length;
  return blocks.map((block, index) => {
    if (block.type === "text") return block;
    if (block.type === "image" && images) return block;
    return {
      type: "text",
      text: attachmentPathText(attachments[index - offset]),
    };
  });
}

/** Whether dsh's `initialize` says the current model takes image prompts. */
export function dshAcceptsImages(initialized: unknown): boolean {
  const capabilities = asRecord(asRecord(initialized)?.agentCapabilities);
  return asRecord(capabilities?.promptCapabilities)?.image === true;
}

/**
 * Natsu-side key for a dsh model value. `["route","model"]` becomes
 * `route/model`, which stays readable in ids and settings; anything else is
 * kept verbatim.
 */
export function dshModelKey(value: string): string {
  const tuple = parseRouteTuple(value);
  return tuple ? `${tuple[0]}/${tuple[1]}` : value;
}

/**
 * The value to send back to dsh for a Natsu model key: the advertised choice
 * it came from when the session lists one, else the route tuple rebuilt from
 * `route/model` (split at the first slash, since model names may contain more).
 */
export function dshModelValue(
  key: string,
  choices: readonly string[] = [],
): string {
  const advertised = choices.find(
    (choice) => choice === key || dshModelKey(choice) === key,
  );
  if (advertised) return advertised;
  const slash = key.indexOf("/");
  if (slash <= 0 || slash === key.length - 1) return key;
  return JSON.stringify([key.slice(0, slash), key.slice(slash + 1)]);
}

function parseRouteTuple(value: string): [string, string] | null {
  if (!value.startsWith("[")) return null;
  try {
    const parsed: unknown = JSON.parse(value);
    if (
      Array.isArray(parsed) &&
      parsed.length === 2 &&
      parsed.every((part) => typeof part === "string" && part.length > 0)
    ) {
      return [parsed[0] as string, parsed[1] as string];
    }
  } catch {
    // Not a tuple; the caller keeps the raw value.
  }
  return null;
}

/**
 * Models and the reasoning-effort control from dsh's `configOptions`, as
 * returned by `session/new`, `session/resume`, and `session/set_config_option`.
 * Grouped options carry the provider route they belong to.
 */
export function dshModelsFromSession(raw: unknown): AgentModel[] {
  const options = configOptionList(raw);
  const model =
    options.find((option) => option.id === "model") ??
    options.find((option) => option.category === "model");
  const settings: ModelSetting[] = [];
  const effort = options.find((option) => option.category === "thought_level");
  const efforts = effort ? flatChoices(effort.options) : [];
  if (effort && efforts.length >= 2) {
    const current = String(effort.currentValue ?? "");
    settings.push({
      id: "effort",
      label: "Effort",
      kind: "select",
      value: efforts.some((choice) => choice.value === current)
        ? current
        : efforts[0].value,
      options: efforts,
    });
  }
  const models: AgentModel[] = [];
  const seen = new Set<string>();
  const push = (
    choice: ModelSettingChoice,
    group?: { id: string; name: string },
  ) => {
    const key = dshModelKey(choice.value);
    if (seen.has(key)) return;
    seen.add(key);
    models.push({
      id: `dsh:${key}`,
      harness: "dsh",
      name: choice.label,
      nativeId: key,
      ...(group ? { provider: group } : {}),
      ...(settings.length > 0 ? { settings } : {}),
    });
  };
  for (const item of Array.isArray(model?.options) ? model.options : []) {
    const rec = asRecord(item);
    if (Array.isArray(rec?.options)) {
      const id = stringField(rec, "group") ?? stringField(rec, "id");
      const name = stringField(rec, "name") ?? id;
      for (const choice of flatChoices(rec.options)) {
        push(choice, id && name ? { id, name } : undefined);
      }
    } else {
      for (const choice of flatChoices([item])) push(choice);
    }
  }
  return models;
}

type RawConfigOption = {
  id?: string;
  category?: string;
  currentValue?: unknown;
  options?: unknown;
};

function configOptionList(raw: unknown): RawConfigOption[] {
  const rec = asRecord(raw);
  const list = Array.isArray(rec?.configOptions)
    ? rec.configOptions
    : Array.isArray(raw)
      ? raw
      : [];
  return list.flatMap((item) => {
    const option = asRecord(item);
    return option ? [option as RawConfigOption] : [];
  });
}

function flatChoices(raw: unknown): ModelSettingChoice[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((item) => {
    const rec = asRecord(item);
    if (Array.isArray(rec?.options)) return flatChoices(rec.options);
    const value = stringField(rec ?? {}, "value");
    return value ? [{ value, label: String(rec?.name ?? value) }] : [];
  });
}

/** `session/resume` for a conversation dsh no longer has. */
export function isMissingDshSession(error: unknown): boolean {
  return (
    error instanceof Error &&
    /\bsession is not resumable\b/i.test(error.message)
  );
}

/** dsh has no DeepSeek key: neither its credential store nor `DEEPSEEK_API_KEY`. */
export function isDshMissingApiKey(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? "");
  return (
    /\bno API key\b/i.test(message) || /\bDEEPSEEK_API_KEY\b/.test(message)
  );
}

export const DSH_API_KEY_HELP =
  "Set DEEPSEEK_API_KEY and restart Natsu, or run `dsh web` and add a key on its Models page.";

/** Keep dsh's own message (raw backend errors are never rewritten) and add the fix. */
export function dshError(error: unknown): Error {
  const detail = (
    error instanceof Error ? error.message : String(error)
  ).trim();
  if (!isDshMissingApiKey(error) || detail.includes(DSH_API_KEY_HELP)) {
    return new Error(detail);
  }
  return new Error(`${detail}\n\n${DSH_API_KEY_HELP}`);
}

// Only a complete turn from the appended v4 log frames counts. Context
// occupancy and time between model calls are not part of these totals.
export async function dshTurnMetrics(rows: AsyncIterable<unknown>) {
  let turn: number | undefined;
  let resolvedModel: string | undefined;
  const metrics = {
    inputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    timedOutputMs: 0,
    timedOutputTokens: 0,
  };
  for await (const value of rows) {
    const row = asRecord(value);
    const data = asRecord(row?.data);
    if (!data) continue;
    if (row?.type === "turn/start") {
      if (turn !== undefined || typeof data.turn !== "number") return;
      turn = data.turn;
    }
    if (turn === undefined || data.turn !== turn) continue;
    if (row?.type === "turn/end") {
      const total =
        metrics.inputTokens +
        metrics.cacheReadTokens +
        metrics.cacheWriteTokens;
      if (!total && !metrics.outputTokens) return;
      return {
        ...metrics,
        resolvedModel,
        ...(total
          ? { cacheHitPercent: (100 * metrics.cacheReadTokens) / total }
          : {}),
      };
    }
    if (row?.type !== "assistant/message" || data.usage == null) continue;
    const model = asRecord(asRecord(data.message)?.source)?.model;
    if (typeof model === "string") resolvedModel = model;
    const usage = asRecord(data.usage);
    for (const key of [
      "inputTokens",
      "outputTokens",
      "cacheReadTokens",
      "cacheWriteTokens",
    ] as const) {
      const n = usage?.[key] ?? (key.startsWith("cache") ? 0 : undefined);
      if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0) return;
      metrics[key] += n;
    }
    if (!Array.isArray(data.stream)) continue;
    const chunks = data.stream.map(asRecord);
    const start = chunks.find(
      (s) => asRecord(s?.chunk)?.type === "block-start",
    )?.time;
    const end = chunks.findLast(
      (s) => asRecord(s?.chunk)?.type === "finish",
    )?.time;
    const output = usage?.outputTokens;
    if (
      typeof output === "number" &&
      output > 0 &&
      typeof start === "number" &&
      typeof end === "number" &&
      end - start >= 250
    ) {
      metrics.timedOutputMs += end - start;
      metrics.timedOutputTokens += output;
    }
  }
}

import { t as tNow } from "../../../i18n/i18n";
import type { MobileUsageLimit } from "../../sessions/model/usageLimit";
import type { UserQuestionPrompt } from "../../sessions/model/userQuestion";
import type { ApprovalPrompt } from "./mobileApproval";
import type { MobileTurn } from "./mobileTranscript";

/** What the phone last received for a watch, to send only what changed since. */
export type WatchBaseline = {
  busy: boolean;
  older: boolean;
  /** The pending question as last sent, as JSON; "null" for none. */
  question: string;
  usageLimit?: string;
  /** The waiting approvals as last sent, as JSON; missing where a node sends none. */
  approvals?: string;
  /** The running turn as last sent; missing where a node does not name it. */
  runId?: string | null;
  order: string[];
  turns: Map<string, MobileTurn>;
};

const turnJsonLengths = new WeakMap<MobileTurn, number>();

function turnJsonLength(turn: MobileTurn): number {
  let length = turnJsonLengths.get(turn);
  if (length === undefined) {
    length = JSON.stringify(turn).length;
    turnJsonLengths.set(turn, length);
  }
  return length;
}

/** Structural equality matching JSON serialization semantics (ignoring undefined object properties). */
function jsonEqual(before: unknown, after: unknown): boolean {
  if (before === after) return true;
  if (
    !before ||
    !after ||
    typeof before !== "object" ||
    typeof after !== "object"
  )
    return false;
  if (Array.isArray(before) || Array.isArray(after)) {
    if (!Array.isArray(before) || !Array.isArray(after)) return false;
    if (before.length !== after.length) return false;
    for (let i = 0; i < before.length; i++)
      if (!jsonEqual(before[i], after[i])) return false;
    return true;
  }
  const old = before as Record<string, unknown>;
  const next = after as Record<string, unknown>;
  for (const key of Object.keys(old)) {
    const value = old[key];
    if (value !== undefined && !jsonEqual(value, next[key])) return false;
  }
  for (const key of Object.keys(next)) {
    if (next[key] !== undefined && old[key] === undefined) return false;
  }
  return true;
}

/** Paths use JSON array indexes; append offsets count UTF-16 code units. */
export type WatchEdit = {
  path: (string | number)[];
  value?: unknown;
  append?: string;
  from?: number;
  remove?: true;
};
export type WatchPatch = { id: string; edits: WatchEdit[] };

function editsBetween(
  before: unknown,
  after: unknown,
  path: WatchEdit["path"] = [],
): WatchEdit[] {
  if (before === after) return [];
  if (
    typeof before === "string" &&
    typeof after === "string" &&
    after.startsWith(before)
  )
    return [{ path, from: before.length, append: after.slice(before.length) }];
  if (Array.isArray(before) && Array.isArray(after)) {
    const edits = after.flatMap((value, i) =>
      editsBetween(before[i], value, [...path, i]),
    );
    for (let i = before.length - 1; i >= after.length; i--)
      edits.push({ path: [...path, i], remove: true });
    return edits;
  }
  if (
    before &&
    after &&
    typeof before === "object" &&
    typeof after === "object" &&
    !Array.isArray(before) &&
    !Array.isArray(after)
  ) {
    const old = before as Record<string, unknown>;
    const next = after as Record<string, unknown>;
    return [
      ...Object.keys(old)
        .filter((key) => old[key] !== undefined && next[key] === undefined)
        .map((key): WatchEdit => ({ path: [...path, key], remove: true })),
      ...Object.entries(next).flatMap(([key, value]) =>
        value === undefined
          ? []
          : editsBetween(old[key], value, [...path, key]),
      ),
    ];
  }
  return [{ path, value: after }];
}

/**
 * The next frame for a watched conversation: every turn's ID in order, plus
 * the turns that changed. While a reply streams that is the one live turn,
 * not the whole transcript. Capable phones opt into field edits and text
 * suffixes instead of retransmitting a growing turn. The pending question
 * comes with the first frame and again whenever it changes, null once it is
 * answered; the waiting approvals go the same way, for a node that can decide
 * them. Null when nothing changed.
 */
export function watchUpdate(
  baseline: WatchBaseline | null,
  conversation: {
    busy: boolean;
    older: boolean;
    turns: MobileTurn[];
    question?: UserQuestionPrompt | null;
    usageLimit?: MobileUsageLimit | null;
    approvals?: ApprovalPrompt[];
    /** The turn that runs, which a Stop names; null between turns. */
    runId?: string | null;
  },
  incremental = false,
): { update: object; baseline: WatchBaseline } | null {
  const usageLimit = JSON.stringify(conversation.usageLimit ?? null);
  const question = JSON.stringify(conversation.question ?? null);
  const approvals =
    conversation.approvals && JSON.stringify(conversation.approvals);
  const order = conversation.turns.map((turn) => turn.id);
  const changed: MobileTurn[] = [];
  const changedIds = new Set<string>();
  const patchCandidates = incremental
    ? new Map<string, WatchEdit[]>()
    : undefined;
  for (const turn of conversation.turns) {
    const previous = baseline?.turns.get(turn.id);
    if (previous === turn) continue;
    if (!previous) {
      changed.push(turn);
      changedIds.add(turn.id);
      continue;
    }
    if (incremental) {
      const edits = editsBetween(previous, turn);
      if (edits.length === 0) continue;
      changed.push(turn);
      changedIds.add(turn.id);
      patchCandidates!.set(turn.id, edits);
    } else if (!jsonEqual(previous, turn)) {
      changed.push(turn);
      changedIds.add(turn.id);
    }
  }
  if (
    baseline &&
    baseline.busy === conversation.busy &&
    baseline.older === conversation.older &&
    baseline.question === question &&
    baseline.usageLimit === usageLimit &&
    baseline.approvals === approvals &&
    baseline.runId === conversation.runId &&
    changed.length === 0 &&
    baseline.order.length === order.length &&
    baseline.order.every((id, index) => id === order[index])
  )
    return null;
  const { busy, older, runId } = conversation;
  const patches: WatchPatch[] = [];
  const replaced = incremental
    ? changed.filter((turn) => {
        const edits = patchCandidates!.get(turn.id);
        if (!edits) return true;
        const patch = { id: turn.id, edits };
        // Small items/replacements are cheaper as a snapshot; long text sends its suffix.
        if (JSON.stringify(patch).length >= turnJsonLength(turn)) return true;
        patches.push(patch);
        return false;
      })
    : changed;
  const turns = new Map<string, MobileTurn>();
  for (const turn of conversation.turns) {
    const previous = baseline?.turns.get(turn.id);
    turns.set(turn.id, previous && !changedIds.has(turn.id) ? previous : turn);
  }
  return {
    update: {
      busy,
      older,
      order,
      turns: replaced,
      ...(patches.length ? { patches } : {}),
      ...(baseline?.usageLimit !== usageLimit
        ? { usageLimit: conversation.usageLimit ?? null }
        : {}),
      ...(baseline?.question !== question
        ? { question: conversation.question ?? null }
        : {}),
      ...(baseline?.approvals !== approvals
        ? { approvals: conversation.approvals }
        : {}),
      ...(baseline?.runId !== runId ? { runId } : {}),
    },
    baseline: {
      busy,
      older,
      question,
      usageLimit,
      approvals,
      runId,
      order,
      turns,
    },
  };
}

/**
 * Where a watch's turns start: at turn `from` while it is still there, so the
 * window only grows as the conversation does; otherwise `tail` from the end.
 * `older` says whether there is history before it for the phone to page in.
 */
export function watchWindow(
  turnIds: string[],
  from: string | null,
  tail: number,
): { start: number; from: string | null; older: boolean } {
  let start = from ? turnIds.indexOf(from) : -1;
  if (start < 0) start = Math.max(0, turnIds.length - tail);
  return { start, from: turnIds[start] ?? null, older: start > 0 };
}

/** Up to `limit` turns just before turn `before`, for paging in history. */
export function turnsBefore(
  turnIds: string[],
  before: string,
  limit: number,
): { start: number; end: number; older: boolean } {
  const end = turnIds.indexOf(before);
  if (end < 0) throw new Error(tNow("mobile.watch.unavailable"));
  const start = Math.max(0, end - limit);
  return { start, end, older: start > 0 };
}

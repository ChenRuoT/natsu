import { useMemo, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import Storage from "expo-sqlite/kv-store";

import { t as tNow } from "@/i18n/i18n";
import { clearChoiceAttempts } from "@/features/sessions/choiceAttempts";
import { errorText, replyLost, UnconfirmedCommandError } from "./linkErrors";
import { makeCommandId, request, type Pairing } from "./nativeLink";

/**
 * Commands whose reply was lost. The computer may have run one, so it is never
 * sent again from here: the phone asks that same computer what became of it,
 * by command ID, until it says. This outlives the workspace screens, which
 * start over when the user switches to another computer, and the app itself:
 * what is kept says which command and where, never what it said.
 */
export type Unsettled = {
  id: string;
  /** Where to show it: see `receiptScope`. */
  scope: string;
  computer: string;
  /** Opaque prompt identity only. Never save the selected answer. */
  prompt?: string;
  /** A missing record cannot disprove delivery after a restart. No payload. */
  delivery?: true;
  state: "checking" | "notReceived" | "unconfirmed";
};
type Status<T> = { state: "done"; result: T } | { state: "running" } | { state: "unknown" };

/** How long to wait before each question; the last repeats. */
const ASK_MS = [1_000, 2_000, 4_000, 10_000];
const RUNNING_MS = 2_000;

const STORAGE_KEY = "natsu.mobile.receipts";
let unsettled: readonly Unsettled[] = [];
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
function replaceAll(next: readonly Unsettled[]) {
  unsettled = next;
  listeners.forEach((listener) => listener());
  void Storage.setItem(STORAGE_KEY, JSON.stringify(next)).catch((reason) =>
    console.warn("Could not save unfinished commands", reason),
  );
}
const put = (id: string, next: Unsettled | null) =>
  replaceAll([...unsettled.filter((entry) => entry.id !== id), ...(next ? [next] : [])]);

/** Two computers may use the same IDs, so a scope names the computer too. */
export const receiptScope = (fingerprint: string, item: string) => `${fingerprint}\n${item}`;
const isAt = (entry: Unsettled, fingerprint: string) =>
  entry.scope.startsWith(receiptScope(fingerprint, ""));

export function useUnsettled(scope: string): Unsettled[] {
  const all = useSyncExternalStore(subscribe, () => unsettled);
  return useMemo(() => all.filter((entry) => entry.scope === scope), [all, scope]);
}
export const dismissUnsettled = (id: string) => put(id, null);

/** A current reply, reset or unpair supersedes any optimism on the phone. */
export function resolveChoices(scope: string, prompt?: string) {
  clearChoiceAttempts(scope, prompt);
  for (const entry of unsettled) {
    if (entry.scope === scope && entry.prompt && (!prompt || entry.prompt === prompt)) {
      open.delete(entry.id);
      put(entry.id, null);
    }
  }
}

/** Command IDs by what was asked of which computer, kept until it answers, so
 *  the user trying again repeats the command rather than making a second one. */
const ids = new Map<string, string>();
export function commandIdFor(signature: string): string {
  let id = ids.get(signature);
  if (!id) {
    if (ids.size >= 128) ids.delete(ids.keys().next().value!);
    id = makeCommandId();
    ids.set(signature, id);
  }
  return id;
}
export const forgetCommandId = (signature: string) => ids.delete(signature);

/** Computers unpaired while a command of theirs was open; asking ends. */
const forgotten = new WeakSet<Pairing["desktop"]>();
const open = new Map<string, Pairing["desktop"]>();
export function abandonReceipts(fingerprint: string) {
  clearChoiceAttempts(fingerprint);
  for (const [id, desktop] of open)
    if (desktop.fingerprint === fingerprint) {
      forgotten.add(desktop);
      open.delete(id);
    }
  if (unsettled.some((entry) => isAt(entry, fingerprint)))
    replaceAll(unsettled.filter((entry) => !isAt(entry, fingerprint)));
}

/** Takes up, as the app starts, what it still had to ask its computers. */
export async function resumeReceipts(pairings: Pairing[]) {
  let kept: unknown;
  try {
    kept = JSON.parse((await Storage.getItem(STORAGE_KEY)) ?? "[]");
  } catch {
    return;
  }
  if (!Array.isArray(kept)) return;
  for (const entry of kept as Unsettled[]) {
    if (typeof entry?.id !== "string" || typeof entry.scope !== "string") continue;
    if (unsettled.some(({ id }) => id === entry.id)) continue;
    const pairing = pairings.find(({ desktop }) => isAt(entry, desktop.fingerprint));
    if (!pairing) continue;
    // Whoever sent it is gone, so its outcome shows only in the list.
    if (entry.state === "checking")
      void settleReceipt(pairing, entry.id, entry.scope, () => false, entry.prompt, entry.delivery).catch(() => {});
    else put(entry.id, entry);
  }
}

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * What became of command `id`, sent to `pairing`'s computer: its result, or an
 * error saying the computer never got it or can't tell. Waits for as long as
 * the computer stays away. `attached` says whether the caller still shows
 * errors; when it doesn't, a bad outcome stays in the list for its scope.
 */
export async function settleReceipt<T>(
  pairing: Pairing,
  id: string,
  scope: string,
  attached: () => boolean,
  prompt?: string,
  delivery = false,
): Promise<T> {
  const { desktop } = pairing;
  const entry: Unsettled = {
    id, scope, computer: desktop.name, state: "checking", ...(prompt && { prompt }),
    ...(delivery && { delivery: true }),
  };
  const ensureCurrent = () => {
    if (forgotten.has(desktop) || open.get(id) !== desktop)
      throw new UnconfirmedCommandError(tNow("workspace.receipts.unconfirmed", { name: desktop.name }));
  };
  const end = (state: "notReceived" | "unconfirmed", message: string): never => {
    open.delete(id);
    put(id, attached() && !((prompt || delivery) && state === "unconfirmed") ? null : { ...entry, state });
    if (state === "unconfirmed") throw new UnconfirmedCommandError(message, id);
    throw new Error(message);
  };
  open.set(id, desktop);
  put(id, entry);
  for (let tries = 0, wait = ASK_MS[0]; ; ) {
    await pause(wait);
    ensureCurrent();
    if (AppState.currentState !== "active") continue;
    let status: Status<T>;
    try {
      status = await request<Status<T>>(pairing, "command.status", { commandId: id });
    } catch (reason) {
      ensureCurrent();
      if (replyLost(reason)) {
        wait = ASK_MS[Math.min(++tries, ASK_MS.length - 1)];
        continue;
      }
      // An older computer has no such question, and no other refusal tells.
      console.warn("Could not ask about a command", errorText(reason));
      return end("unconfirmed", tNow("workspace.receipts.unconfirmed", { name: desktop.name }));
    }
    ensureCurrent();
    if (status?.state === "done") {
      open.delete(id);
      put(id, null);
      return status.result;
    }
    if (status?.state === "running") wait = RUNNING_MS;
    // A restarted desktop may have forgotten a successful command. A
    // one-shot prompt must wait for its authoritative transcript in that case.
    else if (status?.state === "unknown" && !prompt && !delivery)
      return end("notReceived", tNow("workspace.receipts.notReceived", { name: desktop.name }));
    else return end("unconfirmed", tNow("workspace.receipts.unconfirmed", { name: desktop.name }));
  }
}

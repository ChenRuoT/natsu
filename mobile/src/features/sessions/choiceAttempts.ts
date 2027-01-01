import { useSyncExternalStore } from "react";

import { errorText, UnconfirmedCommandError } from "@/features/connection/linkErrors";

type Attempt =
  | { state: "sending" }
  | { state: "confirmed"; index: number }
  | { state: "unconfirmed" }
  | { state: "failed"; error: string };

// A virtualized card may unmount while the command is in flight. Its lock
// belongs to one computer, conversation and prompt, never to an option label.
const attempts = new Map<string, Attempt>();
const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
function notify() {
  listeners.forEach((listener) => listener());
}

export const choiceKey = (scope: string, prompt: string) => `${scope}\n${prompt}`;
export function useChoiceAttempt(key: string) {
  return useSyncExternalStore(subscribe, () => attempts.get(key));
}

export function clearChoiceAttempts(scope: string, prompt?: string) {
  let changed = false;
  for (const key of attempts.keys()) {
    if (prompt ? key === choiceKey(scope, prompt) : key.startsWith(`${scope}\n`)) {
      attempts.delete(key);
      changed = true;
    }
  }
  if (changed) notify();
}

export async function submitChoice(key: string, index: number, send: () => Promise<void>) {
  const previous = attempts.get(key);
  if (previous && previous.state !== "failed") return;
  const attempt: Attempt = { state: "sending" };
  attempts.set(key, attempt);
  notify();
  let result: Attempt;
  try {
    await send();
    result = { state: "confirmed", index };
  } catch (reason) {
    result = reason instanceof UnconfirmedCommandError
      ? { state: "unconfirmed" }
      : { state: "failed", error: errorText(reason) };
  }
  if (attempts.get(key) !== attempt) return;
  attempts.set(key, result);
  // The transcript replaces acknowledged choices. Bound any abandoned
  // transient errors, without evicting pending or ambiguous commands.
  if (attempts.size > 64) {
    for (const [id, item] of attempts) {
      if (item.state === "failed" && id !== key) attempts.delete(id);
      if (attempts.size <= 64) break;
    }
  }
  notify();
}

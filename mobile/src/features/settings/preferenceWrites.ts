import Storage from "expo-sqlite/kv-store";
import { useSyncExternalStore } from "react";

import type { Desktop } from "@/features/connection/nativeLink";
import type { MessageKey } from "@/i18n/i18n";

type Preference = {
  label: MessageKey;
  /** Missing for preferences that follow the phone. */
  owner?: Pick<Desktop, "fingerprint" | "deviceId">;
  onFailure?: (retry: () => void) => void;
};
export type PreferenceWrite = {
  key: string;
  label: MessageKey;
  owner?: Preference["owner"];
  failed: boolean;
  retry: () => void;
};

// The in-memory selection takes effect immediately. Keep only the most recent
// pending value per key, and serialize disk writes even across screen changes.
const pending = new Map<string, PreferenceWrite>();
const writing = new Map<string, Promise<void>>();
const listeners = new Set<() => void>();
let snapshot: readonly PreferenceWrite[] = [];
const publish = () => {
  snapshot = Array.from(pending.values());
  listeners.forEach(listener => listener());
};
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
export function usePreferenceWrites() {
  return useSyncExternalStore(subscribe, () => snapshot);
}

export function persistPreference(key: string, value: string, preference: Preference) {
  const retry = () => {
    const current = pending.get(key);
    if (current?.failed && current.retry === retry) persistPreference(key, value, preference);
  };
  const entry: PreferenceWrite = { key, label: preference.label, owner: preference.owner, failed: false, retry };
  pending.set(key, entry);
  const save = async () => {
    if (pending.get(key) !== entry) return;
    try {
      await Storage.setItem(key, value);
    } catch {
      if (pending.get(key) !== entry) return;
      pending.set(key, { ...entry, failed: true });
      publish();
      preference.onFailure?.(retry);
      return;
    }
    if (pending.get(key) !== entry) return;
    pending.delete(key);
    publish();
  };
  const previous = writing.get(key);
  const result = previous ? previous.then(save) : save();
  writing.set(key, result);
  void result.then(() => {
    if (writing.get(key) === result) writing.delete(key);
  });
  publish();
}

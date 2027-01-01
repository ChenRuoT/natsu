import Storage from "expo-sqlite/kv-store";
import { persistPreference } from "./preferenceWrites";
import { useSyncExternalStore } from "react";

import type { MessageKey } from "@/i18n/i18n";

/**
 * What this phone is notified of: the desktop's agent categories
 * (NOTIFICATION_CATEGORIES in notificationPreferences.ts), and what Monos
 * say, each on until turned off.
 */
export const NOTIFICATION_CATEGORIES = [
  {
    id: "agentApproval",
    labelKey: "app.notifications.approvals" as const satisfies MessageKey,
  },
  {
    id: "agentQuestion",
    labelKey: "app.notifications.questions" as const satisfies MessageKey,
  },
  {
    id: "agentFinished",
    labelKey: "app.notifications.agentFinished" as const satisfies MessageKey,
  },
  {
    id: "monoMessages",
    labelKey: "app.notifications.monoMessages" as const satisfies MessageKey,
  },
] as const;

export type NotificationCategory =
  (typeof NOTIFICATION_CATEGORIES)[number]["id"];

const STORAGE_KEY = "notifications.disabled";

/** Approvals and questions were one category in earlier versions. */
const LEGACY_INPUT = "agentInput";
const isInput = (id: NotificationCategory) =>
  id === "agentApproval" || id === "agentQuestion";

function load(): readonly NotificationCategory[] {
  try {
    const parsed: unknown = JSON.parse(
      Storage.getItemSync(STORAGE_KEY) ?? "[]",
    );
    if (!Array.isArray(parsed)) return [];
    return NOTIFICATION_CATEGORIES.map(({ id }) => id).filter(
      (id) => parsed.includes(id) || (isInput(id) && parsed.includes(LEGACY_INPUT)),
    );
  } catch {
    return [];
  }
}

// Held here, so every screen showing them sees a change made on another.
let disabled: readonly NotificationCategory[] | null = null;
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/** The categories a computer is asked not to send. One that still knows them
 *  as a single category is told so only when both are off. */
export function disabledForPush(
  enabled: (category: NotificationCategory) => boolean,
): string[] {
  const off: string[] = NOTIFICATION_CATEGORIES.map(({ id }) => id).filter((id) => !enabled(id));
  return off.includes("agentApproval") && off.includes("agentQuestion")
    ? [...off, LEGACY_INPUT]
    : off;
}

/** Whether each category is on, and a setter that saves one. */
export function useNotificationPreferences() {
  const off = useSyncExternalStore(subscribe, () => (disabled ??= load()));
  const enabled = (category: NotificationCategory) => !off.includes(category);
  const setEnabled = (category: NotificationCategory, on: boolean) => {
    const others = (disabled ?? off).filter(id => id !== category);
    disabled = on ? others : [...others, category];
    persistPreference(STORAGE_KEY, JSON.stringify(disabled), { label: "app.settingsIndex.notificationsHeading" });
    listeners.forEach((listener) => listener());
  };
  return { enabled, setEnabled };
}

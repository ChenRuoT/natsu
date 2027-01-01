import Storage from "expo-sqlite/kv-store";
import type { Desktop } from "@/features/connection/nativeLink";

// A device ID names the phone on one computer. It cannot identify that
// computer, which also owns the provider accounts and permission defaults.
export const modelKey = (owner: string, device: string) => `defaultModel.v2:${JSON.stringify([owner, device])}`;
const MIGRATED = "defaultModel.v2.migrated";

/** Only the saved pairings at upgrade can inherit a legacy record. A new
 * pairing must never claim a forgotten computer's permissions. */
export function migrateModelDefaults(desktops: Pick<Desktop, "fingerprint" | "deviceId">[]) {
  try {
    if (Storage.getItemSync(MIGRATED)) return;
    for (const { fingerprint, deviceId } of desktops) {
      if (!fingerprint || !deviceId || desktops.some(item => item.deviceId === deviceId && item.fingerprint !== fingerprint)) continue;
      const legacy = Storage.getItemSync(`defaultModel:${deviceId}`);
      const key = modelKey(fingerprint, deviceId);
      if (legacy && !Storage.getItemSync(key)) Storage.setItemSync(key, legacy);
    }
    Storage.setItemSync(MIGRATED, "1");
  } catch {
    // Storage failure must not block pairing or overwrite a new choice.
    // Retry the idempotent copy at the next launch.
  }
}

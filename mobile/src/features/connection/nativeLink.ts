import { requireOptionalNativeModule } from "expo";
import { Platform } from "react-native";

import { t as tNow } from "@/i18n/i18n";
import { errorText, LinkError } from "./linkErrors";

type PickedDocument = { name: string | null; mimeType: string | null; data: string | null };
export type KeyboardWindow = {
  visible: boolean; bottom: number; width: number; height: number;
  target: number; composer: boolean;
};
type NativeLink = {
  hasTextSelection?(timestamp: number): boolean;
  keyboardWindow?(composerId: string): Promise<KeyboardWindow | null>;
  shouldExplainNotificationPermission?(): Promise<boolean>;
  readPickedDocument?(uri: string, limit: number): Promise<PickedDocument>;
  execute(input: string): Promise<string>;
  hideScrollEdgeEffects?(testID: string): Promise<boolean>;
  nativeTranscriptVersion?: number;
  typingPostureVersion?: number;
};
const module = requireOptionalNativeModule<NativeLink>("NatsuLink");
export const hasTextSelection = Platform.OS === "android" && module?.hasTextSelection
  ? (timestamp: number) => module.hasTextSelection!(timestamp)
  : undefined;
// Retain controller-only behavior with an older development client.
export const keyboardWindow = Platform.OS === "android" && module?.keyboardWindow
  ? (composerId: string) => module.keyboardWindow!(composerId)
  : undefined;
// Older development builds and Android retain the existing transcript.
export const hasNativeTranscript =
  Platform.OS === "ios" && module?.nativeTranscriptVersion === 1;

export const hasTypingPosture =
  Platform.OS === "ios" && module?.typingPostureVersion === 1;

/** Older native builds only have Expo's permission status. */
export async function shouldExplainNotificationPermission() {
  return (await module?.shouldExplainNotificationPermission?.()) === true;
}

/** Only Android picker grants need the document provider. Older clients
 * and local file URLs can still use the Expo File implementation. */
export function readPickedDocument(uri: string, limit: number) {
  if (Platform.OS === "android" && uri.startsWith("content://"))
    return module?.readPickedDocument?.(uri, limit);
}

export type Identity = { certificate: string; privateKey: string };
export type Address = { host: string; port: number };
export type Desktop = {
  name: string;
  fingerprint: string;
  addresses: Address[];
  deviceId: string;
};
export type Pairing = { desktop: Desktop; identity: Identity };

export async function nativeCall<T>(input: object): Promise<T> {
  if (!module)
    throw new Error(tNow("workspace.nativeLink.rebuild"));
  let response: { ok?: boolean; result?: unknown; error?: string };
  try {
    response = JSON.parse(await module.execute(JSON.stringify(input)));
  } catch (reason) {
    throw new LinkError(errorText(reason), true);
  }
  if (!response.ok)
    throw new LinkError(response.error ?? tNow("workspace.nativeLink.failed"));
  return response.result as T;
}
export function request<T>(
  pairing: Pairing,
  method: string,
  params: object = {},
  id = makeCommandId(),
): Promise<T> {
  return nativeCall({
    operation: "exchange",
    identity: pairing.identity,
    pin: pairing.desktop.fingerprint,
    addresses: pairing.desktop.addresses,
    request: { version: 1, id, method, params },
  });
}
/**
 * Opens a watch: the desktop keeps the request's stream open and writes each
 * change to it. Pull them with `nextUpdates`; `closeWatch` stops it.
 */
export async function openWatch(
  pairing: Pairing,
  method: string,
  params: object,
): Promise<number> {
  const { watchId } = await nativeCall<{ watchId: number }>({
    operation: "watch",
    identity: pairing.identity,
    pin: pairing.desktop.fingerprint,
    addresses: pairing.desktop.addresses,
    request: { version: 1, id: makeCommandId(), method, params },
  });
  return watchId;
}
/** The updates that arrived, waiting up to `timeoutMs` for the first; throws once the watch ended. */
export async function nextUpdates<T>(
  watchId: number,
  timeoutMs: number,
): Promise<T[]> {
  const { updates } = await nativeCall<{ updates: T[] }>({
    operation: "next",
    watchId,
    timeoutMs,
  });
  return updates;
}
export function closeWatch(watchId: number) {
  return nativeCall({ operation: "unwatch", watchId }).catch(() => {});
}
export function makeCommandId() {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
}
export { parseInvitation } from "./invitation";

/**
 * Turns off iOS's scroll edge effects on the scroll view tagged `testID`, so
 * only the screen's own gradual blur shows under its header (see
 * ScrollEdgeEffects). Call once the scroll view is laid out.
 */
export function hideScrollEdgeEffects(testID: string) {
  void module?.hideScrollEdgeEffects?.(testID);
}

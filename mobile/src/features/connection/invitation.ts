import { t as tNow } from "@/i18n/i18n";
import type { Desktop, Identity } from "./nativeLink";
export type Invitation = Omit<Desktop, "deviceId"> & {
  version: number;
  expires: number;
  identity: Identity;
};
export function parseInvitation(text: string): Invitation {
  if (text.length > 12_000) throw new Error(tNow("workspace.invitation.tooLarge"));
  let url: URL;
  try {
    url = new URL(text.trim());
  } catch {
    throw new Error(tNow("workspace.invitation.invalid"));
  }
  if (url.protocol !== "natsu:" || url.hostname !== "pair")
    throw new Error(tNow("workspace.invitation.scanHint"));
  const code = url.searchParams.get("i");
  if (!code || !/^[A-Za-z0-9_-]+$/.test(code))
    throw new Error(tNow("workspace.invitation.invalid"));
  let invitation: Invitation;
  try {
    const base64 = code.replaceAll("-", "+").replaceAll("_", "/");
    const bytes = atob(base64.padEnd(Math.ceil(base64.length / 4) * 4, "="));
    invitation = JSON.parse(
      decodeURIComponent(
        Array.from(
          bytes,
          (byte) => `%${byte.charCodeAt(0).toString(16).padStart(2, "0")}`,
        ).join(""),
      ),
    ) as Invitation;
  } catch {
    // Platform decoder errors can echo part of a one-use invitation.
    throw new Error(tNow("workspace.invitation.invalid"));
  }
  if (
    !invitation || invitation.version !== 1 ||
    typeof invitation.fingerprint !== "string" ||
    !/^[a-f0-9]{64}$/.test(invitation.fingerprint) ||
    !Array.isArray(invitation.addresses) ||
    invitation.addresses.length < 1 ||
    invitation.addresses.length > 16 ||
    !invitation.addresses.every(
      (address) =>
        typeof address?.host === "string" &&
        address.host.length > 0 &&
        address.host.length <= 253 &&
        Number.isInteger(address.port) &&
        address.port > 0 &&
        address.port <= 65535,
    ) ||
    typeof invitation.identity?.certificate !== "string" ||
    typeof invitation.identity?.privateKey !== "string" ||
    typeof invitation.expires !== "number"
  )
    throw new Error(tNow("workspace.invitation.invalid"));
  if (invitation.expires <= Date.now() / 1000)
    throw new Error(tNow("workspace.invitation.expired"));
  return invitation;
}

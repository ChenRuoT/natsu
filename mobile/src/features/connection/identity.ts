import * as SecureStore from "expo-secure-store";
import { nativeCall, type Identity } from "./nativeLink";

const IDENTITY = "natsu.mobile.identity";
/** Where a replacement goes, so the identity it replaces is never overwritten. */
const REISSUED_IDENTITY = "natsu.mobile.identity.p256";

/** This installation's identity, which every paired computer knows it by. */
export async function storedIdentity(): Promise<Identity | null> {
  const saved =
    (await SecureStore.getItemAsync(REISSUED_IDENTITY)) ??
    (await SecureStore.getItemAsync(IDENTITY));
  return saved === null ? null : (JSON.parse(saved) as Identity);
}

/**
 * The identity to pair with, and its proof for the invitation with this
 * fingerprint. A native library built with rcgen 0.14.12 made P-384 keys, which
 * cannot sign the P-256 proof, so a phone that saved one failed every pairing.
 * Only such a key is replaced: it never completed a pairing, so no paired
 * computer knows the phone by it. A new identity is saved once it has signed.
 */
export async function proveIdentity(
  invitation: string,
): Promise<{ identity: Identity; proof: string }> {
  const saved = await storedIdentity();
  const reissue =
    saved !== null &&
    (await nativeCall<boolean>({ operation: "needsReissue", identity: saved }));
  const identity =
    saved && !reissue
      ? saved
      : await nativeCall<Identity>({ operation: "identity" });
  const proof = await nativeCall<string>({
    operation: "proof",
    identity,
    invitation,
  });
  if (identity !== saved)
    await SecureStore.setItemAsync(
      reissue ? REISSUED_IDENTITY : IDENTITY,
      JSON.stringify(identity),
      { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY },
    );
  return { identity, proof };
}

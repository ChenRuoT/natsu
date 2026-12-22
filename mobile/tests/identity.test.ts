import { beforeEach, expect, it, vi } from "vitest";

const app = vi.hoisted(() => ({
  store: new Map<string, string>(),
  nativeCall: vi.fn(),
}));
vi.mock("expo-secure-store", () => ({
  WHEN_UNLOCKED_THIS_DEVICE_ONLY: 1,
  getItemAsync: async (key: string) => app.store.get(key) ?? null,
  setItemAsync: async (key: string, value: string) => void app.store.set(key, value),
}));
vi.mock("@/features/connection/nativeLink", () => ({ nativeCall: app.nativeCall }));

import { proveIdentity, storedIdentity } from "@/features/connection/identity";

const LEGACY = "natsu.mobile.identity";
const REISSUED = "natsu.mobile.identity.p256";
const p256 = { certificate: "p256", privateKey: "p256" };
const p384 = { certificate: "p384", privateKey: "p384" };
const fresh = { certificate: "fresh", privateKey: "fresh" };
type Call = { operation: string; identity?: { certificate: string }; invitation?: string };

beforeEach(() => {
  app.store.clear();
  // As crates/mobile-link answers: a P-384 key cannot sign the proof.
  app.nativeCall.mockReset().mockImplementation(async (call: Call) => {
    if (call.operation === "identity") return fresh;
    const curve = call.identity!.certificate;
    if (curve === "corrupt") throw new Error("Invalid device identity");
    if (call.operation === "needsReissue") return curve === "p384";
    if (curve === "p384") throw new Error("Invalid device identity");
    return `${curve}:${call.invitation}`;
  });
});

it("makes and saves an identity on a new phone", async () => {
  expect(await storedIdentity()).toBeNull();
  expect(await proveIdentity("join")).toEqual({ identity: fresh, proof: "fresh:join" });
  expect(app.store.get(LEGACY)).toBe(JSON.stringify(fresh));
  expect(await storedIdentity()).toEqual(fresh);
});

it("keeps a working identity, so computers already paired still know the phone", async () => {
  app.store.set(LEGACY, JSON.stringify(p256));
  expect((await proveIdentity("second-computer")).identity).toEqual(p256);
  expect([...app.store]).toEqual([[LEGACY, JSON.stringify(p256)]]);
});

it("recovers a phone stuck with a P-384 identity, once", async () => {
  app.store.set(LEGACY, JSON.stringify(p384));
  expect((await proveIdentity("first")).proof).toBe("fresh:first");
  expect(app.store.get(LEGACY)).toBe(JSON.stringify(p384));
  expect(app.store.get(REISSUED)).toBe(JSON.stringify(fresh));
  app.nativeCall.mockClear();
  expect((await proveIdentity("second")).identity).toEqual(fresh);
  expect(app.nativeCall).not.toHaveBeenCalledWith({ operation: "identity" });
});

it("reports an unreadable identity instead of replacing it", async () => {
  const corrupt = JSON.stringify({ certificate: "corrupt", privateKey: "" });
  app.store.set(LEGACY, corrupt);
  await expect(proveIdentity("join")).rejects.toThrow("Invalid device identity");
  expect([...app.store]).toEqual([[LEGACY, corrupt]]);
});

it("saves nothing when the new identity could not sign", async () => {
  app.nativeCall.mockImplementation(async (call: Call) => {
    if (call.operation === "identity") return fresh;
    throw new Error("Invalid device identity");
  });
  await expect(proveIdentity("join")).rejects.toThrow();
  expect(app.store.size).toBe(0);
});

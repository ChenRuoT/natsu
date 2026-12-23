import { afterEach, expect, it, vi } from "vitest";

import { explainFailure, isTailscale } from "@/features/connection/diagnosis";
import { LinkError, linkProblem, replyLost } from "@/features/connection/linkErrors";
import { translate } from "@/i18n/i18n";

const native = vi.hoisted(() => ({ execute: vi.fn() }));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => native }));
vi.mock("react-native", () => ({ Platform: { OS: "android" } }));
afterEach(() => vi.clearAllMocks());

// The texts crates/mobile-link and quinn give for a request with no answer.
const LOST = [
  "Cannot reach your desktop. Check that Natsu is running and its remote address is reachable.",
  "Desktop request timed out",
  "Desktop did not answer",
  "Host is unavailable",
  "connection lost",
  "early eof",
  "timed out",
  "closed by peer: Device revoked (code 1)",
  "aborted by peer: the cryptographic handshake failed: error 42: certificate revoked",
  "stream finished early (0 bytes read)",
];
const REFUSED = [
  "This question was already answered",
  "Device revoked or not paired",
  "Unsupported mobile operation",
  "Desktop is busy; try again",
  "The operation timed out on the provider",
  "constructor",
];

it.each(LOST)("knows no answer came: %s", (text) => expect(replyLost(new Error(text))).toBe(true));
it.each(REFUSED)("takes an answer as one: %s", (text) => expect(replyLost(new Error(text))).toBe(false));

it("doubts a request whose native call itself broke", async () => {
  const { nativeCall } = await import("@/features/connection/nativeLink");
  native.execute.mockRejectedValueOnce(new Error("Module went away"));
  const crash = await nativeCall({}).catch((reason) => reason);
  expect(crash).toBeInstanceOf(LinkError);
  expect(replyLost(crash)).toBe(true);
  native.execute.mockResolvedValueOnce(JSON.stringify({ ok: false, error: "No such session" }));
  expect(replyLost(await nativeCall({}).catch((reason) => reason))).toBe(false);
});

const lan = { name: "Tower", addresses: [{ host: "192.168.1.5", port: 38416 }, { host: "fe80::1", port: 1 }] };
const tailnet = { name: "Tower", addresses: [{ host: "100.101.1.2", port: 38416 }, { host: "tower.tail1.ts.net", port: 38416 }] };

it("lists the addresses tried, and points at Tailscale only when all are on it", () => {
  expect(explainFailure(new Error(LOST[0]), lan)).toContain("192.168.1.5:38416, [fe80::1]:1");
  expect(explainFailure(new Error(LOST[0]), lan)).not.toContain("Tailscale");
  expect(explainFailure(new Error(LOST[0]), tailnet)).toContain("Tailscale is connected on this phone and on Tower");
  const mixed = { ...lan, addresses: [...lan.addresses, ...tailnet.addresses] };
  expect(explainFailure(new Error(LOST[0]), mixed)).not.toContain("These are Tailscale");
});

it.each([
  ["100.64.0.1", true], ["100.127.255.1", true], ["100.63.0.1", false], ["100.128.0.1", false],
  ["fd7a:115c:a1e0::1", true], ["fd00::1", false], ["box.tail1.ts.net", true], ["100.example.com", false],
])("tells whether %s is on a tailnet", (host, expected) => expect(isTailscale({ host })).toBe(expected));

it.each([
  ["Mobile access disabled", "phone access is turned off"],
  ["Device revoked or not paired", "no longer paired with Tower"],
  ["closed by peer: Device revoked (code 1)", "no longer paired with Tower"],
  ["Update Natsu on both devices", "different versions"],
  ["Desktop request timed out", "didn't answer in time"],
  ["Host is unavailable", "host service there didn't answer"],
  // Not proof of anything more, so it only says what may have happened.
  ["connection lost", "may have been removed"],
])("explains %s", (text, expected) => expect(explainFailure(new Error(text), lan)).toContain(expected));

it("blames the pairing link, not the pairing, while pairing", () => {
  expect(explainFailure(new Error("connection lost"), lan, true)).toContain("pairing link may have been used");
  expect(explainFailure(new Error("Invitation expired"), lan, true)).toBe("Invitation expired");
});

it("has every reason in Chinese", () => {
  for (const key of ["unreachable", "unreachableTailscale", "dropped", "disabled"] as const)
    expect(translate("zh-CN", `workspace.diagnosis.${key}`, { name: "Tower", addresses: "a" })).toMatch(/[一-鿿]/);
  expect(linkProblem("connection lost")).toBe("dropped");
});

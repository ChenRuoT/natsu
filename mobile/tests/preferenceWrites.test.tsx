import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { useDefaultModels } from "@/features/settings/defaultModel";
import type { useNotificationPreferences } from "@/features/settings/notifications";
import type { useMonoOnlyLayout } from "@/features/settings/monoOnly";

const phone = vi.hoisted(() => ({
  disk: new Map<string, string>(),
  write: vi.fn<(key: string, value: string) => Promise<void>>(),
  alert: vi.fn(),
  pairing: { desktop: { fingerprint: "a", deviceId: "phone" } },
}));
vi.mock("expo-sqlite/kv-store", () => ({ default: {
  getItemSync: (key: string) => phone.disk.get(key) ?? null,
  setItemSync: (key: string, value: string) => { phone.disk.set(key, value); },
  setItem: phone.write,
} }));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ pairing: phone.pairing, isCurrent: (target: unknown) => phone.pairing === target }),
  useConnectionState: () => ({ pairing: phone.pairing }),
  useConnectionActions: () => ({ isCurrent: (target: unknown) => phone.pairing === target }),
}));
vi.mock("@/ui/theme", () => ({ themedStyles: () => () => ({}) }));
vi.mock("react-native", () => ({
  Text: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Alert: { alert: phone.alert },
  Pressable: ({ onPress, children }: { onPress: () => void; children: ReactNode }) =>
    <button onClick={onPress}>{children}</button>,
}));

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let model: ReturnType<typeof useDefaultModels>;
let alerts: ReturnType<typeof useNotificationPreferences>;
let layout: ReturnType<typeof useMonoOnlyLayout>;
let render: () => Promise<void>;
const pick = (name: string) => ({ name, pick: { harness: "codex" as const, model: name, modelSettings: {} } });
const chooseComputer = async (fingerprint: string) => {
  phone.pairing = { desktop: { fingerprint, deviceId: "phone" } };
  await render();
};
const start = async () => {
  vi.resetModules();
  const { useDefaultModels } = await import("@/features/settings/defaultModel");
  const { useNotificationPreferences } = await import("@/features/settings/notifications");
  const { useMonoOnlyLayout } = await import("@/features/settings/monoOnly");
  const { PreferenceStatus } = await import("@/features/settings/PreferenceStatus");
  function Probe() {
    model = useDefaultModels();
    alerts = useNotificationPreferences();
    layout = useMonoOnlyLayout();
    return <PreferenceStatus />;
  }
  container = document.createElement("div");
  root = createRoot(container);
  render = async () => { await act(async () => root.render(<Probe />)); };
  await render();
};
beforeEach(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  phone.disk.clear();
  phone.write.mockReset().mockImplementation(async (key, value) => { phone.disk.set(key, value); });
  phone.alert.mockReset();
  phone.pairing = { desktop: { fingerprint: "a", deviceId: "phone" } };
  await start();
});
afterEach(() => { act(() => root.unmount()); vi.useRealTimers(); });

it("serializes a delayed A → B → A, preserves a permission changed in the same render, and survives restart", async () => {
  let finish!: () => void;
  phone.write.mockImplementationOnce((key, value) => new Promise(done => {
    finish = () => { phone.disk.set(key, value); done(); };
  }));
  await act(async () => {
    model.setModel(pick("A"));
    model.setRuntimeMode("supervised");
    model.setModel(pick("B"));
    model.setModel(pick("A"));
  });
  expect(phone.write).toHaveBeenCalledOnce();
  expect(model.defaults.models.codex?.name).toBe("A");
  expect(model.defaults.runtimeMode).toBe("supervised");
  await act(async () => finish());
  expect(phone.write).toHaveBeenCalledTimes(2);
  act(() => root.unmount());
  await start();
  expect(model.defaults.models.codex?.name).toBe("A");
  expect(model.defaults.runtimeMode).toBe("supervised");
});

it("shows a pending then failed write only on its computer, and retries the current selection", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let fail!: () => void;
  phone.write.mockReturnValueOnce(new Promise((_, reject) => { fail = () => reject(new Error("out of space")); }));
  await act(async () => model.setModel(pick("Custom")));
  act(() => vi.advanceTimersByTime(420));
  expect(container.textContent).toContain("Saving");
  await act(async () => fail());
  expect(model.defaults.models.codex?.name).toBe("Custom");
  expect(container.textContent).toContain("Restarting may restore");
  const stale = model;
  phone.pairing = { desktop: { fingerprint: "a", deviceId: "new phone" } };
  await render();
  expect(container.textContent).toBe("");
  expect(model.defaults.models.codex).toBeUndefined();
  await chooseComputer("b");
  expect(container.textContent).toBe("");
  expect(model.defaults.models.codex).toBeUndefined();
  await act(async () => { stale.setRuntimeMode("full-access"); model.setRuntimeMode("auto"); });
  expect(model.defaults.runtimeMode).toBe("auto");
  await chooseComputer("a");
  expect(model.defaults.runtimeMode).toBeNull();
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("");
  expect(phone.write).toHaveBeenCalledTimes(3);
  expect(phone.write.mock.calls[2]).toEqual(phone.write.mock.calls[0]);
  act(() => root.unmount());
  await start();
  expect(model.defaults.models.codex?.name).toBe("Custom");
  await chooseComputer("b");
  expect(model.defaults.models.codex).toBeUndefined();
  expect(model.defaults.runtimeMode).toBe("auto");
});

it("ignores an earlier failure when a newer choice is already waiting", async () => {
  let fail!: () => void;
  phone.write.mockReturnValueOnce(new Promise((_, reject) => { fail = () => reject(new Error("old write")); }));
  await act(async () => { model.setModel(pick("one")); model.setModel(pick("two")); fail(); });
  expect(container.textContent).toBe("");
  expect(model.defaults.models.codex?.name).toBe("two");
  expect(JSON.parse([...phone.disk.values()][0]).models.codex.name).toBe("two");
});

it("keeps layout and notification choices on the phone, and makes an obsolete layout retry harmless", async () => {
  phone.write.mockRejectedValueOnce(new Error("storage"));
  await act(async () => layout[1](true));
  expect(layout[0]).toBe(true);
  expect(phone.alert).toHaveBeenCalledOnce();
  const retry = phone.alert.mock.calls[0][2][1].onPress;
  await chooseComputer("b");
  expect(container.textContent).toContain("Layout");
  await act(async () => {
    layout[1](false);
    alerts.setEnabled("agentApproval", false);
    alerts.setEnabled("agentQuestion", false);
  });
  await act(async () => retry());
  expect(phone.disk.get("layout.monoOnly")).toBe("false");
  expect(JSON.parse(phone.disk.get("notifications.disabled")!)).toEqual(["agentApproval", "agentQuestion"]);
  expect(container.textContent).toBe("");
});

it("imports only unambiguous pre-upgrade defaults and cannot transfer them to a new pairing", async () => {
  const { migrateModelDefaults, modelKey } = await import("@/features/settings/modelStorage");
  const saved = JSON.stringify({ runtimeMode: "supervised" });
  phone.disk.set("defaultModel:old", saved);
  phone.disk.set("defaultModel:duplicate", saved);
  migrateModelDefaults([
    { fingerprint: "one", deviceId: "old" },
    { fingerprint: "two", deviceId: "duplicate" },
    { fingerprint: "three", deviceId: "duplicate" },
  ]);
  expect(phone.disk.get(modelKey("one", "old"))).toBe(saved);
  expect(phone.disk.has(modelKey("two", "duplicate"))).toBe(false);
  migrateModelDefaults([{ fingerprint: "four", deviceId: "old" }]);
  expect(phone.disk.has(modelKey("four", "old"))).toBe(false);
});

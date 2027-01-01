import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import {
  SessionNotifications,
  useNotificationsBlocked,
} from "@/features/notifications/SessionNotifications";

const state = vi.hoisted(() => ({
  os: "android",
  appState: "active",
  paired: true,
  restoring: false,
  active: "desktop",
  host: { desktop: { fingerprint: "host" } },
  fresh: vi.fn(),
  getChannel: vi.fn(),
  pairing: { desktop: { fingerprint: "desktop" } },
  enabled: true,
  response: null as object | null,
  presented: [] as { request: { identifier: string; content: { data: object } } }[],
  push: false,
  sessions: [] as { id: string; projectId: string; busy: boolean; waiting: string | null }[],
  settings: { status: "undetermined", canAskAgain: true } as {
    status: string;
    canAskAgain: boolean;
    granted?: boolean;
    ios?: { status: number };
  },
  onAppState: undefined as ((next: string) => void) | undefined,
  getPermissions: vi.fn(),
  requestPermissions: vi.fn(),
  needsRationale: vi.fn(),
  setChannel: vi.fn(),
  schedule: vi.fn(),
  pushToken: vi.fn(),
  command: vi.fn(),
  switchTo: vi.fn(),
  dismiss: vi.fn(),
  clearResponse: vi.fn(),
  navigate: vi.fn(),
  alert: vi.fn(),
  stored: new Map<string, string>(),
}));

vi.mock("react-native", () => ({
  Platform: { get OS() { return state.os; } },
  Alert: { alert: state.alert },
  AppState: {
    get currentState() { return state.appState; },
    addEventListener: (_event: string, listener: (next: string) => void) => {
      state.onAppState = listener;
      return { remove: vi.fn() };
    },
  },
}));
vi.mock("@/features/connection/nativeLink", () => ({
  shouldExplainNotificationPermission: state.needsRationale,
}));
vi.mock("expo-notifications", () => ({
  setNotificationHandler: vi.fn(),
  getPermissionsAsync: state.getPermissions,
  requestPermissionsAsync: state.requestPermissions,
  setNotificationChannelAsync: state.setChannel,
  getNotificationChannelAsync: state.getChannel,
  scheduleNotificationAsync: state.schedule,
  getExpoPushTokenAsync: state.pushToken,
  useLastNotificationResponse: () => state.response,
  clearLastNotificationResponseAsync: state.clearResponse,
  getPresentedNotificationsAsync: async () => state.presented,
  dismissNotificationAsync: state.dismiss,
  DEFAULT_ACTION_IDENTIFIER: "default",
  AndroidImportance: { NONE: 2, DEFAULT: 3 },
  IosAuthorizationStatus: { NOT_DETERMINED: 0 },
}));
vi.mock("expo-router", () => ({
  router: {
    push: (to: object) => state.navigate("push", to),
    replace: (to: string) => state.navigate("replace", to),
  },
}));
vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItemSync: (key: string) => state.stored.get(key) ?? null,
    setItem: async (key: string, value: string) => void state.stored.set(key, value),
  },
}));
vi.mock("expo-constants", () => ({
  default: { expoConfig: { extra: { eas: { projectId: "project-id" } } } },
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({
    pairing: state.paired ? state.pairing : null,
    pairings: [{ fingerprint: "desktop" }, { fingerprint: "host" }],
    switchTo: state.switchTo,
    restoring: state.restoring,
    currentPairing: (owner: string) => owner !== state.active || !state.paired ? undefined
      : owner === "host" ? state.host : state.pairing,
    freshCatalog: state.fresh,
    connected: state.paired,
    catalog: { sessions: state.sessions, projects: [], push: state.push },
    command: state.command,
  }),
}));
vi.mock("@/features/settings/notifications", async (importOriginal) => ({
  ...await importOriginal<object>(),
  useNotificationPreferences: () => ({ enabled: () => state.enabled }),
}));

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

let root: ReturnType<typeof createRoot>;
const render = () => act(async () => root.render(<SessionNotifications />));

beforeEach(() => {
  vi.clearAllMocks();
  state.os = "android";
  state.appState = "active";
  state.paired = true;
  state.restoring = false;
  state.active = "desktop";
  state.getChannel.mockResolvedValue(null);
  state.fresh.mockResolvedValue({ sessions: [{ id: "s", projectId: "p" }], projects: [{ id: "p" }], monos: [{ id: "m" }] });
  state.enabled = true;
  state.push = false;
  state.sessions = [];
  state.response = null;
  state.presented = [];
  state.clearResponse.mockResolvedValue(undefined);
  state.switchTo.mockImplementation(async (to: string) => { state.active = to; });
  state.dismiss.mockResolvedValue(undefined);
  state.settings = { status: "undetermined", canAskAgain: true };
  state.getPermissions.mockImplementation(async () => state.settings);
  state.needsRationale.mockResolvedValue(false);
  state.requestPermissions.mockResolvedValue({ status: "granted" });
  state.setChannel.mockResolvedValue(null);
  state.schedule.mockResolvedValue("notification");
  state.pushToken.mockResolvedValue({ data: "ExponentPushToken[phone]" });
  state.command.mockResolvedValue(null);
  root = createRoot(document.createElement("div"));
});
afterEach(() => act(() => root.unmount()));

it("creates the Android channel before requesting notification permission", async () => {
  // Expo may report denied before the first Android prompt, with canAskAgain true.
  state.settings.status = "denied";
  await render();
  expect(state.setChannel).toHaveBeenCalledWith("sessions", {
    name: "Session alerts", importance: 3,
  });
  expect(state.requestPermissions).toHaveBeenCalledOnce();
  expect(state.setChannel.mock.invocationCallOrder[0]).toBeLessThan(
    state.requestPermissions.mock.invocationCallOrder[0],
  );
});

it.each([
  ["unpaired", false, true],
  ["alerts disabled", true, false],
])("does not prompt when %s", async (_name, paired, enabled) => {
  state.paired = paired;
  state.enabled = enabled;
  await render();
  expect(state.setChannel).not.toHaveBeenCalled();
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it.each([
  ["granted", true],
  ["denied", false],
])("does not prompt when permission is %s and canAskAgain is %s", async (status, canAskAgain) => {
  state.settings = { status, canAskAgain };
  await render();
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it("respects an Android denial even if another system prompt is possible", async () => {
  state.settings = { status: "denied", canAskAgain: true };
  state.needsRationale.mockResolvedValue(true);
  await render();
  expect(state.needsRationale).toHaveBeenCalledOnce();
  expect(state.requestPermissions).not.toHaveBeenCalled();

  // Returning to a pairing must not throw another dialog over the chat.
  state.paired = false;
  await render();
  state.paired = true;
  await render();
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it("offers the Settings route after one Android denial and rechecks on return", async () => {
  let blocked = false;
  function Probe() {
    blocked = useNotificationsBlocked();
    return null;
  }
  state.settings = { status: "denied", canAskAgain: true };
  state.needsRationale.mockResolvedValue(true);
  await act(async () => root.render(<Probe />));
  expect(blocked).toBe(true);
  state.settings = { status: "granted", canAskAgain: true };
  await act(async () => state.onAppState?.("active"));
  expect(blocked).toBe(false);
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it("reports a blocked Android session channel even with app permission and rechecks it on return", async () => {
  let blocked = false;
  function Probe() {
    blocked = useNotificationsBlocked();
    return null;
  }
  state.settings = { status: "granted", canAskAgain: true, granted: true };
  state.getChannel.mockResolvedValueOnce({ importance: 2 });
  await act(async () => root.render(<Probe />));
  expect(blocked).toBe(true);
  expect(state.getChannel).toHaveBeenCalledWith("sessions");
  await act(async () => state.onAppState?.("active"));
  expect(blocked).toBe(false);
});

it("ignores a late Android permission check after unpairing", async () => {
  let finish!: (value: boolean) => void;
  state.settings = { status: "denied", canAskAgain: true };
  state.needsRationale.mockReturnValueOnce(new Promise<boolean>((resolve) => { finish = resolve; }));
  await render();
  state.paired = false;
  await render();
  await act(async () => { finish(false); });
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it("keeps the latest Settings result when an earlier rationale check resolves late", async () => {
  let blocked = false;
  let finish!: (value: boolean) => void;
  function Probe() {
    blocked = useNotificationsBlocked();
    return null;
  }
  state.settings = { status: "denied", canAskAgain: true };
  state.needsRationale.mockReturnValueOnce(new Promise<boolean>((resolve) => { finish = resolve; }));
  await act(async () => root.render(<Probe />));
  state.settings = { status: "granted", canAskAgain: true };
  await act(async () => state.onAppState?.("active"));
  await act(async () => { finish(true); });
  expect(blocked).toBe(false);
});

it("keeps the iOS permission request without creating an Android channel", async () => {
  state.os = "ios";
  state.settings.ios = { status: 0 };
  await render();
  expect(state.requestPermissions).toHaveBeenCalledOnce();
  expect(state.setChannel).not.toHaveBeenCalled();
  expect(state.needsRationale).not.toHaveBeenCalled();
});

it("does not prompt again for provisional iOS authorization", async () => {
  state.os = "ios";
  state.settings.ios = { status: 3 };
  await render();
  expect(state.requestPermissions).not.toHaveBeenCalled();
});

it.each(["android", "ios"])("routes immediate session alerts on %s", async (os) => {
  state.os = os;
  state.sessions = [{ id: "session", projectId: "project", busy: true, waiting: null }];
  await render();
  state.appState = "background";
  state.sessions = [{ ...state.sessions[0], busy: false }];
  await render();
  expect(state.schedule).toHaveBeenCalledWith(expect.objectContaining({
    content: expect.objectContaining({ body: "Finished" }),
    trigger: os === "android" ? { channelId: "sessions" } : null,
  }));
});

it.each([true, false])("reflects Android notification denial with canAskAgain %s and updates after returning from Settings", async (canAskAgain) => {
  let blocked = false;
  function Probe() {
    blocked = useNotificationsBlocked();
    return null;
  }
  state.settings = { status: "denied", canAskAgain };
  await act(async () => root.render(<Probe />));
  expect(blocked).toBe(!canAskAgain);
  state.settings.status = "granted";
  await act(async () => state.onAppState?.("active"));
  expect(blocked).toBe(false);
});

it("registers its push token and turned-off categories with a desktop that pushes", async () => {
  state.push = true;
  state.os = "ios";
  state.enabled = false;
  state.settings = { status: "granted", canAskAgain: true, granted: true };
  await render();
  expect(state.pushToken).toHaveBeenCalledWith({ projectId: "project-id" });
  expect(state.command).toHaveBeenCalledWith("device.push", {
    token: "ExponentPushToken[phone]",
    // An older desktop knows approvals and questions as one, "agentInput".
    disabled: ["agentApproval", "agentQuestion", "agentFinished", "monoMessages", "agentInput"],
    locale: "en",
  });
});

it("tells a pushing desktop it can't notify without permission", async () => {
  state.push = true;
  state.os = "ios";
  state.settings = { status: "denied", canAskAgain: false, granted: false };
  state.sessions = [{ id: "session", projectId: "project", busy: true, waiting: null }];
  await render();
  state.appState = "background";
  state.sessions = [{ ...state.sessions[0], busy: false }];
  await render();
  expect(state.pushToken).not.toHaveBeenCalled();
  expect(state.command).toHaveBeenCalledWith("device.push", { token: null, disabled: [], locale: "en" });
});

it("keeps local alerts on Android, which has no push credentials yet", async () => {
  state.push = true;
  state.settings = { status: "granted", canAskAgain: true, granted: true };
  state.sessions = [{ id: "session", projectId: "project", busy: true, waiting: null }];
  await render();
  state.appState = "background";
  state.sessions = [{ ...state.sessions[0], busy: false }];
  await render();
  expect(state.command).not.toHaveBeenCalled();
  expect(state.schedule).toHaveBeenCalledOnce();
});

it("retries a push token that failed to come, and posts its own alerts meanwhile", async () => {
  vi.useFakeTimers();
  try {
    state.os = "ios";
    state.push = true;
    state.settings = { status: "granted", canAskAgain: true, granted: true };
    let offline = true;
    state.pushToken.mockImplementation(async () => {
      if (offline) throw new Error("offline");
      return { data: "ExponentPushToken[phone]" };
    });
    state.sessions = [{ id: "session", projectId: "project", busy: true, waiting: null }];
    await render();
    expect(state.command).not.toHaveBeenCalled();
    state.appState = "background";
    state.sessions = [{ ...state.sessions[0], busy: false }];
    await render();
    expect(state.schedule).toHaveBeenCalledOnce();
    offline = false;
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(state.command).toHaveBeenCalledWith("device.push", {
      token: "ExponentPushToken[phone]",
      disabled: [],
      locale: "en",
    });
  } finally {
    vi.useRealTimers();
  }
});

it("labels its own approval and question alerts apart", async () => {
  state.sessions = [{ id: "session", projectId: "project", busy: true, waiting: null }];
  await render();
  state.appState = "background";
  for (const [waiting, category, body] of [
    ["approval", "agentApproval", "Needs your approval"],
    ["question", "agentQuestion", "Has a question for you"],
  ]) {
    state.sessions = [{ ...state.sessions[0], waiting }];
    await render();
    expect(state.schedule).toHaveBeenLastCalledWith(expect.objectContaining({
      content: expect.objectContaining({
        body,
        data: { projectId: "project", sessionId: "session", category, computer: "desktop" },
      }),
    }));
  }
});

const tap = (data: object) => {
  state.response = {
    actionIdentifier: "default",
    notification: { request: { content: { data } } },
  };
  return render();
};
const session = {
  pathname: "/project/[projectId]/session/[sessionId]",
  params: { projectId: "p", sessionId: "s" },
};

const scoped = (route: typeof session | { pathname: string; params: object }, owner: string) =>
  ({ ...route, params: { ...route.params, owner } });

it("refuses a legacy Android target without a computer even when its session id matches", async () => {
  await tap({ projectId: "p", sessionId: "s" });
  expect(state.navigate).not.toHaveBeenCalled();
  expect(state.switchTo).not.toHaveBeenCalled();
  expect(state.alert).toHaveBeenCalledOnce();
  // Drawn again before the tap is cleared, it opens nothing twice.
  await render();
  expect(state.alert).toHaveBeenCalledOnce();
});

it("waits for cold restoration then rechecks a request even if no transition was observed", async () => {
  state.restoring = true;
  state.fresh.mockResolvedValueOnce({ sessions: [{ id: "s", projectId: "p", waiting: "approval" }] });
  await tap({ computer: "desktop", projectId: "p", sessionId: "s", category: "agentApproval" });
  expect(state.clearResponse).not.toHaveBeenCalled();
  state.restoring = false;
  await render();
  expect(state.fresh).toHaveBeenCalledWith(state.pairing);
  expect(state.navigate).toHaveBeenCalledExactlyOnceWith("push", {
    ...session, params: { ...session.params, owner: "desktop", expected: "approval" },
  });
  expect(state.schedule).not.toHaveBeenCalled();
});

it("does not open an already handled request, a wrong project or an unavailable catalog", async () => {
  const data = { computer: "desktop", projectId: "p", sessionId: "s", category: "agentApproval" };
  await tap(data);
  state.fresh.mockResolvedValueOnce({ sessions: [{ id: "s", projectId: "other", waiting: "approval" }] });
  await tap(data);
  state.fresh.mockResolvedValueOnce(undefined);
  await tap(data);
  expect(state.alert).toHaveBeenCalledTimes(3);
  expect(state.navigate).not.toHaveBeenCalled();
});

it("ignores a resolution that completed after the pairing was revoked or changed", async () => {
  let resolve!: (value: object) => void;
  state.command.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
  await tap({ node: "desktop", ref: "opaque" });
  state.active = "host";
  await act(async () => resolve({ projectId: "p", sessionId: "s" }));
  expect(state.navigate).not.toHaveBeenCalled();
  state.switchTo.mockImplementationOnce(async () => { state.paired = false; });
  await tap({ node: "host", ref: "opaque" });
  expect(state.command).toHaveBeenCalledOnce();
  expect(state.navigate).not.toHaveBeenCalled();
});

it("does not let an older tap override a newer one or accept conflicting owner fields", async () => {
  let resolve!: (value: object) => void;
  state.command.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
  await tap({ node: "desktop", ref: "opaque" });
  await tap({ computer: "desktop", projectId: "p", sessionId: "s" });
  await act(async () => resolve({ projectId: "p", sessionId: "older" }));
  expect(state.navigate).toHaveBeenCalledExactlyOnceWith("push", scoped(session, "desktop"));
  await tap({ node: "desktop", computer: "host", projectId: "p", sessionId: "s" });
  expect(state.navigate).toHaveBeenCalledOnce();
  expect(state.alert).toHaveBeenCalledOnce();
});

it("switches to the host that sent a notification before asking what it is about", async () => {
  const order: string[] = [];
  state.switchTo.mockImplementation(async (to: string) => { state.active = to; order.push(`switch ${to}`); });
  state.command.mockImplementation(async (method: string, params: object) => {
    order.push(`${method} ${JSON.stringify(params)}`);
    return { projectId: "p", sessionId: "s" };
  });
  await tap({ node: "host", ref: "opaque" });
  expect(order).toEqual(["switch host", 'notification.resolve {"ref":"opaque"}']);
  expect(state.navigate.mock.calls).toEqual([["replace", "/"], ["push", scoped(session, "host")]]);
});

it.each([
  ["a session", { projectId: "p", sessionId: "s" }, session],
  ["a Mono", { monoId: "m" }, { pathname: "/mono/[monoId]", params: { monoId: "m" } }],
  ["a Mono's habit run", { monoId: "m", projectId: "p", sessionId: "s" }, { pathname: "/session", params: session.params }],
])("opens %s on the desktop that sent its notification", async (_name, data, route) => {
  // From the computer in use: straight there.
  await tap({ ...data, node: "desktop" });
  expect(state.switchTo).not.toHaveBeenCalled();
  expect(state.navigate.mock.calls).toEqual([["push", scoped(route, "desktop")]]);
  state.navigate.mockClear();
  // From the other one: there first, and nothing to ask it.
  await tap({ ...data, node: "host" });
  expect(state.switchTo).toHaveBeenCalledExactlyOnceWith("host");
  expect(state.navigate.mock.calls).toEqual([["replace", "/"], ["push", scoped(route, "host")]]);
  expect(state.command).not.toHaveBeenCalled();
  expect(state.alert).not.toHaveBeenCalled();
});

it.each([
  ["a session", { projectId: "p", sessionId: "s" }, session],
  ["a Mono", { monoId: "m" }, { pathname: "/mono/[monoId]", params: { monoId: "m" } }],
  ["a Mono's habit run", { monoId: "m", projectId: "p", sessionId: "s" }, { pathname: "/session", params: session.params }],
])("opens %s that a computer names only when asked", async (_name, target, route) => {
  state.command.mockResolvedValue(target);
  await tap({ node: "desktop", ref: "opaque" });
  expect(state.command).toHaveBeenCalledWith("notification.resolve", { ref: "opaque" });
  expect(state.navigate.mock.calls).toEqual([["push", scoped(route, "desktop")]]);
});

it.each([
  ["a host no longer paired", { node: "stranger", ref: "opaque" }],
  ["a session that is gone", { node: "desktop", ref: "opaque" }],
])("says why a notification from %s opens nothing", async (_name, data) => {
  state.command.mockResolvedValue(null);
  await tap(data);
  expect(state.switchTo).not.toHaveBeenCalled();
  expect(state.navigate).not.toHaveBeenCalled();
  expect(state.alert).toHaveBeenCalledOnce();
});

it("clears what is settled from the tray and keeps the rest", async () => {
  state.settings = { status: "granted", canAskAgain: true, granted: true };
  state.sessions = [
    { id: "asking", projectId: "p", busy: true, waiting: "question" },
    { id: "working", projectId: "p", busy: true, waiting: null },
    { id: "done", projectId: "p", busy: false, waiting: null },
  ];
  state.command.mockImplementation(async (_method: string, { ref }: { ref: string }) => {
    if (ref === "offline") throw new Error("connection lost");
    return ref === "expired" ? null : { projectId: "p", sessionId: ref };
  });
  const data: Record<string, object> = {
    "KEEP no source": { sessionId: "working", projectId: "p" },
    "answered on the desktop": { sessionId: "working", projectId: "p", computer: "desktop" },
    "approval, now a question": { sessionId: "asking", computer: "desktop", category: "agentApproval" },
    "question settled, turn over": { sessionId: "done", computer: "desktop", category: "agentQuestion" },
    "host's, answered": { node: "desktop", ref: "working" },
    "host's, forgotten there": { node: "desktop", ref: "expired" },
    "KEEP question open": { sessionId: "asking", computer: "desktop", category: "agentQuestion" },
    "KEEP finished, unread": { sessionId: "done", computer: "desktop", category: "agentFinished" },
    "KEEP desktop's, unclear": { sessionId: "done", projectId: "p" },
    "KEEP unknown session": { sessionId: "elsewhere", projectId: "p" },
    "KEEP another computer's": { sessionId: "working", computer: "host", category: "agentQuestion" },
    "KEEP another host's": { node: "host", ref: "working" },
    "KEEP could not ask": { node: "desktop", ref: "offline" },
    "KEEP Mono": { monoId: "mono" },
  };
  state.presented = Object.entries(data).map(([identifier, value]) => ({
    request: { identifier, content: { data: value } },
  }));
  await render();
  // The answered permission prompt has it look again.
  expect([...new Set(state.dismiss.mock.calls.flat())]).toEqual(
    Object.keys(data).filter((name) => !name.startsWith("KEEP")),
  );
});

it("carries an earlier choice about approvals and questions over to both", async () => {
  state.stored.set("notifications.disabled", JSON.stringify(["agentInput"]));
  const { useNotificationPreferences, disabledForPush } =
    await vi.importActual<typeof import("@/features/settings/notifications")>("@/features/settings/notifications");
  let preferences!: ReturnType<typeof useNotificationPreferences>;
  function Probe() {
    preferences = useNotificationPreferences();
    return null;
  }
  await act(async () => root.render(<Probe />));
  expect(disabledForPush(preferences.enabled)).toEqual(["agentApproval", "agentQuestion", "agentInput"]);
  act(() => preferences.setEnabled("agentQuestion", true));
  // One off: an older desktop goes on sending both, as it can't tell them apart.
  expect(disabledForPush(preferences.enabled)).toEqual(["agentApproval"]);
  expect(JSON.parse(state.stored.get("notifications.disabled")!)).toEqual(["agentApproval"]);
});

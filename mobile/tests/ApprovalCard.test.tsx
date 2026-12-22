import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ApprovalCard } from "@/features/sessions/ApprovalCard";
import type { ApprovalPrompt } from "@/features/workspace/types";

const state = vi.hoisted(() => ({ decideApproval: vi.fn(), alert: vi.fn(), offline: false }));
vi.mock("react-native", () => {
  const View = ({ children }: { children?: ReactNode }) => <div>{children}</div>;
  return {
    View,
    ScrollView: View,
    Text: View,
    Pressable: ({ children, onPress, disabled }: { children?: ReactNode; onPress?: () => void; disabled?: boolean }) => (
      <button disabled={disabled} onClick={onPress}>{children}</button>
    ),
    Alert: { alert: state.alert },
    Platform: { select: ({ default: value }: { default: string }) => value },
    StyleSheet: { absoluteFill: {}, hairlineWidth: 1 },
    useWindowDimensions: () => ({ width: 390, height: 844 }),
  };
});
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children?: ReactNode }) => <section>{children}</section> },
  FadeIn: { duration: () => ({}) },
  FadeOut: { duration: () => ({}) },
}));
vi.mock("@/ui/LiquidView", () => ({ LiquidView: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => ({
  radii: {},
  themedStyles: () => () => new Proxy({}, { get: () => ({}) }),
  useColors: () => ({}),
}));
vi.mock("@/features/connection/ConnectionNotice", () => ({ useOffline: () => state.offline }));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ decideApproval: state.decideApproval }),
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const command: ApprovalPrompt = {
  instance: "run-1:4", title: "Run a command", detail: "rm -rf build && npm test", complete: true, allowOnce: true,
};
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const render = (...approvals: ApprovalPrompt[]) =>
  act(() => root.render(<ApprovalCard conversationId="session" approvals={approvals} />));
const button = (label: string) =>
  [...host.querySelectorAll("button")].find(({ textContent }) => textContent === label);
const press = (label: string) => act(async () => { button(label)!.click(); });

beforeEach(() => {
  vi.clearAllMocks();
  state.offline = false;
  state.decideApproval.mockResolvedValue(undefined);
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(() => act(() => root.unmount()));

it("shows the whole request and sends each decision for it", async () => {
  render(command);
  expect(host.textContent).toContain(command.title);
  expect(host.textContent).toContain(command.detail);
  await press("Allow once");
  expect(state.decideApproval).toHaveBeenLastCalledWith("session", "run-1:4", "allow");
  await press("Deny");
  expect(state.decideApproval).toHaveBeenLastCalledWith("session", "run-1:4", "deny");
});

it.each([
  ["cut short", { complete: false }, "didn't reach the phone"],
  ["not allowed once", { allowOnce: false }, "can't be allowed just once"],
  ["without saying it is whole", { complete: undefined }, "didn't reach the phone"],
])("offers only Deny for a request %s, and says why", async (_name, change, why) => {
  render({ ...command, ...change } as ApprovalPrompt);
  expect(button("Allow once")).toBeUndefined();
  expect(host.textContent).toContain(why);
  await press("Deny");
  expect(state.decideApproval).toHaveBeenCalledWith("session", "run-1:4", "deny");
});

it("sends one decision for a double tap, or a tap on each button", async () => {
  let finish!: () => void;
  state.decideApproval.mockReturnValue(new Promise<void>((resolve) => { finish = resolve; }));
  render(command);
  const [deny, allow] = [button("Deny")!, button("Allow once")!];
  await act(async () => { allow.click(); allow.click(); deny.click(); });
  expect(state.decideApproval).toHaveBeenCalledOnce();
  expect(button("Allow once")!.disabled).toBe(true);
  await act(async () => finish());
  expect(button("Allow once")!.disabled).toBe(false);
});

it("shows the computer's own words when it was already decided", async () => {
  state.decideApproval.mockRejectedValue(new Error("Already denied by Pixel 9"));
  render(command);
  await press("Allow once");
  expect(state.alert).toHaveBeenCalledWith("Decision not applied", "Already denied by Pixel 9");
});

it("steps through several requests and stays on the one shown as others go", async () => {
  const [a, b, c] = ["a", "b", "c"].map((instance) => ({ ...command, instance, detail: `run ${instance}` }));
  render(a, b, c);
  expect(host.textContent).toContain("1 of 3");
  await press("Next");
  expect(host.textContent).toContain("run b");
  // The first is decided elsewhere: the card must not slide onto another.
  render(b, c);
  expect(host.textContent).toContain("run b");
  expect(host.textContent).toContain("1 of 2");
  await press("Deny");
  expect(state.decideApproval).toHaveBeenCalledWith("session", "b", "deny");
  render(c);
  expect(host.textContent).toContain("run c");
  expect(button("Next")).toBeUndefined();
});

it("takes no decision while the computer is out of reach", () => {
  state.offline = true;
  render(command);
  expect(button("Allow once")!.disabled).toBe(true);
  expect(button("Deny")!.disabled).toBe(true);
});

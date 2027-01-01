import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { SessionRenameDialog } from "@/features/sessions/SessionRenameDialog";
import { useSessionActions } from "@/features/sessions/useSessionActions";
import type { SessionSummary } from "@/features/workspace/types";

const app = vi.hoisted(() => ({
  os: "android", menu: vi.fn(), prompt: vi.fn(), alert: vi.fn(),
  rename: vi.fn(async () => {}), remove: vi.fn(async () => {}),
  back: () => {}, done: () => {},
}));
vi.mock("expo-haptics", () => ({ impactAsync: vi.fn(), ImpactFeedbackStyle: { Medium: 1 } }));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ renameSession: app.rename, deleteSession: app.remove }),
  useWorkspaceActions: () => ({ renameSession: app.rename, deleteSession: app.remove }),
}));
vi.mock("@/ui/theme", () => ({ useScheme: () => "dark", themedStyles: () => () => ({}) }));
vi.mock("react-native", () => ({
  Platform: { get OS() { return app.os; } },
  Alert: { alert: app.alert, prompt: app.prompt },
  ActionSheetIOS: { showActionSheetWithOptions: app.menu },
  Modal: ({ children, onRequestClose }: { children: ReactNode; onRequestClose: () => void }) => {
    app.back = onRequestClose;
    return <section>{children}</section>;
  },
  KeyboardAvoidingView: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, disabled, onPress }: { children: ReactNode; disabled?: boolean; onPress: () => void }) =>
    <button disabled={disabled} onClick={onPress}>{children}</button>,
  TextInput: ({ value, onChangeText, onSubmitEditing }: {
    value: string; onChangeText: (value: string) => void; onSubmitEditing: () => void;
  }) => {
    app.done = onSubmitEditing;
    return <input value={value} onInput={(event) => onChangeText(event.currentTarget.value)} />;
  },
}));

let root: ReturnType<typeof createRoot>;
let container: HTMLDivElement;
let actions: ReturnType<typeof useSessionActions>;
const session = { id: "original", title: "Original" } as SessionSummary;
const selected = (text: string) => act(() => {
  const buttons: { text: string; onPress?: () => void }[] = app.alert.mock.lastCall![2];
  buttons.find((b) => b.text === text)!.onPress?.();
});
const change = (text: string) => act(() => {
  const input = container.querySelector("input")!;
  input.value = text;
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
function Probe() {
  actions = useSessionActions(() => {});
  return actions.renaming ? <SessionRenameDialog title={actions.renaming.title} onFinish={actions.finishRename} /> : null;
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.clearAllMocks();
  vi.useFakeTimers();
  app.os = "android";
  container = document.createElement("div");
  root = createRoot(container);
  act(() => root.render(<Probe />));
});
afterEach(() => {
  act(() => root.unmount());
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("opens Android row actions and accepts a trimmed IME submit just once", () => {
  act(() => actions.showActions(session));
  expect(app.alert.mock.lastCall![0]).toBe("Original");
  selected("Rename");
  expect(container.querySelector("input")?.value).toBe(session.title);
  change("  ");
  act(() => app.done());
  expect(app.rename).not.toHaveBeenCalled();
  change("  新标题  ");
  act(() => { app.done(); app.done(); });
  expect(app.rename).toHaveBeenCalledExactlyOnceWith(session, "新标题");
  expect(container.querySelector("input")).toBeNull();
  expect(app.menu).not.toHaveBeenCalled();
  expect(app.prompt).not.toHaveBeenCalled();
});

it("allows cancelling an Android swipe rename with Back or Cancel, and resets the draft", () => {
  act(() => actions.rename(session));
  change("draft");
  act(() => app.back());
  expect(container.querySelector("input")).toBeNull();
  act(() => actions.rename(session));
  expect(container.querySelector("input")?.value).toBe(session.title);
  expect(container.querySelectorAll("button")[1].disabled).toBe(true);
  act(() => container.querySelector("button")!.click());
  expect(container.querySelector("input")).toBeNull();
  expect(app.rename).not.toHaveBeenCalled();
});

it("requires a separate delete confirmation for the original Android row", async () => {
  act(() => actions.showActions(session));
  selected("Delete");
  expect(app.remove).not.toHaveBeenCalled();
  expect(app.alert.mock.lastCall![0]).toContain("Original");
  selected("Cancel");
  expect(app.remove).not.toHaveBeenCalled();
  act(() => actions.showActions(session));
  selected("Delete");
  selected("Delete");
  await act(async () => { await vi.advanceTimersByTimeAsync(300); });
  expect(app.remove).toHaveBeenCalledExactlyOnceWith("original");
});

it("keeps the native sheet and prompt on iOS", () => {
  app.os = "ios";
  act(() => actions.showActions(session));
  act(() => app.menu.mock.lastCall![1](0));
  expect(app.alert).not.toHaveBeenCalled();
  expect(app.prompt).toHaveBeenCalledOnce();
  act(() => app.prompt.mock.lastCall![2][1].onPress(" New "));
  expect(app.rename).toHaveBeenCalledExactlyOnceWith(session, "New");
});

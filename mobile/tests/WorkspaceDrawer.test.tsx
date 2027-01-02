import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { WorkspaceDrawer } from "@/features/workspace/WorkspaceDrawer";

const navigation = vi.hoisted(() => ({
  path: "/project/example",
  owner: "desktop",
  connected: true,
  count: undefined as number | undefined,
  sessions: [] as { id: string; projectId: string; title: string; waiting?: string }[],
  push: vi.fn(),
  closeThen: vi.fn<(go: () => void) => void>(),
}));
vi.mock("expo-router", () => ({
  router: { push: navigation.push },
  usePathname: () => navigation.path,
  useGlobalSearchParams: () => ({}),
}));
vi.mock("@expo/ui/swift-ui", () => ({}));
vi.mock("@expo/ui/swift-ui/modifiers", () => ({}));
vi.mock("expo-sqlite/kv-store", () => ({ default: { getItemSync: () => null } }));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  Pressable: ({ children, accessibilityLabel, onPress }: {
    children: ReactNode; accessibilityLabel: string; onPress: () => void;
  }) => <button aria-label={accessibilityLabel} onClick={onPress}>{children}</button>,
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  Image: () => null, TextInput: () => null,
  StyleSheet: { create: (value: unknown) => value },
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children: ReactNode }) => <div>{children}</div> },
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 20, bottom: 24 }) }));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({
    pairing: { desktop: { fingerprint: navigation.owner } },
    connected: navigation.connected,
    catalog: { sessions: navigation.sessions },
  }),
  useConnectionState: () => ({
    pairing: { desktop: { fingerprint: navigation.owner } },
    connected: navigation.connected,
  }),
  useConnectionActions: () => ({}),
  useCatalog: () => ({ sessions: navigation.sessions }),
  useMonoTools: () => true,
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({
    projects: navigation.sessions.length ? [{ id: "p", name: "Project", path: "/tmp/p", unreadSessions: navigation.count }] : [],
    monos: [],
  }),
  useWorkspaceProjects: () => ({
    projects: navigation.sessions.length ? [{ id: "p", name: "Project", path: "/tmp/p", unreadSessions: navigation.count }] : [],
  }),
  useWorkspaceMonos: () => ({ monos: [] }),
}));
vi.mock("@/features/workspace/monoSeen", () => ({ useUnreadMonos: () => new Set() }));
vi.mock("@/features/workspace/newMono", () => ({ onMonoCreated: () => () => {} }));
vi.mock("@/features/mascots/PixelMascot", () => ({}));
vi.mock("@/features/mascots/ProjectMascot", () => ({ ProjectMascot: () => null }));
vi.mock("@/features/sessions/SessionScreen", () => ({
  HEADER_GAP: 0, HEADER_HEIGHT: 44, useKeyboardLift: () => ({}),
}));
vi.mock("@/ui/ScenePager", () => ({ useDrawerActions: () => navigation, useDrawerOpen: () => true }));
vi.mock("@/ui/SceneFade", () => ({ isModalRoute: (path: string) => path === "/settings" }));
vi.mock("@/ui/AnimationsPaused", () => ({ AnimationsPaused: ({ children }: { children: ReactNode }) => children }));
vi.mock("@/ui/brand", () => ({ NATSU_MARK: {} }));
vi.mock("@/ui/CircleButton", () => ({
  CircleButton: ({ icon, onPress }: { icon: string; onPress: () => void }) =>
    <button onClick={onPress} data-icon={icon} />,
}));
vi.mock("@/ui/ChoiceMenu", () => ({
  ChoiceMenu: ({ sections }: { sections: { label:string; onPress:()=>void }[][] }) =>
    sections.flat().map(option => <button key={option.label} data-choice={option.label} onClick={option.onPress}>{option.label}</button>),
}));
vi.mock("@/ui/DitherLoading", () => ({ useWarmDitherLoading: () => {} }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", () => ({ LiquidView: () => null }));
vi.mock("@/ui/Shimmer", () => ({}));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({}), useScheme: () => "light", themedStyles: () => () => ({}),
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.clearAllMocks();
  navigation.path = "/project/example";
  navigation.owner = "desktop";
  navigation.connected = true;
  navigation.count = undefined;
  navigation.sessions = [];
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

it("combines Projects with Unread, leaves pending work accessible, and clears both constraints", () => {
  navigation.sessions = [{ id:"s", projectId:"p", title:"Task", waiting:"question" }];
  navigation.count = 2;
  act(() => root.render(<WorkspaceDrawer />));
  const pick = (choice:string) => act(() => container.querySelector<HTMLButtonElement>(`[data-choice="${choice}"]`)!.click());
  pick("Projects");
  pick("Unread");
  expect(container.textContent).toContain("Projects · Unread");
  expect(container.querySelector('[aria-label^="Project ·"]')?.textContent).toContain("Unread chats · 2");
  navigation.count = 0;
  act(() => root.render(<WorkspaceDrawer />));
  expect(container.textContent).toContain("No unread replies");
  expect(container.textContent).toContain("Needs you");
  expect(container.querySelector('[aria-label^="Project ·"]')).toBeNull();
  navigation.count = undefined;
  act(() => root.render(<WorkspaceDrawer />));
  expect(container.textContent).toContain("Unread status is unavailable");
  expect(container.textContent).not.toContain("Nothing matches");
  act(() => container.querySelector<HTMLButtonElement>('[aria-label^="Clear filters and search"]')!.click());
  expect(container.textContent).not.toContain("Projects · Unread");
  expect(container.querySelector('[aria-label^="Project ·"]')).toBeTruthy();
  navigation.connected = false;
  act(() => root.render(<WorkspaceDrawer />));
  expect(container.textContent).toContain("last saved list");
  navigation.sessions = [];
  act(() => root.render(<WorkspaceDrawer />));
  expect(container.textContent).toContain("Connect to your computer");
});

it("lists only current, visible pending conversations and checks the computer again after closing", () => {
  navigation.sessions = [
    { id: "s", title: "Release", projectId: "p", waiting: "approval" },
    { id: "t", title: "Review", projectId: "p", waiting: "question" },
    { id: "x", title: "Hidden", projectId: "private", waiting: "approval" },
  ];
  act(() => root.render(<WorkspaceDrawer />));
  expect(container.textContent).toContain("Needs you · 2 known");
  expect(container.textContent).toContain("Awaiting approval · 1");
  expect(container.textContent).toContain("Awaiting an answer · 1");
  expect(container.textContent).not.toContain("Hidden");
  const open = (title: string) => act(() => {
    container.querySelector<HTMLButtonElement>(`button[aria-label^="${title},"]`)!.click();
  });
  open("Release");
  expect(navigation.push).not.toHaveBeenCalled();
  navigation.closeThen.mock.calls[0][0]();
  expect(navigation.push).toHaveBeenCalledExactlyOnceWith({
    pathname: "/project/[projectId]/session/[sessionId]",
    params: {projectId:"p",sessionId:"s",expected:"approval",owner:"desktop"},
  });
  open("Review");
  navigation.owner = "different";
  navigation.sessions = [];
  act(() => root.render(<WorkspaceDrawer />));
  navigation.closeThen.mock.calls[1][0]();
  expect(navigation.push).toHaveBeenCalledOnce();
  expect(container.textContent).not.toContain("Needs you");
});

it.each([["settings", "/settings"], ["add", "/mono-new"]])(
  "closes the Android drawer before opening %s", (icon, target) => {
    act(() => root.render(<WorkspaceDrawer />));
    act(() => container.querySelector<HTMLButtonElement>(`[data-icon="${icon}"]`)!.click());
    expect(navigation.push).not.toHaveBeenCalled();
    expect(navigation.closeThen).toHaveBeenCalledOnce();
    navigation.closeThen.mock.calls[0][0]();
    expect(navigation.push).toHaveBeenCalledExactlyOnceWith(target);
  },
);

it("does not stack another sheet from a covered drawer", () => {
  navigation.path = "/settings";
  act(() => root.render(<WorkspaceDrawer />));
  act(() => container.querySelectorAll("button").forEach((button) => button.click()));
  expect(navigation.closeThen).not.toHaveBeenCalled();
  expect(navigation.push).not.toHaveBeenCalled();
});

import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SessionsPage } from "@/features/sessions/SessionsPage";
import { SessionCard } from "@/features/sessions/SessionCard";
import { RequestArrival } from "@/features/sessions/RequestArrival";
import { setLanguagePreferenceState } from "@/i18n/i18n";
import type { useConversation } from "@/features/workspace/WorkspaceProvider";
import type { SessionSummary } from "@/features/workspace/types";

const state = vi.hoisted(() => ({
  row: {} as SessionSummary, refresh: vi.fn(), remember: vi.fn(), open: vi.fn(),
}));
type Children = { children: ReactNode };
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  StyleSheet: { hairlineWidth: 1 },
  View: ({ children }: Children) => <div>{children}</div>,
  Text: ({ children }: Children) => <span>{children}</span>,
  Pressable: ({ children, onPress, accessibilityLabel, accessibilityState }: Children & {
    onPress: () => void; accessibilityLabel: string; accessibilityState: {busy: boolean};
  }) => <button aria-label={accessibilityLabel} aria-busy={accessibilityState.busy} onClick={onPress}>{children}</button>,
}));
vi.mock("react-native-gesture-handler/ReanimatedSwipeable", () => ({
  default: ({children}: Children) => children,
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: Children) => children,
    FlatList: ({ data, renderItem }: {
      data: SessionSummary[]; renderItem: (row: { item: SessionSummary }) => ReactNode;
    }) => renderItem({ item: data[0] }),
  },
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ refresh: state.refresh }),
  useConnectionActions: () => ({ refresh: state.refresh }),
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ sessions: [state.row], rememberSession: state.remember }),
  useWorkspaceSessions: () => ({ sessions: [state.row] }),
  useWorkspaceActions: () => ({ rememberSession: state.remember }),
}));
vi.mock("@/features/workspace/relativeTime", () => ({ relativeTime: () => "Yesterday" }));
vi.mock("@/features/sessions/TerminalSpinner", () => ({ TerminalSpinner: () => <span>spinner</span> }));
vi.mock("@/features/sessions/ProviderLogo", () => ({ ProviderLogo: () => null }));
vi.mock("@/features/sessions/useSessionPages", () => ({
  useSessionPages: () => ({}), visibleSessions: () => [state.row],
}));
vi.mock("@/features/sessions/useSessionActions", () => ({ useSessionActions: () => ({}) }));
vi.mock("@/features/sessions/SessionScreen", () => ({ useSessionLayout: () => ({}) }));
vi.mock("@/features/sessions/SessionFilterMenu", () => ({
  NO_FILTER: {}, filterSessions: (rows: unknown) => rows, SessionFilterMenu: () => null,
}));
vi.mock("@/features/files/FileSearchBar", () => ({ FileSearchBar: () => null, SEARCH_BAR: 0 }));
vi.mock("@/ui/AnimationsPaused", () => ({ AnimationsPaused: ({children}: Children) => children }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => ({ themedStyles: () => () => ({}), useColors: () => ({}) }));

let root: ReturnType<typeof createRoot>;
let container: HTMLDivElement;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.clearAllMocks();
  container = document.createElement("div");
  root = createRoot(container);
  state.row = {id:"s", projectId:"p", harness:"codex", model:"gpt", branch:"main", title:"Task", updatedAt:100};
});
afterEach(() => {
  act(() => root.unmount());
  setLanguagePreferenceState("en");
});

it.each(["detailed", "compact"])("updates waiting on the same %s row and speaks the visible request", (mode) => {
  const render = (waiting?: SessionSummary["waiting"], busy = true) => {
    state.row = {...state.row, busy, waiting};
    act(() => root.render(mode === "detailed"
      ? <SessionsPage projectId="p" active onOpen={state.open} />
      : <SessionCard session={state.row} onPress={() => state.open(state.row)} />));
    return container.querySelector("button")!;
  };
  const row = render();
  expect(row.textContent).toContain("spinner");
  expect(row.getAttribute("aria-busy")).toBe("true");
  for (const [waiting, label] of [["approval","Needs your approval"],["question","Has a question for you"]] as const) {
    expect(render(waiting)).toBe(row);
    expect(row.textContent).toContain(label);
    expect(row.textContent).not.toContain("spinner");
    expect(row.getAttribute("aria-label")).toContain(label);
    expect(row.getAttribute("aria-busy")).toBe("false");
    act(() => row.click());
    expect(state.open).toHaveBeenLastCalledWith(state.row);
  }
  act(() => setLanguagePreferenceState("zh-CN"));
  expect(row.getAttribute("aria-label")).toContain("需要你回答");
  expect(render().textContent).toContain("spinner");
  expect(render(undefined, false).getAttribute("aria-label")).toBe("Task");
  expect(render("approval", false).textContent).toContain("需要你批准");
});

it("updates the unread badge independently of an approval at the same timestamp", () => {
  const render = (unreadReplyId: string | null) => {
    state.row = { ...state.row, waiting: "approval", unreadReplyId };
    act(() => root.render(<SessionsPage projectId="p" active onOpen={state.open} />));
    return container.querySelector("button")!;
  };
  const row = render("new");
  expect(row.getAttribute("aria-label")).toContain("Unread");
  expect(row.textContent).toContain("●");
  expect(render(null)).toBe(row);
  expect(row.getAttribute("aria-label")).not.toContain("Unread");
  expect(row.textContent).toContain("Needs your approval");
});

it("never treats a stale catalog as a current approval", () => {
  const render = (sync: string, approvals: unknown[]) => {
    const conversation = {sync, approvals} as ReturnType<typeof useConversation>;
    act(() => root.render(<RequestArrival expected="approval" conversation={conversation} />));
  };
  render("checking", []);
  expect(container.textContent).toBe("");
  render("current", []);
  expect(container.textContent).toContain("no longer pending");
  expect(state.refresh).toHaveBeenCalledOnce();
  render("current", [{}]);
  expect(container.textContent).toBe("");
  expect(state.refresh).toHaveBeenCalledOnce();
});

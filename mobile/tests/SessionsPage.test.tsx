import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { SessionsPage } from "@/features/sessions/SessionsPage";

const state = vi.hoisted(() => ({
  ids: ["old"],
  removing: undefined as { id: string } | undefined,
  list: vi.fn((_props: unknown) => null),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  View: "div", Text: "span",
  StyleSheet: { hairlineWidth: 1 },
}));
vi.mock("react-native-reanimated", () => ({
  default: { FlatList: state.list },
  LinearTransition: { duration: () => "transition" },
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ sessions: [] }),
  useWorkspaceSessions: () => ({ sessions: [] }),
  useWorkspaceActions: () => ({}),
}));
vi.mock("@/features/sessions/useSessionPages", () => ({
  useSessionPages: () => ({}),
  visibleSessions: () => state.ids.map((id) => ({ id })),
}));
vi.mock("@/features/sessions/useSessionActions", () => ({
  useSessionActions: () => ({ removing: state.removing }),
  REMOVE_MS: 240,
}));
vi.mock("@/features/sessions/SessionScreen", () => ({ useSessionLayout: () => ({}) }));
vi.mock("@/features/sessions/SessionCard", () => ({ SessionCard: () => null }));
vi.mock("@/features/sessions/SessionFilterMenu", () => ({
  NO_FILTER: {},
  filterSessions: (rows: unknown) => rows,
  SessionFilterMenu: () => null,
}));
vi.mock("@/features/files/FileSearchBar", () => ({ FileSearchBar: () => null, SEARCH_BAR: 0 }));
vi.mock("@/i18n/i18n", () => ({ useT: () => () => "" }));
vi.mock("@/ui/theme", () => ({ themedStyles: () => () => ({}), useColors: () => ({}) }));
vi.mock("@/ui/AnimationsPaused", () => ({ AnimationsPaused: "div" }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));

it("commits consecutive Android prepends immediately, even during a deletion", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const render = () => {
    act(() => root.render(<SessionsPage projectId="p" active onOpen={() => {}} />));
    expect(state.list.mock.lastCall?.[0]).toMatchObject({
      data: state.ids.map((id) => ({ id })),
      itemLayoutAnimation: undefined,
    });
  };
  try {
    render();
    state.ids.unshift("new");
    render();
    state.removing = { id: "old" };
    state.ids.unshift("newer");
    render();
    state.ids.pop();
    render();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

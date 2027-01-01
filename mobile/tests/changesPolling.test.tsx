import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import ChangesRoute from "@/app/changes";
import { sameGitStatus, useProjectGit, type GitStatus } from "@/features/connection/useProjectGit";

const mocks = vi.hoisted(() => ({
  command: vi.fn(),
  focused: true,
  params: { projectId: "proj-focus", worktreePath: "", harness: "" },
  projects: [
    {
      id: "proj-focus",
      name: "natsu",
      path: "/repo/natsu",
      branch: "main",
      defaultHarness: "claude",
    },
  ],
}));

vi.mock("expo-sqlite/kv-store", () => ({
  default: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
}));
vi.mock("@/features/connection/nativeLink", () => ({
  makeCommandId: () => "cmd-1",
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ command: mocks.command }),
  useConnectionState: () => ({}),
  useConnectionActions: () => ({ command: mocks.command }),
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ projects: mocks.projects }),
  useWorkspaceProjects: () => ({ projects: mocks.projects }),
}));
vi.mock("@/features/workspace/routing", () => ({
  projectForRoute: (projects: Array<{ id: string }>, id: string) =>
    projects.find((p) => p.id === id) ?? null,
}));
vi.mock("@/features/sessions/SessionScreen", () => ({
  PageBottomBlur: () => null,
  SheetLayout: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useSessionLayout: () => ({ pageTop: 0, bareBottom: 0, dockBottom: 0 }),
}));
vi.mock("@/features/files/FileTypeIcon", () => ({ FileTypeIcon: () => null }));
vi.mock("@/features/files/codeScreen", () => ({
  CodeHeaderTitle: ({ name, children }: { name: string; children?: ReactNode }) => (
    <div>
      {name}
      {children}
    </div>
  ),
  HeaderBlur: () => null,
  HeaderButton: () => null,
}));
vi.mock("@/features/changes/CommitSheet", () => ({ CommitSheet: () => null }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", () => ({
  LiquidView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-gesture-handler", () => ({
  GestureHandlerRootView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("expo-router", () => ({
  Redirect: () => null,
  router: { push: vi.fn(), back: vi.fn() },
  Stack: { Screen: () => null },
  useIsFocused: () => mocks.focused,
  useLocalSearchParams: () => mocks.params,
}));
vi.mock("expo-router/react-navigation", () => ({
  useHeaderHeight: () => 56,
}));
vi.mock("react-native", () => ({
  AppState: { currentState: "active" },
  Platform: {
    OS: "ios",
    select: <T,>(options: { ios?: T; default?: T }) => options.ios ?? options.default,
  },
  ActivityIndicator: () => <div />,
  Alert: { alert: vi.fn() },
  FlatList: ({
    data,
    renderItem,
    keyExtractor,
  }: {
    data: unknown[];
    renderItem: (info: { item: unknown; index: number }) => ReactNode;
    keyExtractor?: (item: unknown, index: number) => string;
  }) => (
    <div>
      {data.map((item, index) => (
        <div key={keyExtractor ? keyExtractor(item, index) : String(index)}>
          {renderItem({ item, index })}
        </div>
      ))}
    </div>
  ),
  Pressable: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
  StyleSheet: { hairlineWidth: 1, create: (styles: unknown) => styles },
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useColorScheme: () => "light",
}));

const sampleGitStatus = (overrides: Partial<GitStatus> = {}): GitStatus => ({
  branch: "main",
  files: 3,
  remote: true,
  upstream: true,
  defaultBranch: "main",
  ahead: 1,
  behind: 0,
  aheadOfDefault: 1,
  canGenerate: true,
  pr: { number: 42, url: "https://github.com/ChenRuoT/natsu/pull/42" },
  ...overrides,
});

describe("sameGitStatus & useProjectGit", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.command.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("compares every GitStatus field shallowly including pr", () => {
    const base = sampleGitStatus();
    expect(sameGitStatus(base, sampleGitStatus())).toBe(true);
    expect(sameGitStatus(sampleGitStatus({ pr: null }), sampleGitStatus({ pr: null }))).toBe(true);

    expect(sameGitStatus(base, sampleGitStatus({ branch: "feat" }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ files: 4 }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ remote: false }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ upstream: false }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ defaultBranch: "master" }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ ahead: 2 }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ behind: 1 }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ aheadOfDefault: 2 }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ canGenerate: false }))).toBe(false);
    expect(sameGitStatus(base, sampleGitStatus({ pr: null }))).toBe(false);
    expect(
      sameGitStatus(base, sampleGitStatus({ pr: { number: 43, url: base.pr!.url } })),
    ).toBe(false);
    expect(
      sameGitStatus(base, sampleGitStatus({ pr: { number: 42, url: "https://example.com/pr/42" } })),
    ).toBe(false);
  });

  it("reuses previous GitStatus reference and skips extra re-renders when polled status is unchanged", async () => {
    let renderCount = 0;
    const snapshots: Array<GitStatus | null> = [];
    mocks.command.mockImplementation(async () => sampleGitStatus());

    function Probe() {
      renderCount += 1;
      const { status } = useProjectGit("proj-git-poll-test", true);
      snapshots.push(status);
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<Probe />);
    });
    expect(mocks.command).toHaveBeenCalledTimes(1);
    const firstStatus = snapshots.at(-1);
    expect(firstStatus?.branch).toBe("main");
    const rendersAfterInitialPoll = renderCount;

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(snapshots.at(-1)).toBe(firstStatus);
    expect(renderCount).toBe(rendersAfterInitialPoll);

    mocks.command.mockImplementationOnce(async () => sampleGitStatus({ ahead: 2 }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(3);
    expect(snapshots.at(-1)?.ahead).toBe(2);
    expect(renderCount).toBe(rendersAfterInitialPoll + 1);

    await act(async () => {
      root.unmount();
    });
  });
});

describe("ChangesRoute focus gating", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.command.mockReset();
    mocks.focused = true;
    mocks.command.mockImplementation(async (method: string) => {
      if (method === "project.changes") {
        return { branch: "main", revision: "r1", files: [] };
      }
      if (method === "project.git") {
        return sampleGitStatus({ files: 0 });
      }
      return {};
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("stops project.changes and project.git polling when unfocused and resumes on refocus", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<ChangesRoute />);
    });
    expect(mocks.command).toHaveBeenCalledWith("project.changes", expect.objectContaining({ projectId: "proj-focus" }));
    expect(mocks.command).toHaveBeenCalledWith("project.git", expect.objectContaining({ projectId: "proj-focus" }));
    const callsWhileFocused = mocks.command.mock.calls.length;

    // Simulate pushing /diff on top of /changes -> route loses focus.
    mocks.focused = false;
    await act(async () => {
      root.render(<ChangesRoute />);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(callsWhileFocused);

    // Return from /diff -> route regains focus and immediately resumes polling.
    mocks.focused = true;
    await act(async () => {
      root.render(<ChangesRoute />);
    });
    expect(mocks.command.mock.calls.length).toBeGreaterThan(callsWhileFocused);

    await act(async () => {
      root.unmount();
    });
  });
});

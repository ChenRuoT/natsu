import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import ChangesRoute from "@/app/changes";
import { useProjectWorktrees } from "@/features/connection/useProjectWorktrees";
import {
  resetProjectChangesStore,
  useProjectChanges,
  type Changes,
} from "@/features/connection/useProjectChanges";
import {
  resetProjectGitStore,
  useProjectGit,
  type GitStatus,
} from "@/features/connection/useProjectGit";
import type { Project } from "@/features/workspace/types";

type AppStateListener = (state: string) => void;

const mocks = vi.hoisted(() => ({
  command: vi.fn(),
  connected: true,
  pairingFingerprint: "desktop-a",
  focused: true,
  appState: "active",
  appStateListeners: new Set<AppStateListener>(),
  routeParams: {
    projectId: "proj-1",
    worktreePath: undefined as string | undefined,
    harness: undefined as string | undefined,
  },
  projects: [
    {
      id: "proj-1",
      name: "Natsu",
      path: "/repo/natsu",
      branch: "main",
      defaultHarness: "codex",
      defaultModel: "gpt-5",
    },
  ] as Project[],
  push: vi.fn(),
  back: vi.fn(),
}));

vi.mock("expo-sqlite/kv-store", () => ({
  default: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
}));
vi.mock("@/features/connection/ConnectionProvider", () => {
  const value = () => ({
    command: mocks.command,
    connected: mocks.connected,
    pairing: mocks.pairingFingerprint
      ? { desktop: { fingerprint: mocks.pairingFingerprint } }
      : null,
  });
  return {
    useConnection: value,
    useConnectionState: value,
    useConnectionActions: value,
  };
});
vi.mock("@/features/connection/nativeLink", () => ({
  makeCommandId: () => "cmd-1",
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ projects: mocks.projects }),
  useWorkspaceProjects: () => ({ projects: mocks.projects }),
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
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  },
  FadeIn: { duration: () => ({}) },
}));
vi.mock("expo-router", () => ({
  Redirect: () => null,
  router: { push: mocks.push, back: mocks.back },
  Stack: { Screen: () => null },
  useIsFocused: () => mocks.focused,
  useLocalSearchParams: () => mocks.routeParams,
}));
vi.mock("expo-router/react-navigation", () => ({
  useHeaderHeight: () => 0,
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return mocks.appState;
    },
    addEventListener: (_event: string, listener: AppStateListener) => {
      mocks.appStateListeners.add(listener);
      return {
        remove: () => {
          mocks.appStateListeners.delete(listener);
        },
      };
    },
  },
  Platform: {
    OS: "ios",
    select: <T,>(options: { ios?: T; default?: T }) => options.ios ?? options.default,
  },
  ActivityIndicator: () => <div data-loading="true" />,
  Alert: { alert: vi.fn() },
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityRole,
    accessibilityLabel,
    accessibilityState,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean };
  }) => accessibilityRole === "checkbox" ? (
    <span data-role={accessibilityRole} aria-label={accessibilityLabel}
      onClick={(event) => {
        event.stopPropagation();
        if (!disabled) onPress?.();
      }}>{children}</span>
  ) : accessibilityState?.expanded !== undefined ? (
    <div data-role={accessibilityRole} aria-expanded={accessibilityState.expanded}
      onClick={disabled ? undefined : onPress}>{children}</div>
  ) : (
    <button
      data-role={accessibilityRole}
      aria-label={accessibilityLabel}
      disabled={disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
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
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  StyleSheet: { create: (styles: unknown) => styles },
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useColorScheme: () => "light",
}));

function makeChanges(revision: string, staged = false, worktreePath?: string): Changes {
  return {
    branch: "main",
    revision,
    ...(worktreePath ? { worktreePath } : {}),
    files: [
      {
        relative: "src/app.ts",
        status: "modified",
        additions: 3,
        deletions: 1,
        staged,
        unstaged: !staged,
        hasDiff: true,
      },
    ],
  };
}

function makeGitStatus(files: number, ahead = 0): GitStatus {
  return {
    branch: "main",
    files,
    remote: true,
    upstream: true,
    defaultBranch: "main",
    ahead,
    behind: 0,
    aheadOfDefault: ahead,
    canGenerate: true,
    pr: null,
  };
}

function emitAppState(next: string) {
  mocks.appState = next;
  for (const listener of mocks.appStateListeners) {
    listener(next);
  }
}

describe("focus-aware shared polling store", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.useFakeTimers();
    resetProjectChangesStore();
    resetProjectGitStore();
    mocks.command.mockReset();
    mocks.connected = true;
    mocks.push.mockReset();
    mocks.back.mockReset();
    mocks.pairingFingerprint = "desktop-a";
    mocks.focused = true;
    mocks.appState = "active";
    mocks.appStateListeners.clear();
    mocks.routeParams = {
      projectId: "proj-1",
      worktreePath: undefined,
      harness: undefined,
    };
  });

  afterEach(() => {
    resetProjectChangesStore();
    resetProjectGitStore();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("distinguishes no measurement, a pending read, a clean tree, plain folders and failures", async () => {
    const root = createRoot(document.createElement("div"));
    let observed!: ReturnType<typeof useProjectChanges>;
    function Probe({ enabled }: { enabled: boolean }) {
      observed = useProjectChanges("proj-1", enabled);
      return null;
    }
    let resolve!: (value: Changes) => void;
    mocks.command.mockReturnValueOnce(new Promise<Changes>((done) => { resolve = done; }));
    await act(async () => root.render(<Probe enabled={false} />));
    expect(observed.status).toBe("unmeasured");
    await act(async () => root.render(<Probe enabled />));
    expect(observed.status).toBe("loading");
    await act(async () => resolve(makeChanges("a")));
    expect(observed.status).toBe("changed");
    await act(async () => emitAppState("background"));
    expect(observed.status).toBe("stale");
    mocks.command.mockRejectedValueOnce(new Error("git failed"));
    await act(async () => emitAppState("active"));
    expect(observed.status).toBe("stale");
    expect(observed.error).toBe("git failed");
    const unchanged = { branch: "", files: [], revision: "same" };
    for (const [repository, status] of [[undefined, "unmeasured"], [false, "plain"], [true, "clean"]] as const) {
      mocks.command.mockResolvedValueOnce({ ...unchanged, repository });
      await act(async () => observed.reload());
      expect(observed.status).toBe(status);
    }
    mocks.pairingFingerprint = "desktop-b";
    mocks.command.mockRejectedValueOnce(new Error("not accessible"));
    await act(async () => root.render(<Probe enabled />));
    expect(observed.status).toBe("failed");
    expect(observed.result).toBeNull();
    await act(async () => root.unmount());
  });

  it("keeps a previously clean result stale across reconnect until a valid new measurement", async () => {
    const root = createRoot(document.createElement("div"));
    let observed!: ReturnType<typeof useProjectChanges>;
    function Probe() {
      observed = useProjectChanges("proj-1", true);
      return null;
    }
    mocks.command.mockResolvedValueOnce({ branch: "main", files: [] })
      .mockResolvedValueOnce({ branch: "main" }).mockResolvedValueOnce(makeChanges("reconnected"));
    await act(async () => root.render(<Probe />));
    expect(observed.status).toBe("clean");
    mocks.connected = false;
    await act(async () => root.render(<Probe />));
    expect(observed.status).toBe("stale");
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(mocks.command).toHaveBeenCalledTimes(1);
    mocks.connected = true;
    await act(async () => root.render(<Probe />));
    expect(observed.status).toBe("stale");
    expect(observed.error).toBeTruthy();
    await act(async () => observed.reload());
    expect(observed.status).toBe("changed");
    expect(mocks.command).toHaveBeenCalledTimes(3);
    await act(async () => root.unmount());
  });

  it("discards a pre-background response and rechecks before claiming a checkout is clean", async () => {
    const root = createRoot(document.createElement("div"));
    let observed!: ReturnType<typeof useProjectChanges>;
    function Probe() {
      observed = useProjectChanges("proj-1", true);
      return null;
    }
    let resolve!: (value: Changes) => void;
    mocks.command.mockReturnValueOnce(new Promise<Changes>((done) => { resolve = done; }))
      .mockResolvedValueOnce(makeChanges("latest"));
    await act(async () => root.render(<Probe />));
    await act(async () => emitAppState("background"));
    await act(async () => emitAppState("active"));
    expect(mocks.command).toHaveBeenCalledTimes(1);
    await act(async () => resolve({ branch: "main", files: [] }));
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(observed.status).toBe("changed");
    expect(observed.result?.revision).toBe("latest");
    await act(async () => root.unmount());
  });

  it("scopes a cached worktree path to the paired computer and ignores late list replies", async () => {
    const root = createRoot(document.createElement("div"));
    let observed!: ReturnType<typeof useProjectWorktrees>;
    function Probe() {
      observed = useProjectWorktrees("proj-1");
      return null;
    }
    const old = [{ name: "same", path: "/a" }];
    let resolve!: (value: unknown) => void;
    mocks.command.mockResolvedValueOnce({ worktrees: old })
      .mockReturnValueOnce(new Promise((done) => { resolve = done; }))
      .mockResolvedValueOnce({ worktrees: [] });
    await act(async () => root.render(<Probe />));
    expect(observed.worktrees).toEqual(old);
    mocks.pairingFingerprint = "desktop-b";
    await act(async () => root.render(<Probe />));
    expect(observed.worktrees).toEqual([]);
    expect(observed.current).toBeUndefined();
    mocks.pairingFingerprint = "desktop-c";
    await act(async () => root.render(<Probe />));
    await act(async () => resolve({ worktrees: old }));
    expect(observed.worktrees).toEqual([]);
    expect(observed.current).toBe(true);
    await act(async () => root.unmount());
  });

  it("deduplicates project.changes polling across multiple mounted hooks for the same (projectId, worktreePath) and fans out updates", async () => {
    let pollCount = 0;
    mocks.command.mockImplementation(async (method: string) => {
      if (method === "project.changes") {
        pollCount += 1;
        return makeChanges(`rev-${pollCount}`, false, "/wt/feature");
      }
      throw new Error(`unexpected method ${method}`);
    });

    const observed = {
      a: null as Changes | null,
      b: null as Changes | null,
      c: null as Changes | null,
    };

    function SubscriberA() {
      observed.a = useProjectChanges("proj-1", true, "/wt/feature").result;
      return null;
    }
    function SubscriberB() {
      observed.b = useProjectChanges("proj-1", true, "/wt/feature").result;
      return null;
    }
    function UnfocusedSubscriberC() {
      observed.c = useProjectChanges("proj-1", false, "/wt/feature").result;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <>
          <SubscriberA />
          <SubscriberB />
          <UnfocusedSubscriberC />
        </>,
      );
    });

    // Only 1 initial RPC despite 3 mounted hooks (2 active + 1 unfocused).
    expect(mocks.command).toHaveBeenCalledTimes(1);
    expect(observed.a?.revision).toBe("rev-1");
    expect(observed.b?.revision).toBe("rev-1");
    expect(observed.c?.revision).toBe("rev-1");

    // Advancing 10 seconds triggers exactly 1 additional RPC and fans out to all 3.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(observed.a?.revision).toBe("rev-2");
    expect(observed.b?.revision).toBe("rev-2");
    expect(observed.c?.revision).toBe("rev-2");

    await act(async () => {
      root.unmount();
    });
  });

  it("deduplicates project.git polling across multiple mounted hooks and keeps reference when unchanged", async () => {
    let calls = 0;
    mocks.command.mockImplementation(async () => {
      calls += 1;
      return makeGitStatus(calls === 1 ? 2 : 2, calls === 3 ? 1 : 0);
    });

    const observed = {
      first: null as GitStatus | null,
      second: null as GitStatus | null,
      renderCountA: 0,
    };

    function GitA() {
      observed.renderCountA += 1;
      observed.first = useProjectGit("proj-1", true).status;
      return null;
    }
    function GitB() {
      observed.second = useProjectGit("proj-1", true).status;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <>
          <GitA />
          <GitB />
        </>,
      );
    });

    expect(mocks.command).toHaveBeenCalledTimes(1);
    const snapshot1 = observed.first;
    expect(snapshot1?.files).toBe(2);
    expect(observed.second).toBe(snapshot1);
    const rendersAfterFirst = observed.renderCountA;

    // Poll 2 returns identical GitStatus: only 1 RPC, no extra render, same reference.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(observed.first).toBe(snapshot1);
    expect(observed.renderCountA).toBe(rendersAfterFirst);

    // Poll 3 returns changed ahead count: fans out to both subscribers.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(3);
    expect(observed.first?.ahead).toBe(1);
    expect(observed.second?.ahead).toBe(1);

    await act(async () => {
      root.unmount();
    });
  });

  it("pauses both project.changes and project.git polling when /changes loses focus (e.g. /diff pushed) and refreshes immediately on refocus", async () => {
    let changesRev = 0;
    let gitCalls = 0;
    mocks.command.mockImplementation(async (method: string) => {
      if (method === "project.changes") {
        changesRev += 1;
        return makeChanges(`rev-${changesRev}`);
      }
      if (method === "project.git") {
        gitCalls += 1;
        return makeGitStatus(1, gitCalls);
      }
      throw new Error(`unexpected method ${method}`);
    });

    const host = document.createElement("div");
    const root = createRoot(host);
    mocks.focused = true;
    await act(async () => {
      root.render(<ChangesRoute />);
    });

    expect(changesRev).toBe(1);
    expect(gitCalls).toBe(1);
    expect(host.textContent).toContain("app.ts");

    // Simulate pushing /diff over /changes -> /changes loses focus.
    mocks.focused = false;
    await act(async () => {
      root.render(<ChangesRoute />);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    // Zero new requests while unfocused!
    expect(changesRev).toBe(1);
    expect(gitCalls).toBe(1);

    // Simulate returning from /diff to /changes -> cached files stay visible and immediate refresh triggers.
    mocks.focused = true;
    await act(async () => {
      root.render(<ChangesRoute />);
    });
    expect(host.textContent).toContain("app.ts");
    expect(changesRev).toBe(2);
    expect(gitCalls).toBe(2);

    // Single 10s polling loop resumes.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(changesRev).toBe(3);
    expect(gitCalls).toBe(3);

    await act(async () => {
      root.unmount();
    });
  });

  it("fans out reloaded changes from ChangesView stage action to unfocused subscribers on the same working copy", async () => {
    let staged = false;
    mocks.command.mockImplementation(async (method: string) => {
      if (method === "project.changes") {
        return makeChanges(staged ? "rev-staged" : "rev-unstaged", staged);
      }
      if (method === "project.git") {
        return makeGitStatus(1);
      }
      if (method === "project.gitAction") {
        staged = true;
        return {};
      }
      throw new Error(`unexpected method ${method}`);
    });

    const underlying = { changes: null as Changes | null };
    function UnderlyingProjectProbe() {
      // Unfocused ProjectScreen underneath /changes modal
      underlying.changes = useProjectChanges("proj-1", false).result;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    mocks.focused = true;
    await act(async () => {
      root.render(
        <>
          <UnderlyingProjectProbe />
          <ChangesRoute />
        </>,
      );
    });

    expect(underlying.changes?.revision).toBe("rev-unstaged");
    expect(underlying.changes?.files[0]?.staged).toBe(false);

    // Trigger "Stage All" in ChangesView -> runs gitAction and calls onChanged (changes.reload()).
    const stageAllButton = host.querySelector('button[aria-label="Stage All"]') as HTMLButtonElement | null;
    expect(stageAllButton).not.toBeNull();
    await act(async () => {
      stageAllButton?.click();
    });

    expect(underlying.changes?.revision).toBe("rev-staged");
    expect(underlying.changes?.files[0]?.staged).toBe(true);

    await act(async () => {
      root.unmount();
    });
  });

  it("coalesces reload() while an RPC is already in flight so at most one RPC runs at a time", async () => {
    const resolvers: Array<(value: Changes) => void> = [];
    mocks.command.mockImplementation(
      () =>
        new Promise<Changes>((resolve) => {
          resolvers.push(resolve);
        }),
    );

    const probe = {
      reload: null as (() => void) | null,
      latest: null as Changes | null,
    };

    function Probe() {
      const state = useProjectChanges("proj-1", true);
      probe.reload = state.reload;
      probe.latest = state.result;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<Probe />);
    });

    expect(mocks.command).toHaveBeenCalledTimes(1);

    // Calling reload while first RPC is still in flight does NOT start a concurrent RPC.
    await act(async () => {
      probe.reload?.();
      probe.reload?.();
    });
    expect(mocks.command).toHaveBeenCalledTimes(1);

    // Resolving first RPC kicks off exactly one follow-up fetch.
    await act(async () => {
      resolvers[0](makeChanges("rev-1"));
      await Promise.resolve();
    });
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(probe.latest?.revision).toBe("rev-1");

    await act(async () => {
      resolvers[1](makeChanges("rev-2"));
      await Promise.resolve();
    });
    expect(probe.latest?.revision).toBe("rev-2");

    await act(async () => {
      root.unmount();
    });
  });

  it("resets displayed state cleanly when switching worktreePath or desktop pairing", async () => {
    mocks.command.mockImplementation(async (_method: string, params?: { worktreePath?: string }) =>
      makeChanges(
        `${mocks.pairingFingerprint}:${params?.worktreePath ?? "root"}`,
        false,
        params?.worktreePath,
      ),
    );

    const observed = { result: null as Changes | null };
    function Probe({ worktreePath }: { worktreePath?: string }) {
      observed.result = useProjectChanges("proj-1", true, worktreePath).result;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<Probe worktreePath="/wt/a" />);
    });
    expect(observed.result?.revision).toBe("desktop-a:/wt/a");

    // Switch worktreePath -> switches to /wt/b cache & fetches /wt/b.
    await act(async () => {
      root.render(<Probe worktreePath="/wt/b" />);
    });
    expect(observed.result?.revision).toBe("desktop-a:/wt/b");

    // Switch desktop pairing -> does not reuse desktop-a's cached snapshot.
    mocks.pairingFingerprint = "desktop-b";
    await act(async () => {
      root.render(<Probe worktreePath="/wt/b" />);
    });
    expect(observed.result?.revision).toBe("desktop-b:/wt/b");

    await act(async () => {
      root.unmount();
    });
  });

  it("suppresses polling in background and refreshes only focused subscriptions on foreground return", async () => {
    let focusedCalls = 0;
    let blurredCalls = 0;
    mocks.command.mockImplementation(async (_method: string, params?: { projectId: string }) => {
      if (params?.projectId === "proj-focused") {
        focusedCalls += 1;
        return makeChanges(`focused-${focusedCalls}`);
      }
      blurredCalls += 1;
      return makeChanges(`blurred-${blurredCalls}`);
    });

    function Screen({ projectId, enabled }: { projectId: string; enabled: boolean }) {
      useProjectChanges(projectId, enabled);
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <>
          <Screen projectId="proj-focused" enabled />
          <Screen projectId="proj-blurred" enabled={false} />
        </>,
      );
    });
    expect(focusedCalls).toBe(1);
    expect(blurredCalls).toBe(0);

    // Move app to background -> no polling even after 30s.
    await act(async () => {
      emitAppState("background");
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(focusedCalls).toBe(1);
    expect(blurredCalls).toBe(0);

    // Return app to foreground -> immediate refresh for focused screen only.
    await act(async () => {
      emitAppState("active");
    });
    expect(focusedCalls).toBe(2);
    expect(blurredCalls).toBe(0);

    await act(async () => {
      root.unmount();
    });
  });

  it("preserves legacy desktop worktreePath mismatch error semantics", async () => {
    mocks.command.mockResolvedValue({
      branch: "main",
      files: [],
      // Legacy desktop omits worktreePath even when requested.
    });

    let errorText: string | null = null;
    function Probe() {
      errorText = useProjectChanges("proj-1", true, "/wt/feature").error;
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<Probe />);
    });

    expect(errorText).toContain("Update or reload Natsu");

    await act(async () => {
      root.unmount();
    });
  });
});

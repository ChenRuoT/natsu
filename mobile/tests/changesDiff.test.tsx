import { act, useSyncExternalStore, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ChangesView } from "@/features/changes/ChangesView";
import { DiffScreen } from "@/features/changes/DiffScreen";
import { sameChanges, useProjectChanges, type Changes } from "@/features/connection/useProjectChanges";
import type { GitStatus } from "@/features/connection/useProjectGit";
import type { ChangedFile, FileDiffResponse } from "@/features/workspace/types";

const mocks = vi.hoisted(() => {
  let gitStatus: GitStatus | null = null;
  const gitListeners = new Set<() => void>();
  return {
    command: vi.fn(),
    push: vi.fn(),
    back: vi.fn(),
    gitRun: vi.fn(async () => ({})),
    gitReload: vi.fn(),
    measureBar: undefined as undefined | ((event: {nativeEvent: {layout: {height: number}}}) => void),
    padding: 0,
    mask: 0,
    fileIconRenders: new Map<string, number>(),
    flatListProps: null as null | {
      data: unknown[];
      initialNumToRender?: number;
      keyExtractor?: (item: unknown, index: number) => string;
    },
    codeViewProps: null as null | { rows: unknown[]; palette?: string[]; resetKey: string },
    getGitStatus: () => gitStatus,
    subscribeGitStatus: (listener: () => void) => {
      gitListeners.add(listener);
      return () => gitListeners.delete(listener);
    },
    setGitStatus: (next: GitStatus | null) => {
      gitStatus = next;
      for (const listener of gitListeners) listener();
    },
  };
});

vi.mock("expo-sqlite/kv-store", () => ({
  default: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ command: mocks.command }),
  useConnectionState: () => ({}),
  useConnectionActions: () => ({ command: mocks.command }),
}));
vi.mock("@/features/connection/useProjectGit", () => ({
  useProjectGit: () => {
    const status = useSyncExternalStore(mocks.subscribeGitStatus, mocks.getGitStatus);
    return { status, error: null, reload: mocks.gitReload, run: mocks.gitRun };
  },
}));
vi.mock("@/features/sessions/SessionScreen", () => ({
  PageBottomBlur: () => null,
  useSessionLayout: () => ({ pageTop: 0, bareBottom: 0, dockBottom: 0 }),
}));
vi.mock("@/features/files/FileTypeIcon", () => ({
  FileTypeIcon: ({ name }: { name: string }) => {
    mocks.fileIconRenders.set(name, (mocks.fileIconRenders.get(name) ?? 0) + 1);
    return null;
  },
}));
vi.mock("@/features/files/CodeView", () => ({
  CodeView: (props: { rows: unknown[]; palette?: string[]; resetKey: string }) => {
    mocks.codeViewProps = props;
    return <pre data-code-view>{JSON.stringify(props.rows)}</pre>;
  },
}));
vi.mock("@/features/files/codeScreen", () => ({
  CodeHeaderTitle: ({ name, children }: { name: string; children?: ReactNode }) => (
    <div>
      {name}
      {children}
    </div>
  ),
  HeaderBlur: () => null,
  HeaderButton: () => null,
  useWrapPreference: () => [false, vi.fn()],
}));
vi.mock("@/features/changes/CommitSheet", () => ({
  CommitSheet: ({ isPresented }: { isPresented: boolean }) => (
    <div data-commit-sheet={isPresented ? "open" : "closed"} />
  ),
}));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: ({ height }: { height: number }) => { mocks.mask = height; return null; } }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", () => ({
  LiquidView: ({
    children,
    onPress,
    accessibilityLabel,
    disabled,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    disabled?: boolean;
  }) => (
    <button
      data-liquid-bar="true"
      aria-label={accessibilityLabel}
      disabled={disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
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
  router: { push: mocks.push, back: mocks.back },
  Stack: { Screen: () => null },
}));
vi.mock("react-native", () => ({
  AppState: { currentState: "active" },
  Platform: {
    OS: "ios",
    select: <T,>(options: { ios?: T; default?: T }) => options.ios ?? options.default,
  },
  ActivityIndicator: () => <div data-loading="true" />,
  Alert: { alert: vi.fn() },
  FlatList: ({
    contentContainerStyle,
    data,
    renderItem,
    keyExtractor,
    initialNumToRender = 10,
  }: {
    contentContainerStyle: {paddingBottom: number}[];
    data: unknown[];
    renderItem: (info: { item: unknown; index: number }) => ReactNode;
    keyExtractor?: (item: unknown, index: number) => string;
    initialNumToRender?: number;
  }) => {
    mocks.padding = contentContainerStyle[1].paddingBottom;
    mocks.flatListProps = { data, initialNumToRender, keyExtractor };
    const visible = data.slice(0, initialNumToRender);
    return (
      <div data-flatlist="true">
        {visible.map((item, index) => (
          <div key={keyExtractor ? keyExtractor(item, index) : String(index)}>
            {renderItem({ item, index })}
          </div>
        ))}
      </div>
    );
  },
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
    accessibilityState?: { expanded?: boolean; disabled?: boolean };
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
      aria-disabled={accessibilityState?.disabled}
      disabled={disabled}
      onClick={(event) => {
        event.stopPropagation();
        onPress?.();
      }}
    >
      {children}
    </button>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  StyleSheet: { hairlineWidth: 1, create: (styles: unknown) => styles },
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  View: ({ children, onLayout }: { children?: ReactNode; onLayout?: typeof mocks.measureBar }) => {
    if (onLayout) mocks.measureBar = onLayout;
    return <div>{children}</div>;
  },
  useColorScheme: () => "light",
}));

describe("sameChanges & useProjectChanges", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.command.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("compares by revision when present and by shallow metadata otherwise without JSON.stringify", () => {
    const stringifySpy = vi.spyOn(JSON, "stringify");
    const base: Changes = {
      branch: "main",
      revision: "abc123",
      files: [
        {
          relative: "src/a.ts",
          status: "modified",
          additions: 2,
          deletions: 1,
          staged: false,
          unstaged: true,
          hasDiff: true,
        },
      ],
    };
    expect(sameChanges(base, { ...base, files: [] })).toBe(true);
    expect(sameChanges(base, { ...base, revision: "def456" })).toBe(false);

    const legacyA: Changes = {
      branch: "main",
      files: [
        {
          relative: "src/a.ts",
          status: "modified",
          additions: 2,
          deletions: 1,
          staged: false,
          unstaged: true,
          lines: [{ kind: "add", text: "x", oldNumber: null, newNumber: 1 }],
        },
      ],
    };
    const legacySame: Changes = {
      branch: "main",
      files: [{ ...legacyA.files[0] }],
    };
    const legacyChanged: Changes = {
      branch: "main",
      files: [{ ...legacyA.files[0], additions: 3 }],
    };
    expect(sameChanges(legacyA, legacySame)).toBe(true);
    expect(sameChanges(legacyA, legacyChanged)).toBe(false);
    expect(sameChanges(legacyA, {
      ...legacyA,
      files: [{ ...legacyA.files[0], lines: [{ kind: "add", text: "y", oldNumber: null, newNumber: 1 }] }],
    })).toBe(false);
    expect(stringifySpy).not.toHaveBeenCalled();
    stringifySpy.mockRestore();
  });

  it("reuses previous Changes reference on poll when revision is unchanged without calling JSON.stringify", async () => {
    const stringifySpy = vi.spyOn(JSON, "stringify");
    const snapshots: Array<Changes | null> = [];
    mocks.command.mockImplementation(async () => ({
      branch: "main",
      revision: "rev-1",
      files: [
        {
          relative: "src/a.ts",
          status: "modified",
          additions: 1,
          deletions: 0,
          staged: false,
          unstaged: true,
          hasDiff: true,
        },
      ],
    }));

    function Probe() {
      const { result } = useProjectChanges("proj-poll-test", true);
      snapshots.push(result);
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<Probe />);
    });
    expect(mocks.command).toHaveBeenCalledWith("project.changes", {
      projectId: "proj-poll-test",
      supportsFileDiff: true,
    });
    const firstResult = snapshots.at(-1);
    expect(firstResult?.revision).toBe("rev-1");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(mocks.command).toHaveBeenCalledTimes(2);
    expect(snapshots.at(-1)).toBe(firstResult);
    expect(stringifySpy).not.toHaveBeenCalled();

    await act(async () => {
      root.unmount();
    });
    stringifySpy.mockRestore();
  });
});

describe("ChangesView", () => {
  beforeEach(() => {
    mocks.push.mockReset();
    mocks.gitRun.mockReset().mockResolvedValue({});
    mocks.gitReload.mockReset();
    mocks.fileIconRenders.clear();
    mocks.flatListProps = null;
    mocks.setGitStatus(null);
  });

  it("enables openable files via hasDiff/lines fallback, disables deleted files, and routes with file identifiers", async () => {
    const files: ChangedFile[] = [
      {
        relative: "src/openable.ts",
        status: "modified",
        additions: 3,
        deletions: 1,
        staged: true,
        unstaged: false,
        hasDiff: true,
      },
      {
        relative: "src/deleted.ts",
        status: "deleted",
        additions: 0,
        deletions: 5,
        staged: false,
        unstaged: true,
        hasDiff: false,
      },
      {
        relative: "src/legacy.ts",
        status: "modified",
        additions: 1,
        deletions: 0,
        staged: false,
        unstaged: true,
        lines: [{ kind: "add", text: "hi", oldNumber: null, newNumber: 1 }],
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ChangesView
          projectId="proj-1"
          worktreePath="/wt/a"
          active
          files={files}
          onChanged={vi.fn()}
        />,
      );
    });

    const buttons = Array.from(host.querySelectorAll('button[data-role="button"]'));
    const openableBtn = buttons.find((b) => b.textContent?.includes("openable.ts")) as
      | HTMLButtonElement
      | undefined;
    const deletedBtn = buttons.find((b) => b.textContent?.includes("deleted.ts")) as
      | HTMLButtonElement
      | undefined;
    const legacyBtn = buttons.find((b) => b.textContent?.includes("legacy.ts")) as
      | HTMLButtonElement
      | undefined;

    expect(openableBtn?.disabled).toBe(false);
    expect(deletedBtn?.disabled).toBe(true);
    expect(legacyBtn?.disabled).toBe(false);

    await act(async () => {
      openableBtn?.click();
    });
    expect(mocks.push).toHaveBeenCalledWith({
      pathname: "/diff",
      params: expect.objectContaining({
        id: expect.any(String),
        projectId: "proj-1",
        path: "src/openable.ts",
        worktreePath: "/wt/a",
        staged: "1",
      }),
    });

    await act(async () => {
      root.unmount();
    });
  });

  it("keeps the final file above the floating action and its fade as text scales", async () => {
    const root = createRoot(document.createElement("div"));
    const files: ChangedFile[] = [{
      relative: "file.ts", status: "modified", additions: 1, deletions: 0, staged: false, unstaged: true,
    }];
    try {
      await act(async () => root.render(<ChangesView projectId="p" active files={files} onChanged={vi.fn()} />));
      expect([mocks.padding, mocks.mask]).toEqual([66, 66]);
      act(() => mocks.measureBar!({ nativeEvent: { layout: { height: 85.5 } } }));
      expect([mocks.padding, mocks.mask]).toEqual([102, 102]);
      act(() => mocks.measureBar!({ nativeEvent: { layout: { height: 50 } } }));
      expect([mocks.padding, mocks.mask]).toEqual([66, 66]);
    } finally {
      act(() => root.unmount());
    }
  });

  it("virtualizes 500+ files via FlatList so initial mount only renders the initial viewport window", async () => {
    const files: ChangedFile[] = Array.from({ length: 520 }, (_, i) => ({
      relative: `src/file-${i}.ts`,
      status: "modified",
      additions: 1,
      deletions: 0,
      staged: i < 20,
      unstaged: i >= 20,
      hasDiff: true,
    }));

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ChangesView projectId="proj-big" active files={files} onChanged={vi.fn()} />,
      );
    });

    expect(host.querySelector('[data-flatlist="true"]')).not.toBeNull();
    // 2 section headers + 520 files = 522 flat rows total in data.
    expect(mocks.flatListProps?.data).toHaveLength(522);
    // Only initialNumToRender rows (header + first 15 files) should mount initially.
    const mountedFileCheckboxes = host.querySelectorAll('[data-role="checkbox"]');
    expect(mountedFileCheckboxes.length).toBeLessThan(25);
    expect(mountedFileCheckboxes.length).toBeGreaterThan(0);

    await act(async () => {
      root.unmount();
    });
  });

  it("avoids O(N) FileChange re-renders on single-file stage toggle and git status updates", async () => {
    const files: ChangedFile[] = Array.from({ length: 10 }, (_, i) => ({
      relative: `src/item-${i}.ts`,
      status: "modified",
      additions: i + 1,
      deletions: 0,
      staged: false,
      unstaged: true,
      hasDiff: true,
    }));
    const onChanged = vi.fn();

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ChangesView projectId="proj-memo" active files={files} onChanged={onChanged} />,
      );
    });

    // Each visible file rendered once on initial mount.
    for (let i = 0; i < 10; i++) {
      expect(mocks.fileIconRenders.get(`item-${i}.ts`)).toBe(1);
    }

    // Git status update (ahead count / PR metadata) should NOT re-render any FileChange row.
    await act(async () => {
      mocks.setGitStatus({
        branch: "main",
        files: 10,
        remote: true,
        upstream: true,
        defaultBranch: "main",
        ahead: 3,
        behind: 0,
        aheadOfDefault: 3,
        canGenerate: true,
        pr: { number: 99, url: "https://github.com/ChenRuoT/natsu/pull/99" },
      });
    });
    for (let i = 0; i < 10; i++) {
      expect(mocks.fileIconRenders.get(`item-${i}.ts`)).toBe(1);
    }

    // Toggle a single middle file (item-5.ts): untouched rows keep render count = 1.
    const targetCheckbox = host.querySelector(
      '[data-role="checkbox"][aria-label*="item-5.ts"]',
    ) as HTMLElement | null;
    expect(targetCheckbox).not.toBeNull();
    await act(async () => {
      targetCheckbox?.click();
    });

    expect(mocks.gitRun).toHaveBeenCalledWith({
      action: "stage",
      paths: ["src/item-5.ts"],
    });
    expect(onChanged).toHaveBeenCalled();

    // Untouched rows (not first/last boundary affected) did not re-render.
    for (const idx of [0, 1, 2, 3, 4, 6, 7, 8, 9]) {
      expect(mocks.fileIconRenders.get(`item-${idx}.ts`)).toBe(1);
    }
    // Toggled file moved to Staged section (initial mount + optimistic mark + settled mark).
    expect(mocks.fileIconRenders.get("item-5.ts")).toBe(3);

    await act(async () => {
      root.unmount();
    });
  });

  it("supports section collapse/expand, stage all/unstage all, empty/error states, and opening CommitSheet", async () => {
    const files: ChangedFile[] = [
      {
        relative: "src/alpha.ts",
        status: "added",
        additions: 4,
        deletions: 0,
        staged: true,
        unstaged: false,
        hasDiff: true,
      },
      {
        relative: "src/beta.ts",
        status: "modified",
        additions: 2,
        deletions: 1,
        staged: false,
        unstaged: true,
        hasDiff: true,
      },
    ];
    const onChanged = vi.fn();

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ChangesView projectId="proj-interact" active files={files} onChanged={onChanged} />,
      );
    });

    // Collapse the Staged section -> alpha.ts is hidden while beta.ts stays visible.
    const buttons = () => Array.from(host.querySelectorAll('[data-role="button"]'));
    const stagedHeader = buttons().find((b) => b.textContent?.includes("Staged Changes")) as
      | HTMLElement
      | undefined;
    expect(host.textContent).toContain("alpha.ts");
    await act(async () => {
      stagedHeader?.click();
    });
    expect(host.textContent).not.toContain("alpha.ts");
    expect(host.textContent).toContain("beta.ts");

    // Expand Staged section again -> alpha.ts reappears.
    await act(async () => {
      const header = buttons().find((b) => b.textContent?.includes("Staged Changes")) as
        | HTMLElement
        | undefined;
      header?.click();
    });
    expect(host.textContent).toContain("alpha.ts");

    // Click bottom commit bar -> opens CommitSheet.
    expect(host.querySelector('[data-commit-sheet="closed"]')).not.toBeNull();
    const commitBar = host.querySelector('button[data-liquid-bar="true"]') as
      | HTMLButtonElement
      | null;
    await act(async () => {
      commitBar?.click();
    });
    expect(host.querySelector('[data-commit-sheet="open"]')).not.toBeNull();

    // Click Stage All on Changes section header -> calls git.run({ action: "stageAll" }).
    const stageAllBtn = host.querySelector(
      'button[data-role="button"][aria-label="Stage All"]',
    ) as HTMLButtonElement | null;
    await act(async () => {
      stageAllBtn?.click();
    });
    expect(mocks.gitRun).toHaveBeenCalledWith({ action: "stageAll" });

    // Click Unstage All on Staged section header -> calls git.run({ action: "unstageAll" }).
    const unstageAllBtn = host.querySelector(
      'button[data-role="button"][aria-label="Unstage All"]',
    ) as HTMLButtonElement | null;
    await act(async () => {
      unstageAllBtn?.click();
    });
    expect(mocks.gitRun).toHaveBeenCalledWith({ action: "unstageAll" });

    // Render empty + error state.
    await act(async () => {
      root.render(
        <ChangesView
          projectId="proj-interact"
          active
          files={[]}
          error="Desktop offline"
          onChanged={onChanged}
        />,
      );
    });
    expect(host.textContent).toContain("Desktop offline");
    expect(host.querySelectorAll('[data-role="checkbox"]')).toHaveLength(0);

    await act(async () => {
      root.unmount();
    });
  });
});

describe("DiffScreen", () => {
  beforeEach(() => {
    mocks.command.mockReset();
    mocks.codeViewProps = null;
  });

  it("loads single-file diff on demand via project.fileDiff when lines are absent", async () => {
    let resolveDiff!: (value: FileDiffResponse) => void;
    mocks.command.mockReturnValue(
      new Promise<FileDiffResponse>((resolve) => {
        resolveDiff = resolve;
      }),
    );

    const file: ChangedFile = {
      relative: "src/app.ts",
      status: "modified",
      additions: 1,
      deletions: 1,
      staged: false,
      unstaged: true,
      hasDiff: true,
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <DiffScreen
          file={file}
          projectId="proj-1"
          path="src/app.ts"
          worktreePath="/wt/a"
          staged={false}
        />,
      );
    });

    expect(host.querySelector('[data-loading="true"]')).not.toBeNull();
    expect(mocks.command).toHaveBeenCalledWith("project.fileDiff", {
      projectId: "proj-1",
      path: "src/app.ts",
      worktreePath: "/wt/a",
      staged: false,
    });

    await act(async () => {
      resolveDiff({
        relative: "src/app.ts",
        status: "modified",
        palette: ["#ff0000"],
        lines: [
          { kind: "hunk", text: "@@ -1,1 +1,1 @@", oldNumber: null, newNumber: null },
          { kind: "del", text: "old", oldNumber: 1, newNumber: null },
          { kind: "add", text: "new", oldNumber: null, newNumber: 1 },
        ],
      });
    });

    expect(host.querySelector('[data-loading="true"]')).toBeNull();
    expect(mocks.codeViewProps?.rows).toHaveLength(3);
    expect(mocks.codeViewProps?.palette).toEqual(["#ff0000"]);

    await act(async () => {
      root.unmount();
    });
  });

  it("reuses preloaded lines from legacy hosts without calling project.fileDiff", async () => {
    const legacyFile: ChangedFile = {
      relative: "src/legacy.ts",
      status: "modified",
      additions: 1,
      deletions: 0,
      lines: [{ kind: "add", text: "legacy line", oldNumber: null, newNumber: 1 }],
      palette: ["#00ff00"],
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <DiffScreen file={legacyFile} projectId="proj-1" path="src/legacy.ts" />,
      );
    });

    expect(mocks.command).not.toHaveBeenCalled();
    expect(mocks.codeViewProps?.rows).toHaveLength(1);
    expect(mocks.codeViewProps?.palette).toEqual(["#00ff00"]);

    await act(async () => {
      root.unmount();
    });
  });

  it("renders binary and tooLarge notices from project.fileDiff", async () => {
    mocks.command.mockResolvedValueOnce({
      relative: "assets/logo.png",
      status: "modified",
      binary: true,
      tooLarge: false,
      lines: [],
    });

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(<DiffScreen projectId="proj-1" path="assets/logo.png" />);
    });
    expect(host.textContent).toContain("Binary file");

    mocks.command.mockResolvedValueOnce({
      relative: "dist/bundle.js",
      status: "modified",
      binary: false,
      tooLarge: true,
      lines: [],
    });
    await act(async () => {
      root.render(<DiffScreen projectId="proj-1" path="dist/bundle.js" />);
    });
    expect(host.textContent).toContain("too large");

    await act(async () => {
      root.unmount();
    });
  });

  it("renders FileChange stage checkbox and file-open button as siblings with disabled accessibilityState", async () => {
    const files: ChangedFile[] = [
      {
        relative: "src/openable.ts",
        status: "modified",
        additions: 2,
        deletions: 1,
        staged: false,
        unstaged: true,
        hasDiff: true,
      },
      {
        relative: "src/deleted.ts",
        status: "deleted",
        additions: 0,
        deletions: 5,
        staged: false,
        unstaged: true,
        hasDiff: false,
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ChangesView projectId="proj-a11y" active files={files} onChanged={vi.fn()} />,
      );
    });

    const openableCheckbox = host.querySelector('[data-role="checkbox"][aria-label*="openable.ts"]')!;
    const openableButton = Array.from(host.querySelectorAll('button[data-role="button"]')).find(
      (btn) => btn.textContent?.includes("openable.ts"),
    )!;
    expect(openableButton).toBeDefined();
    expect(openableButton.contains(openableCheckbox)).toBe(false);
    expect(openableCheckbox.parentElement).toBe(openableButton.parentElement);
    expect(openableButton.getAttribute("aria-disabled")).toBe("false");

    const deletedCheckbox = host.querySelector('[data-role="checkbox"][aria-label*="deleted.ts"]')!;
    const deletedButton = Array.from(host.querySelectorAll('button[data-role="button"]')).find(
      (btn) => btn.textContent?.includes("deleted.ts"),
    )!;
    expect(deletedButton).toBeDefined();
    expect(deletedButton.contains(deletedCheckbox)).toBe(false);
    expect(deletedButton.getAttribute("aria-disabled")).toBe("true");

    await act(async () => {
      root.unmount();
    });
  });
});

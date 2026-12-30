import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ChangesView } from "@/features/changes/ChangesView";
import { DiffScreen } from "@/features/changes/DiffScreen";
import { sameChanges, useProjectChanges, type Changes } from "@/features/connection/useProjectChanges";
import type { ChangedFile, FileDiffResponse } from "@/features/workspace/types";

const mocks = vi.hoisted(() => ({
  command: vi.fn(),
  push: vi.fn(),
  back: vi.fn(),
  codeViewProps: null as null | { rows: unknown[]; palette?: string[]; resetKey: string },
}));

vi.mock("expo-sqlite/kv-store", () => ({
  default: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ command: mocks.command }),
}));
vi.mock("@/features/connection/useProjectGit", () => ({
  useProjectGit: () => ({ status: null, error: null, reload: vi.fn(), run: vi.fn() }),
}));
vi.mock("@/features/sessions/SessionScreen", () => ({
  PageBottomBlur: () => null,
  useSessionLayout: () => ({ pageTop: 0, bareBottom: 0, dockBottom: 0 }),
}));
vi.mock("@/features/files/FileTypeIcon", () => ({ FileTypeIcon: () => null }));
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
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityRole,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
  }) => (
    <button
      data-role={accessibilityRole}
      aria-label={accessibilityLabel}
      disabled={disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  StyleSheet: { create: (styles: unknown) => styles },
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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
});

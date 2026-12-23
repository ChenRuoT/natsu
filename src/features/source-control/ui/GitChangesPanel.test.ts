// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => {}),
}));

const { invalidateWatchedFiles } = vi.hoisted(() => ({
  invalidateWatchedFiles: vi.fn(),
}));

vi.mock("../../../platform/tauri/fs", () => ({
  gitDiffIndex: vi.fn(),
  gitHistory: vi.fn(async () => []),
  gitPrStatus: vi.fn(async () => null),
  gitPull: vi.fn(async () => {}),
  gitPush: vi.fn(async () => {}),
  gitSync: vi.fn(async () => {}),
  gitCommit: vi.fn(async () => {}),
  gitHeadMessage: vi.fn(async () => ""),
  gitStageAll: vi.fn(async () => {}),
  gitUnstageAll: vi.fn(async () => {}),
  gitDiscardAll: vi.fn(async () => {}),
  gitStageFile: vi.fn(async () => {}),
  gitUnstageFile: vi.fn(async () => {}),
  gitDiscardFile: vi.fn(async () => {}),
  gitPrCreate: vi.fn(async () => ""),
  gitBranches: vi.fn(async () => ({
    current: "feature/pull",
    detached: false,
    branches: [
      { name: "main", current: false, remote: null },
      { name: "develop", current: false, remote: "origin" },
      { name: "feature/pull", current: true, remote: null },
    ],
  })),
  gitRangeContext: vi.fn(),
  notifyGitChanged: vi.fn(),
  subscribeGitChanged: () => () => {},
  basename: (path: string) => path.split("/").pop() ?? path,
}));

vi.mock("../../../integrations/harness", () => ({
  generateCommitMessage: vi.fn(async () => ""),
  generatePrContent: vi.fn(async () => null),
}));

vi.mock("../../files/model/fileWatch", () => ({
  invalidateWatchedFiles,
  nudgeWatchedFiles: vi.fn(),
}));

vi.mock("../../inbox/model/inboxSelfActivity", () => ({
  recordInboxSelfActivity: vi.fn(),
}));

import { GitChangesPanel, rememberIndex } from "./GitChangesPanel";
import {
  gitBranches,
  gitCommit,
  gitDiffIndex,
  gitPrCreate,
  gitPull,
  gitPush,
  gitRangeContext,
  gitStageFile,
  gitUnstageFile,
  notifyGitChanged,
} from "../../../platform/tauri/fs";
import {
  generateCommitMessage,
  generatePrContent,
} from "../../../integrations/harness";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { GitChangedFile, GitDiffIndex } from "../../../platform/tauri/fs";

function index(overrides: Partial<GitDiffIndex> = {}): GitDiffIndex {
  return {
    branch: "feature/pull",
    head: "abc123",
    files: [],
    additions: 0,
    deletions: 0,
    remote: null,
    upstream: null,
    defaultBranch: "main",
    ahead: 0,
    behind: 0,
    aheadOfDefault: 0,
    headPushed: true,
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  // Keep delayed file invalidations from reaching the next test's mocks.
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.mocked(gitDiffIndex).mockReset();
  vi.mocked(gitPull).mockReset();
  vi.mocked(gitPush).mockReset().mockResolvedValue(undefined);
  vi.mocked(gitCommit).mockReset().mockResolvedValue(undefined);
  vi.mocked(gitPrCreate).mockReset().mockResolvedValue("");
  vi.mocked(generatePrContent).mockReset().mockResolvedValue(null);
  vi.mocked(openUrl).mockReset().mockResolvedValue(undefined);
  vi.mocked(gitStageFile).mockReset().mockResolvedValue(undefined);
  vi.mocked(gitUnstageFile).mockReset().mockResolvedValue(undefined);
  vi.mocked(notifyGitChanged).mockClear();
  vi.mocked(generateCommitMessage).mockReset();
  invalidateWatchedFiles.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

describe("GitChangesPanel commit message generation", () => {
  it("cancels promptly and ignores a late result after a retry", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        files: [
          {
            path: "/repo/change.ts",
            relative: "change.ts",
            status: "modified",
            additions: 1,
            deletions: 0,
            staged: true,
            unstaged: false,
          },
        ],
      }),
    );
    let resolveFirst!: (message: string) => void;
    vi.mocked(generateCommitMessage)
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce("New message");
    await renderPanel();

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Generate commit message"]',
        )!
        .click();
    });
    const signal = vi.mocked(generateCommitMessage).mock.calls[0]?.[2];
    expect(signal?.aborted).toBe(false);

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Cancel commit message generation"]',
        )!
        .click();
    });
    expect(signal?.aborted).toBe(true);
    expect(
      container.querySelector<HTMLButtonElement>(
        '[aria-label="Generate commit message"]',
      )?.disabled,
    ).toBe(false);
    expect(container.querySelector("textarea")?.disabled).toBe(false);

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Generate commit message"]',
        )!
        .click();
    });
    expect(container.querySelector("textarea")?.value).toBe("New message");

    await act(async () => resolveFirst("Old message"));
    expect(container.querySelector("textarea")?.value).toBe("New message");
  });
});

afterEach(() => {
  act(() => root.unmount());
  vi.clearAllTimers();
  vi.useRealTimers();
  container.remove();
  document.body
    .querySelectorAll("[data-popover-side]")
    .forEach((element) => element.remove());
  vi.unstubAllGlobals();
});

async function renderPanel(cwd = "/repo") {
  act(() =>
    root.render(
      createElement(GitChangesPanel, {
        cwd,
        enabled: true,
        onOpenFile: vi.fn(),
        onOpenAllChanges: vi.fn(),
        onOpenCommit: vi.fn(),
      }),
    ),
  );
  await act(async () => {});
}

async function openBranchMenu() {
  const toggle = container.querySelector<HTMLButtonElement>(
    '[aria-label="Branch actions"]',
  )!;
  await act(async () => toggle.click());
  await act(async () => {});
  return document.querySelector<HTMLButtonElement>('[role="menuitem"]')!;
}

function changedFile(
  relative: string,
  overrides: Partial<GitChangedFile> = {},
): GitChangedFile {
  return {
    path: `/repo/${relative}`,
    relative,
    status: "modified",
    additions: 1,
    deletions: 0,
    staged: false,
    unstaged: true,
    ...overrides,
  };
}

async function showTree() {
  const toggle = container.querySelector<HTMLButtonElement>(
    '[aria-label="View as Tree"]',
  );
  if (toggle) await act(async () => toggle.click());
  let collapsed: HTMLButtonElement | null;
  while (
    (collapsed = container.querySelector<HTMLButtonElement>(
      'button[title][aria-expanded="false"]',
    ))
  ) {
    const folder = collapsed;
    await act(async () => folder.click());
  }
}

describe("GitChangesPanel folder actions", () => {
  it.each(["/repo", "remote://machine/home/user/repo"])(
    "stages a collapsed folder in one operation for %s",
    async (cwd) => {
      const files = [
        changedFile("src/app.ts", { path: `${cwd}/src/app.ts` }),
        changedFile("src/nested/new.ts", {
          path: `${cwd}/src/nested/new.ts`,
          status: "untracked",
        }),
        changedFile("src-other/other.ts"),
        changedFile("docs/ready.md", { staged: true, unstaged: false }),
      ];
      vi.mocked(gitDiffIndex).mockResolvedValue(index({ files }));
      await renderPanel(cwd);
      await showTree();
      const folder = container.querySelector<HTMLButtonElement>(
        'button[title="src"]',
      )!;
      await act(async () => folder.click());
      expect(folder.getAttribute("aria-expanded")).toBe("false");
      expect(container.querySelector('button[title="src/app.ts"]')).toBeNull();

      invalidateWatchedFiles.mockClear();
      vi.mocked(notifyGitChanged).mockClear();
      const reads = vi.mocked(gitDiffIndex).mock.calls.length;
      await act(async () => {
        container
          .querySelector<HTMLButtonElement>(
            '[aria-label="Stage Changes in src"]',
          )!
          .click();
      });

      expect(gitStageFile).toHaveBeenCalledExactlyOnceWith(cwd, "src");
      expect(gitUnstageFile).not.toHaveBeenCalled();
      expect(invalidateWatchedFiles).toHaveBeenCalledWith([
        `${cwd}/src/app.ts`,
        `${cwd}/src/nested/new.ts`,
      ]);
      expect(notifyGitChanged).toHaveBeenCalled();
      expect(vi.mocked(gitDiffIndex).mock.calls.length).toBeGreaterThan(reads);
      expect(folder.getAttribute("aria-expanded")).toBe("false");
    },
  );

  it("stages a nested folder without toggling it or including its siblings", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        files: [
          changedFile("src/app.ts"),
          changedFile("src/nested/one.ts"),
          changedFile("src/nested/deeper/two.ts"),
          changedFile("src/nested-other/three.ts"),
        ],
      }),
    );
    await renderPanel();
    await showTree();
    const folder = container.querySelector<HTMLButtonElement>(
      'button[title="src/nested"]',
    )!;
    invalidateWatchedFiles.mockClear();
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Stage Changes in src/nested"]',
        )!
        .click();
    });

    expect(gitStageFile).toHaveBeenCalledExactlyOnceWith("/repo", "src/nested");
    expect(folder.getAttribute("aria-expanded")).toBe("true");
    expect(invalidateWatchedFiles).toHaveBeenCalledWith([
      "/repo/src/nested/one.ts",
      "/repo/src/nested/deeper/two.ts",
    ]);
  });

  it("unstages the staged folder including files that also have unstaged changes", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        files: [
          changedFile("src/app.ts", { staged: true, unstaged: false }),
          changedFile("src/nested/partial.ts", { staged: true }),
          changedFile("docs/readme.md", { staged: true, unstaged: false }),
        ],
      }),
    );
    await renderPanel();
    await showTree();
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Unstage Changes in src"]',
        )!
        .click();
    });

    expect(gitUnstageFile).toHaveBeenCalledExactlyOnceWith("/repo", "src");
    expect(gitStageFile).not.toHaveBeenCalled();
  });

  it("disables folder and file mutations while a folder action is running", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        files: [changedFile("src/app.ts"), changedFile("docs/readme.md")],
      }),
    );
    let finish!: () => void;
    vi.mocked(gitStageFile).mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    await renderPanel();
    await showTree();
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Stage Changes in src"]',
        )!
        .click();
    });
    const actions = [
      ...container.querySelectorAll<HTMLButtonElement>(
        'button[aria-label^="Stage Changes"], button[aria-label="Discard Changes"]',
      ),
    ];
    expect(actions.length).toBeGreaterThan(2);
    expect(actions.every((action) => action.disabled)).toBe(true);
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>(
          '[aria-label="Stage Changes in docs"]',
        )!
        .click();
    });
    expect(gitStageFile).toHaveBeenCalledTimes(1);

    await act(async () => finish());
    expect(actions.every((action) => !action.disabled)).toBe(true);
  });

  it("reports errors and enables folder actions again", async () => {
    const alert = vi.spyOn(window, "alert").mockImplementation(() => {});
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({ files: [changedFile("src/app.ts")] }),
    );
    vi.mocked(gitStageFile).mockRejectedValueOnce(
      new Error("Git index is locked"),
    );
    await renderPanel();
    await showTree();
    invalidateWatchedFiles.mockClear();
    const stage = container.querySelector<HTMLButtonElement>(
      '[aria-label="Stage Changes in src"]',
    )!;
    await act(async () => stage.click());

    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });

    expect(alert).toHaveBeenCalledWith("Git index is locked");
    expect(stage.disabled).toBe(false);
    expect(invalidateWatchedFiles).not.toHaveBeenCalled();
    alert.mockRestore();
  });
});

describe("GitChangesPanel pull action", () => {
  it("disables Pull when the branch has no upstream", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({ remote: null, upstream: null }),
    );
    await renderPanel();

    const pull = await openBranchMenu();
    expect(pull.textContent).toContain("Pull");
    expect(pull.disabled).toBe(true);
  });

  it("disables Pull when the repository has no remote", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({ remote: null, upstream: "origin/feature/pull" }),
    );
    await renderPanel();

    const pull = await openBranchMenu();
    expect(pull.disabled).toBe(true);
  });

  it("pulls the current branch and reloads watched files", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({ remote: "origin", upstream: "origin/feature/pull" }),
    );
    await renderPanel();

    const pull = await openBranchMenu();
    expect(pull.disabled).toBe(false);

    invalidateWatchedFiles.mockClear();
    await act(async () => {
      pull.click();
      await Promise.resolve();
    });

    expect(gitPull).toHaveBeenCalledWith("/repo");
    expect(invalidateWatchedFiles).toHaveBeenCalled();
  });
});

describe("GitChangesPanel remote pull request", () => {
  it("opens the modal with host Git range fallback without calling a local harness and submits on confirm", async () => {
    const cwd = "remote://machine/home/user/repo";
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        remote: "origin",
        upstream: "origin/feature/pull",
        ahead: 1,
        aheadOfDefault: 1,
      }),
    );
    vi.mocked(gitRangeContext).mockResolvedValue({
      base: "main",
      head: "feature/pull",
      commitSummary: "abc123 Fix remote flow\ndef456 Add coverage",
      diffSummary: "2 files changed, 4 insertions(+)\n",
      diffPatch: "",
    });
    vi.mocked(gitPrCreate).mockResolvedValue("https://example.test/pull/42");
    await renderPanel(cwd);

    const button = [
      ...container.querySelectorAll<HTMLButtonElement>("button"),
    ].find((candidate) => candidate.textContent?.trim() === "Create PR");
    expect(button?.disabled).toBe(false);
    await act(async () => {
      button!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Clicking Create PR opens the modal without publishing yet.
    expect(gitPrCreate).not.toHaveBeenCalled();
    expect(gitPush).not.toHaveBeenCalled();
    expect(gitRangeContext).toHaveBeenCalledWith(cwd);
    expect(generatePrContent).not.toHaveBeenCalled();

    const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    const titleInput = dialog!.querySelector<HTMLInputElement>(
      'input[aria-label="Title"]',
    );
    expect(titleInput?.value).toBe("Fix remote flow");

    const submitButton = [
      ...dialog!.querySelectorAll<HTMLButtonElement>("button"),
    ].find(
      (candidate) => candidate.textContent?.trim() === "Create Pull Request",
    );
    expect(submitButton?.disabled).toBe(false);

    await act(async () => {
      submitButton!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(gitPush).toHaveBeenCalledWith(cwd);
    expect(gitPrCreate).toHaveBeenCalledWith(
      cwd,
      "Fix remote flow",
      expect.stringContaining("## Changes\n\n2 files changed"),
      "main",
      "feature/pull",
      false,
    );
    expect(openUrl).toHaveBeenCalledWith("https://example.test/pull/42");
  });
});

describe("GitChangesPanel Create PR modal", () => {
  const setControlValue = (
    el: HTMLInputElement | HTMLTextAreaElement,
    value: string,
  ) => {
    const proto =
      el instanceof HTMLTextAreaElement
        ? HTMLTextAreaElement.prototype
        : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
    setter?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };

  it("supports draft mode, custom base branch excluding head, and blocks empty title", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        remote: "origin",
        upstream: "origin/feature/pull",
        ahead: 0,
        aheadOfDefault: 2,
      }),
    );
    vi.mocked(gitRangeContext).mockResolvedValue({
      base: "main",
      head: "feature/pull",
      commitSummary: "abc123 Initial commit",
      diffSummary: "1 file changed",
      diffPatch: "",
    });
    vi.mocked(gitBranches).mockResolvedValue({
      current: "feature/pull",
      detached: false,
      branches: [
        { name: "main", current: false, remote: null },
        { name: "release/v2", current: false, remote: "origin" },
        { name: "feature/pull", current: true, remote: null },
      ],
    });
    vi.mocked(gitPrCreate).mockResolvedValue("https://example.test/pull/99");
    await renderPanel("/repo");

    const openBtn = [
      ...container.querySelectorAll<HTMLButtonElement>("button"),
    ].find((candidate) => candidate.textContent?.trim() === "Create PR");
    await act(async () => {
      openBtn!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
    const titleInput = dialog.querySelector<HTMLInputElement>(
      'input[aria-label="Title"]',
    )!;
    const submitBtn = () =>
      [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
        btn.textContent?.includes("Pull Request"),
      )!;

    // Clearing the title disables submission.
    await act(async () => {
      setControlValue(titleInput, "   ");
    });
    expect(submitBtn().disabled).toBe(true);

    // Edit title, toggle draft, and pick release/v2 base branch.
    await act(async () => {
      setControlValue(titleInput, "Reviewed PR title");
    });
    expect(submitBtn().disabled).toBe(false);

    const draftCheckbox = dialog.querySelector<HTMLInputElement>(
      'input[type="checkbox"]',
    )!;
    expect(draftCheckbox.checked).toBe(false);
    await act(async () => {
      draftCheckbox.click();
    });
    expect(draftCheckbox.checked).toBe(true);
    expect(submitBtn().textContent?.trim()).toBe("Create Draft Pull Request");

    const baseTrigger = dialog.querySelector<HTMLButtonElement>(
      'button[aria-label^="Base branch"]',
    )!;
    await act(async () => {
      baseTrigger.click();
      await Promise.resolve();
    });
    const options = [
      ...document.body.querySelectorAll<HTMLElement>('[role="option"]'),
    ];
    expect(options.map((opt) => opt.textContent?.trim())).toEqual([
      "main",
      "release/v2",
    ]);
    await act(async () => {
      options[1].click();
      await Promise.resolve();
    });

    await act(async () => {
      submitBtn().click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(gitPrCreate).toHaveBeenCalledWith(
      "/repo",
      "Reviewed PR title",
      expect.stringContaining("## Commits"),
      "release/v2",
      "feature/pull",
      true,
    );
    expect(openUrl).toHaveBeenCalledWith("https://example.test/pull/99");
  });

  it("shows non-blocking inline error when AI generation returns null and preserves manual edits", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        remote: "origin",
        upstream: "origin/feature/pull",
        ahead: 0,
        aheadOfDefault: 1,
      }),
    );
    vi.mocked(gitRangeContext).mockResolvedValue({
      base: "main",
      head: "feature/pull",
      commitSummary: "abc123 Fallback commit",
      diffSummary: "",
      diffPatch: "",
    });
    vi.mocked(generatePrContent).mockResolvedValueOnce(null);
    vi.mocked(gitPrCreate).mockResolvedValue("https://example.test/pull/55");
    await renderPanel("/repo");

    const openBtn = [
      ...container.querySelectorAll<HTMLButtonElement>("button"),
    ].find((candidate) => candidate.textContent?.trim() === "Create PR")!;
    await act(async () => {
      openBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    const dialog = document.body.querySelector<HTMLElement>('[role="dialog"]')!;
    const aiBtn = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.includes("Generate with AI"),
    )!;

    await act(async () => {
      aiBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(dialog.querySelector('[role="status"]')?.textContent).toContain(
      "Could not generate pull request content",
    );
    const titleInput = dialog.querySelector<HTMLInputElement>(
      'input[aria-label="Title"]',
    )!;
    expect(titleInput.value).toBe("Fallback commit");

    // Manual edit while a second AI generation is in flight is not overwritten.
    let resolveAi!: (value: {
      title: string;
      body: string;
      base: string;
      head: string;
    }) => void;
    vi.mocked(generatePrContent).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveAi = resolve;
        }),
    );
    await act(async () => {
      aiBtn.click();
      await Promise.resolve();
    });
    await act(async () => {
      setControlValue(titleInput, "My manual title");
    });
    await act(async () => {
      resolveAi({
        title: "Stale AI title",
        body: "AI generated body",
        base: "main",
        head: "feature/pull",
      });
      await Promise.resolve();
    });
    expect(titleInput.value).toBe("My manual title");
    const descInput = dialog.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Description"]',
    )!;
    expect(descInput.value).toBe("AI generated body");
  });

  it("opens Create PR modal after Commit, Push & Create PR succeeds", async () => {
    vi.mocked(gitDiffIndex).mockResolvedValue(
      index({
        remote: "origin",
        upstream: "origin/feature/pull",
        ahead: 0,
        aheadOfDefault: 1,
        files: [
          {
            path: "/repo/a.ts",
            relative: "a.ts",
            status: "modified",
            additions: 1,
            deletions: 0,
            staged: true,
            unstaged: false,
          },
        ],
      }),
    );
    vi.mocked(gitRangeContext).mockResolvedValue({
      base: "main",
      head: "feature/pull",
      commitSummary: "abc123 Ship feature",
      diffSummary: "1 file changed",
      diffPatch: "",
    });
    await renderPanel("/repo");

    const messageBox = container.querySelector<HTMLTextAreaElement>("textarea")!;
    await act(async () => {
      setControlValue(messageBox, "Ship feature");
    });
    const optionsBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Commit options"]',
    )!;
    await act(async () => {
      optionsBtn.click();
      await Promise.resolve();
    });
    const commitPushPr = [
      ...document.body.querySelectorAll<HTMLButtonElement>("button"),
    ].find(
      (btn) => btn.textContent?.trim() === "Commit, Push & Create PR",
    )!;
    await act(async () => {
      commitPushPr.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(gitCommit).toHaveBeenCalledWith("/repo", "Ship feature", false);
    expect(gitPush).toHaveBeenCalledWith("/repo");
    expect(gitPrCreate).not.toHaveBeenCalled();
    expect(document.body.querySelector('[role="dialog"]')).not.toBeNull();
  });
});

describe("worktree switching", () => {
  it("shows cached destination data immediately while refreshing", async () => {
    const a = index({ branch: "worktree-a" });
    const b = index({ branch: "worktree-b" });
    vi.mocked(gitDiffIndex).mockResolvedValueOnce(a);
    await renderPanel("/switch/a");
    expect(container.textContent).toContain("worktree-a");
    rememberIndex("/switch/b", b);
    vi.mocked(gitDiffIndex).mockImplementationOnce(() => new Promise(() => {}));
    await renderPanel("/switch/b");
    expect(container.textContent).toContain("worktree-b");
    expect(container.textContent).not.toContain("worktree-a");
  });

  it("never shows previous files in an uncached worktree and ignores late results", async () => {
    let finish!: (value: GitDiffIndex) => void;
    vi.mocked(gitDiffIndex).mockResolvedValueOnce(
      index({ branch: "old-worktree" }),
    );
    await renderPanel("/switch/old");
    vi.mocked(gitDiffIndex).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    await renderPanel("/switch/loading");
    expect(container.textContent).not.toContain("old-worktree");
    vi.mocked(gitDiffIndex).mockResolvedValueOnce(
      index({ branch: "chosen-worktree" }),
    );
    await renderPanel("/switch/chosen");
    await act(async () => finish(index({ branch: "late-worktree" })));
    expect(container.textContent).toContain("chosen-worktree");
    expect(container.textContent).not.toContain("late-worktree");
  });
});

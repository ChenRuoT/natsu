import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const gitExecCalls = vi.hoisted(() => ({
  active: false,
  calls: [] as string[][],
}));

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  const customSymbol = Symbol.for("nodejs.util.promisify.custom");
  const record = (file: unknown, args: unknown) => {
    if (gitExecCalls.active && file === "git" && Array.isArray(args)) {
      gitExecCalls.calls.push(args.map(String));
    }
  };
  const custom = (
    actual.execFile as unknown as Record<
      symbol,
      (...args: unknown[]) => unknown
    >
  )[customSymbol];
  const execFile = Object.assign(
    (...args: Parameters<typeof actual.execFile>) => {
      record(args[0], args[1]);
      return actual.execFile(...args);
    },
    {
      [customSymbol]: (...args: unknown[]) => {
        record(args[0], args[1]);
        return custom(...args);
      },
    },
  );
  const spawn = (...args: Parameters<typeof actual.spawn>) => {
    record(args[0], args[1]);
    return actual.spawn(...args);
  };
  return { ...actual, execFile, spawn };
});

import {
  chunkGitPaths,
  chunkGitPathspecs,
  createHostPath,
  hostFileDiff,
  hostFileDiffsBatch,
  hostFileDiffVersions,
  hostGitAction,
  hostGitAheadCount,
  hostGitBranch,
  hostGitDiffStats,
  hostGitIndex,
  hostGitRemoteDefaultBranch,
  hostGitSyncStatus,
  hostGitWorkingTreeFiles,
  indexHostFiles,
  invalidateHostFilePaths,
  listHostFiles,
  MAX_DIFF_BATCH_FILES,
  MAX_GIT_PATHSPEC_ARGS,
  MAX_GIT_PATHSPEC_BYTES,
  readHostFile,
  searchHostContent,
  searchHostFiles,
  writeHostFile,
} from "./workspace";

async function countGitCalls<T>(
  action: () => Promise<T>,
): Promise<{ result: T; calls: string[][] }> {
  gitExecCalls.calls = [];
  gitExecCalls.active = true;
  try {
    const result = await action();
    return { result, calls: [...gitExecCalls.calls] };
  } finally {
    gitExecCalls.active = false;
  }
}

const roots: string[] = [];
afterEach(() => {
  invalidateHostFilePaths();
  for (const root of roots.splice(0))
    rmSync(root, { recursive: true, force: true });
});

it("reports a broken Git index instead of searching ignored files", async () => {
  const root = mkdtempSync(join(tmpdir(), "natsu-broken-index-"));
  roots.push(root);
  execFileSync("git", ["init", "-q"], { cwd: root });
  writeFileSync(join(root, ".gitignore"), "private.txt\n");
  writeFileSync(join(root, "private.txt"), "ignored");
  writeFileSync(join(root, ".git", "index"), "broken");
  await expect(searchHostFiles(root, "private")).rejects.toThrow();
});

it("lists host files and rejects paths escaping the project", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-")),
  );
  roots.push(root);
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src", "app.ts"), "source\n");
  symlinkSync(
    tmpdir(),
    join(root, "outside"),
    process.platform === "win32" ? "junction" : "dir",
  );
  expect((await listHostFiles(root, "")).map((entry) => entry.name)).toContain(
    "src",
  );
  expect(
    (await searchHostFiles(root, "app")).map((entry) => entry.path),
  ).toEqual(["src/app.ts"]);
  expect(await readHostFile(root, "src/app.ts")).toBe("source\n");
  expect(await readHostFile(root, join(root, "src", "app.ts"))).toBe(
    "source\n",
  );
  await writeHostFile(root, "src/app.ts", "source\n", "edited\n");
  expect(await readHostFile(root, "src/app.ts")).toBe("edited\n");
  expect(await searchHostContent(root, { query: "edited" })).toMatchObject({
    matches: [
      expect.objectContaining({ relative: "src/app.ts", line: 1, column: 1 }),
    ],
    truncated: false,
  });
  expect(await createHostPath(root, "src", "nested/new.ts", false)).toBe(
    "src/nested/new.ts",
  );
  expect(await readHostFile(root, "src/nested/new.ts")).toBe("");
  expect(await createHostPath(root, "", "assets", true)).toBe("assets");
  await expect(createHostPath(root, "src", "app.ts", false)).rejects.toThrow();
  await expect(
    createHostPath(root, "", "../outside.txt", false),
  ).rejects.toThrow("Invalid file name");
  await expect(createHostPath(root, "", ".git/config", false)).rejects.toThrow(
    "Invalid file name",
  );
  await expect(
    createHostPath(root, "outside", "bad.ts", false),
  ).rejects.toThrow("outside");
  await expect(
    writeHostFile(root, "src/app.ts", "source\n", "lost\n"),
  ).rejects.toThrow("changed on the host");
  await expect(listHostFiles(root, "../")).rejects.toThrow("outside");
  await expect(listHostFiles(root, "outside")).rejects.toThrow("outside");
  await expect(readHostFile(root, ".git/config")).rejects.toThrow("outside");
  expect(await hostGitIndex(root)).toMatchObject({
    branch: null,
    files: [],
    additions: 0,
    deletions: 0,
  });
});

it("reports tracked and untracked changes and commits staged files", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-git-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "app.ts"), "before\n");
  git("add", "--", "app.ts");
  git("commit", "-qm", "initial");
  writeFileSync(join(root, "app.ts"), "after\n");
  writeFileSync(join(root, "new.ts"), "new\n");

  writeFileSync(join(root, "a.bin"), "\0after\nnew\n");
  writeFileSync(join(root, ".gitignore"), "ignored.ts\n");
  writeFileSync(join(root, "ignored.ts"), "new\n");
  expect((await searchHostContent(root, { query: "new" })).matches).toEqual([
    expect.objectContaining({ relative: "new.ts", line: 1, column: 1 }),
  ]);

  const index = await hostGitIndex(root);
  expect(
    await searchHostContent(root, {
      query: "AFTER",
      include: "app.ts",
      caseSensitive: false,
    }),
  ).toMatchObject({
    matches: [
      expect.objectContaining({ relative: "app.ts", line: 1, column: 1 }),
    ],
  });
  expect(
    (
      await searchHostContent(root, {
        query: "after",
        exclude: "app.ts",
      })
    ).matches,
  ).toEqual([]);
  expect(
    (
      await searchHostContent(root, {
        query: "AFTER",
        caseSensitive: true,
      })
    ).matches,
  ).toEqual([]);
  expect(
    (
      await searchHostContent(root, {
        query: "aft",
        wholeWord: true,
      })
    ).matches,
  ).toEqual([]);
  expect(
    (
      await searchHostContent(root, {
        query: "aft.r",
        regex: true,
      })
    ).matches,
  ).toEqual([expect.objectContaining({ relative: "app.ts", line: 1 })]);
  expect(index.files).toEqual(
    expect.arrayContaining([
      expect.objectContaining({
        relative: "app.ts",
        status: "modified",
        unstaged: true,
      }),
      expect.objectContaining({
        relative: "new.ts",
        status: "untracked",
        unstaged: true,
      }),
    ]),
  );
  expect(await hostFileDiff(root, "app.ts", false)).toMatchObject({
    original: "before\n",
    current: "after\n",
  });
  await expect(hostGitAction(root, "stage", "../outside")).rejects.toThrow(
    "outside",
  );
  await hostGitAction(root, "stageAll");
  expect((await hostGitIndex(root)).files.every((file) => file.staged)).toBe(
    true,
  );
  expect(await hostFileDiff(root, "app.ts", true)).toMatchObject({
    original: "before\n",
    current: "after\n",
  });
  await hostGitAction(root, "commit", undefined, "remote commit");
  expect((await hostGitIndex(root)).files).toEqual([]);
  const remote = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-remote-")),
  );
  roots.push(remote);
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
  git("remote", "add", "origin", remote);
  git("push", "-u", "origin", "HEAD");
  writeFileSync(join(root, "app.ts"), "another change\n");
  git("add", "app.ts");
  git("commit", "-qm", "ahead");
  expect(await hostGitIndex(root)).toMatchObject({
    remote: "origin",
    ahead: 1,
    behind: 0,
  });
  writeFileSync(join(root, "app.ts"), "discard this\n");
  await hostGitAction(root, "discard", "app.ts");
  expect((await hostGitIndex(root)).files).toEqual([]);
});

it("stages and unstages a folder subtree without affecting other changes", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-host-folder-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  git("config", "commit.gpgsign", "false");
  mkdirSync(join(root, "src/nested"), { recursive: true });
  mkdirSync(join(root, "src-other"));
  writeFileSync(join(root, "src/app.ts"), "before\n");
  writeFileSync(join(root, "src/nested/deleted.ts"), "delete me\n");
  writeFileSync(join(root, "src-other/app.ts"), "before\n");
  writeFileSync(join(root, "ready.txt"), "before\n");
  writeFileSync(join(root, ".gitignore"), "src/ignored.txt\n");
  git("add", ".");
  git("commit", "-qm", "initial");
  writeFileSync(join(root, "src/app.ts"), "after\n");
  rmSync(join(root, "src/nested"), { recursive: true });
  mkdirSync(join(root, "src/added"));
  writeFileSync(join(root, "src/added/new.ts"), "new\n");
  writeFileSync(join(root, "src/ignored.txt"), "ignored\n");
  writeFileSync(join(root, "src-other/app.ts"), "outside\n");
  writeFileSync(join(root, "ready.txt"), "ready\n");
  await hostGitAction(root, "stage", "ready.txt");

  await hostGitAction(root, "stage", "src");
  let files = (await hostGitIndex(root)).files;
  expect(files).toHaveLength(5);
  for (const file of files) {
    expect(file.staged).toBe(
      file.relative.startsWith("src/") || file.relative === "ready.txt",
    );
    expect(file.unstaged).toBe(file.relative === "src-other/app.ts");
  }

  await hostGitAction(root, "unstage", "src");
  files = (await hostGitIndex(root)).files;
  expect(files).toHaveLength(5);
  for (const file of files) {
    expect(file.staged).toBe(file.relative === "ready.txt");
    expect(file.unstaged).toBe(file.relative !== "ready.txt");
  }
  expect(await readHostFile(root, "src/app.ts")).toBe("after\n");

  // A folder can still appear in the Changes tree after it was deleted on disk.
  await hostGitAction(root, "stage", "src/nested");
  expect(
    (await hostGitIndex(root)).files.find(
      (file) => file.relative === "src/nested/deleted.ts",
    ),
  ).toMatchObject({ staged: true, unstaged: false });
  await hostGitAction(root, "unstage", "src/nested");
  expect(
    (await hostGitIndex(root)).files.find(
      (file) => file.relative === "src/nested/deleted.ts",
    ),
  ).toMatchObject({ staged: false, unstaged: true });
});

it
  .runIf(process.platform !== "win32")
  .each(["*", "folder?", "[ab]", ":(glob)*"])(
  "stages and unstages the literal folder %s without touching siblings",
  async (folder) => {
    const root = realpathSync.native(
      mkdtempSync(join(tmpdir(), "natsu-host-literal-folder-")),
    );
    roots.push(root);
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: root, encoding: "utf8" });
    git("init", "-q");
    git("config", "core.autocrlf", "false");
    git("config", "user.name", "Workspace Test");
    git("config", "user.email", "workspace@example.test");
    git("config", "commit.gpgsign", "false");
    const inside = `${folder}/inside.txt`;
    for (const directory of [folder, "a", "folderx"])
      mkdirSync(join(root, directory));
    const tracked = [inside, "a/other.txt", "folderx/other.txt", "ready.txt"];
    for (const path of tracked) writeFileSync(join(root, path), "before\n");
    git("add", ".");
    git("commit", "-qm", "initial");
    for (const path of tracked) writeFileSync(join(root, path), "after\n");
    writeFileSync(join(root, "private.txt"), "unrelated untracked data\n");
    const stagedPaths = () =>
      git("diff", "--cached", "--name-only", "-z").split("\0").filter(Boolean);

    await hostGitAction(root, "stage", "ready.txt");
    await hostGitAction(root, "stage", folder);
    expect(stagedPaths()).toEqual([inside, "ready.txt"].sort());

    await hostGitAction(root, "unstage", folder);
    expect(stagedPaths()).toEqual(["ready.txt"]);
    expect(await readHostFile(root, inside)).toBe("after\n");
  },
);

it("stages selected host diff content without replacing the working file", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-hunk-")),
  );
  roots.push(root);
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  mkdirSync(join(root, "src"), { recursive: true });
  writeFileSync(join(root, "src/app.ts"), "one\ntwo\nthree\n");
  git("add", "src/app.ts");
  git("commit", "-qm", "initial");
  writeFileSync(join(root, "src/app.ts"), "ONE\ntwo\nTHREE\n");
  await hostGitAction(
    root,
    "stageContents",
    "src/app.ts",
    undefined,
    "ONE\ntwo\nthree\n",
  );
  expect(git("show", ":src/app.ts")).toBe("ONE\ntwo\nthree\n");
  expect(await readHostFile(root, "src/app.ts")).toBe("ONE\ntwo\nTHREE\n");
  await hostGitAction(root, "discard", "src/app.ts");
  expect(await readHostFile(root, "src/app.ts")).toBe("ONE\ntwo\nthree\n");
  expect(git("ls-files").trim()).toBe("src/app.ts");
  await expect(
    hostGitAction(root, "stageContents", "../escape", undefined, "x"),
  ).rejects.toThrow("outside");
});

it("chunks Git pathspecs by byte length and path count for Windows command-line limits", () => {
  expect(chunkGitPaths([])).toEqual([]);
  expect(
    chunkGitPaths(["a.ts", "b.ts", "c.ts", "d.ts", "e.ts"], 1000, 2),
  ).toEqual([["a.ts", "b.ts"], ["c.ts", "d.ts"], ["e.ts"]]);
  // Each "abcd" is 4 bytes + 3 bytes overhead = 7 bytes; maxBytes = 15 fits 2 items (14 <= 15).
  expect(chunkGitPaths(["abcd", "efgh", "ijkl"], 15, 100)).toEqual([
    ["abcd", "efgh"],
    ["ijkl"],
  ]);
  // Multi-byte UTF-8 path still makes forward progress even when larger than maxBytes.
  expect(chunkGitPaths(["日本語ファイル.ts", "a.ts"], 10, 100)).toEqual([
    ["日本語ファイル.ts"],
    ["a.ts"],
  ]);
});

it("computes identical hostFileDiff without known for modified, added, deleted, binary, and oversized files", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-diff-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "mod.ts"), "old\n");
  writeFileSync(join(root, "deleted.ts"), "gone\n");
  writeFileSync(join(root, "clean.ts"), "clean\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  writeFileSync(join(root, "mod.ts"), "new\n");
  writeFileSync(join(root, "added.ts"), "staged-new\n");
  git("add", "added.ts");
  writeFileSync(join(root, "untracked.ts"), "untracked\n");
  rmSync(join(root, "deleted.ts"));
  writeFileSync(join(root, "bin.dat"), Buffer.from([0, 1, 2, 3]));
  writeFileSync(join(root, "big.txt"), "x".repeat(1024 * 1024 + 64));

  const index = await hostGitIndex(root);
  const byRelative = new Map(
    index.files.map((entry) => [entry.relative, entry]),
  );
  const cases: Array<[string, boolean]> = [
    ["mod.ts", false],
    ["added.ts", true],
    ["untracked.ts", false],
    ["deleted.ts", false],
    ["bin.dat", false],
    ["big.txt", false],
  ];
  for (const [rel, staged] of cases) {
    const known = byRelative.get(rel);
    expect(known).toBeDefined();
    expect(await hostFileDiff(root, rel, staged)).toEqual(
      await hostFileDiff(root, rel, staged, known),
    );
  }
  expect(await hostFileDiff(root, "bin.dat", false)).toMatchObject({
    binary: true,
    tooLarge: false,
  });
  expect(await hostFileDiff(root, "big.txt", false)).toMatchObject({
    binary: false,
    tooLarge: true,
  });
  await expect(hostFileDiff(root, "clean.ts", false)).rejects.toThrow(
    "File has no uncommitted changes",
  );
  await expect(hostFileDiff(root, "../outside.ts", false)).rejects.toThrow(
    "outside",
  );
  await expect(hostFileDiff(root, ".git/config", false)).rejects.toThrow(
    "outside",
  );
});

it("batches multi-path stage/unstage, validates all paths upfront, and batches discardAll", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-batch-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "a.ts"), "a0\n");
  writeFileSync(join(root, "b.ts"), "b0\n");
  writeFileSync(join(root, "c.ts"), "c0\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  writeFileSync(join(root, "a.ts"), "a1\n");
  writeFileSync(join(root, "b.ts"), "b1\n");
  rmSync(join(root, "c.ts"));
  writeFileSync(join(root, "u1.ts"), "u1\n");
  writeFileSync(join(root, "u2.ts"), "u2\n");

  await hostGitAction(root, "stage", []);
  await expect(
    hostGitAction(root, "stage", ["a.ts", "../outside.ts"]),
  ).rejects.toThrow("outside");
  await expect(
    hostGitAction(root, "stage", ["a.ts", ".git/config"]),
  ).rejects.toThrow("outside");
  // Validation rejects before any partial staging happens.
  expect((await hostGitIndex(root)).files.some((file) => file.staged)).toBe(
    false,
  );

  await hostGitAction(root, "stage", ["a.ts", "b.ts", "u1.ts"]);
  let index = await hostGitIndex(root);
  expect(
    index.files.filter((file) => file.staged).map((file) => file.relative),
  ).toEqual(["a.ts", "b.ts", "u1.ts"]);

  await hostGitAction(root, "unstage", ["a.ts", "b.ts", "u1.ts"]);
  index = await hostGitIndex(root);
  expect(index.files.some((file) => file.staged)).toBe(false);

  await hostGitAction(root, "discardAll");
  expect((await hostGitIndex(root)).files).toEqual([]);
  expect(await readHostFile(root, "a.ts")).toBe("a0\n");
  expect(await readHostFile(root, "b.ts")).toBe("b0\n");
  expect(await readHostFile(root, "c.ts")).toBe("c0\n");
});

it("computes targeted ahead count and syncs using upstream probe", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-ahead-")),
  );
  const remote = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-ahead-remote-")),
  );
  roots.push(root, remote);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "app.ts"), "v1\n");
  git("add", ".");
  git("commit", "-qm", "initial");
  git("remote", "add", "origin", remote);
  git("push", "-u", "origin", "HEAD");
  expect(await hostGitAheadCount(root)).toBe(0);

  writeFileSync(join(root, "app.ts"), "v2\n");
  git("add", "app.ts");
  git("commit", "-qm", "second");
  expect(await hostGitAheadCount(root)).toBe(1);

  await hostGitAction(root, "sync");
  expect(await hostGitAheadCount(root)).toBe(0);

  // Feature branch without upstream falls back to origin/main.
  git("checkout", "-qb", "feature");
  writeFileSync(join(root, "app.ts"), "v3\n");
  git("add", "app.ts");
  git("commit", "-qm", "feature commit");
  expect(await hostGitAheadCount(root)).toBe(1);
});

it("runs lightweight git queries with minimal subprocesses and matches hostGitIndex", async () => {
  // Non-Git directory.
  const plain = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-plain-")),
  );
  roots.push(plain);
  writeFileSync(join(plain, "note.txt"), "hello\n");

  const plainBranch = await countGitCalls(() => hostGitBranch(plain));
  expect(plainBranch.result).toBeNull();
  expect(plainBranch.calls).toHaveLength(1);

  const plainRemote = await countGitCalls(() =>
    hostGitRemoteDefaultBranch(plain),
  );
  expect(plainRemote.result).toEqual({ remote: null, defaultBranch: null });
  expect(plainRemote.calls).toHaveLength(3);

  const plainStats = await countGitCalls(() => hostGitDiffStats(plain));
  expect(plainStats.result).toEqual({ files: 0, additions: 0, deletions: 0 });
  expect(plainStats.calls).toHaveLength(1);

  const plainTree = await countGitCalls(() => hostGitWorkingTreeFiles(plain));
  expect(plainTree.result).toEqual({
    repository: false,
    branch: null,
    files: [],
    additions: 0,
    deletions: 0,
  });
  expect(plainTree.calls).toHaveLength(1);

  // Git repo with unborn HEAD (no commits yet).
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-light-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "unborn.ts"), "line1\nline2\n");

  const unbornBranch = await countGitCalls(() => hostGitBranch(root));
  expect(unbornBranch.result).toBe("main");
  expect(unbornBranch.calls).toHaveLength(1);

  const unbornIndex = await hostGitIndex(root);
  const unbornStats = await countGitCalls(() => hostGitDiffStats(root));
  expect(unbornStats.result).toEqual({
    files: unbornIndex.files.length,
    additions: unbornIndex.additions,
    deletions: unbornIndex.deletions,
  });
  expect(unbornStats.calls).toHaveLength(3);

  const unbornTree = await countGitCalls(() => hostGitWorkingTreeFiles(root));
  expect(unbornTree.result).toEqual({
    repository: true,
    branch: unbornIndex.branch,
    files: unbornIndex.files,
    additions: unbornIndex.additions,
    deletions: unbornIndex.deletions,
  });
  expect(unbornTree.calls).toHaveLength(4);

  // Commit initial files, then create modified, staged, deleted, and untracked changes.
  writeFileSync(join(root, "b.ts"), "one\ntwo\n");
  writeFileSync(join(root, "c.ts"), "gone1\ngone2\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  writeFileSync(join(root, "b.ts"), "one\nchanged\nextra\n");
  rmSync(join(root, "c.ts"));
  writeFileSync(join(root, "a-untracked.ts"), "u1\nu2\nu3\n");
  writeFileSync(join(root, "d-staged.ts"), "s1\n");
  git("add", "d-staged.ts");

  const fullIndex = await hostGitIndex(root);
  const stats = await countGitCalls(() => hostGitDiffStats(root));
  expect(stats.result).toEqual({
    files: fullIndex.files.length,
    additions: fullIndex.additions,
    deletions: fullIndex.deletions,
  });
  expect(stats.calls).toHaveLength(3);

  const tree = await countGitCalls(() => hostGitWorkingTreeFiles(root));
  expect(tree.result).toEqual({
    repository: true,
    branch: fullIndex.branch,
    files: fullIndex.files,
    additions: fullIndex.additions,
    deletions: fullIndex.deletions,
  });
  expect(tree.result.files.map((f) => f.relative)).toEqual([
    "a-untracked.ts",
    "b.ts",
    "c.ts",
    "d-staged.ts",
  ]);
  expect(tree.calls).toHaveLength(4);

  // Detached HEAD returns null branch.
  git("checkout", "-q", "--detach", "HEAD");
  const detachedBranch = await countGitCalls(() => hostGitBranch(root));
  expect(detachedBranch.result).toBeNull();
  expect(detachedBranch.calls).toHaveLength(1);
  const detachedTree = await countGitCalls(() => hostGitWorkingTreeFiles(root));
  expect(detachedTree.result.branch).toBeNull();
  expect(detachedTree.result.repository).toBe(true);
  expect(detachedTree.calls).toHaveLength(4);
});

it("resolves remote and defaultBranch for origin/HEAD, origin/main, origin/master, and no origin", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-default-")),
  );
  const remote = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-default-remote-")),
  );
  roots.push(root, remote);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
  git("init", "-q", "-b", "develop");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");
  writeFileSync(join(root, "app.ts"), "v1\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  // No origin remote.
  const noRemote = await countGitCalls(() => hostGitRemoteDefaultBranch(root));
  expect(noRemote.result).toEqual({ remote: null, defaultBranch: null });
  expect(noRemote.calls).toHaveLength(3);

  // Custom default branch via origin/HEAD -> origin/develop.
  git("remote", "add", "origin", remote);
  git("push", "-u", "origin", "develop");
  git(
    "symbolic-ref",
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/develop",
  );
  const customHead = await countGitCalls(() =>
    hostGitRemoteDefaultBranch(root),
  );
  expect(customHead.result).toEqual({
    remote: "origin",
    defaultBranch: "develop",
  });
  expect(customHead.calls).toHaveLength(3);

  // Without origin/HEAD, falls back to refs/remotes/origin/master when main is absent.
  git("push", "origin", "HEAD:refs/heads/master");
  git("fetch", "-q", "origin");
  git("symbolic-ref", "-d", "refs/remotes/origin/HEAD");
  const masterFallback = await countGitCalls(() =>
    hostGitRemoteDefaultBranch(root),
  );
  expect(masterFallback.result).toEqual({
    remote: "origin",
    defaultBranch: "master",
  });
  expect(masterFallback.calls).toHaveLength(3);

  // Without origin/HEAD, prefers refs/remotes/origin/main over origin/master.
  git("push", "origin", "HEAD:refs/heads/main");
  git("fetch", "-q", "origin");
  git("remote", "set-head", "origin", "-d");
  const mainFallback = await countGitCalls(() =>
    hostGitRemoteDefaultBranch(root),
  );
  expect(mainFallback.result).toEqual({
    remote: "origin",
    defaultBranch: "main",
  });
  expect(mainFallback.calls).toHaveLength(3);
});

it("batches working-tree diffs with constant git subprocesses, parity, error isolation, and byte-budget slicing", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-workspace-batch-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("config", "core.quotePath", "true");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");

  // Seed 32 tracked files plus special-case files.
  for (let i = 0; i < 32; i++) {
    writeFileSync(
      join(root, `f_${String(i).padStart(2, "0")}.txt`),
      `base ${i}\n`,
    );
  }
  writeFileSync(join(root, "my file.txt"), "space v0\n");
  writeFileSync(join(root, "file missing"), "literal missing v0\n");
  writeFileSync(join(root, "unchanged.txt"), "same\n");
  writeFileSync(join(root, "deleted_wt.txt"), "gone wt\n");
  writeFileSync(join(root, "deleted_staged.txt"), "gone staged\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  // 16 staged modifications, 16 unstaged modifications.
  for (let i = 0; i < 16; i++) {
    const name = `f_${String(i).padStart(2, "0")}.txt`;
    writeFileSync(join(root, name), `staged ${i}\n`);
    git("add", name);
  }
  for (let i = 16; i < 32; i++) {
    const name = `f_${String(i).padStart(2, "0")}.txt`;
    writeFileSync(join(root, name), `unstaged ${i}\n`);
  }
  writeFileSync(join(root, "my file.txt"), "space v1\n");
  writeFileSync(join(root, "file missing"), "literal missing v1\n");
  rmSync(join(root, "deleted_wt.txt"));
  git("rm", "-q", "deleted_staged.txt");
  writeFileSync(join(root, "untracked.txt"), "fresh\n");
  writeFileSync(join(root, "bin.dat"), Buffer.from([0x61, 0x00, 0x62]));
  const oversized = Buffer.alloc(1024 * 1024 + 64, 0x78);
  writeFileSync(join(root, "huge_wt.txt"), oversized);
  writeFileSync(join(root, "huge_staged.txt"), oversized);
  git("add", "huge_staged.txt");

  // 1. 32-file batch uses constant 2 git subprocesses (status + cat-file --batch).
  const batch32 = Array.from({ length: 32 }, (_, i) => ({
    relative: `f_${String(i).padStart(2, "0")}.txt`,
    staged: i < 16,
    untracked: false,
  }));
  const run32 = await countGitCalls(() => hostFileDiffsBatch(root, batch32));
  expect(run32.result.nextOffset).toBeNull();
  expect(run32.result.items).toHaveLength(32);
  expect(run32.calls).toHaveLength(2);
  expect(run32.calls.some((args) => args.includes("status"))).toBe(true);
  expect(
    run32.calls.some(
      (args) => args.includes("cat-file") && args.includes("--batch"),
    ),
  ).toBe(true);
  for (let i = 0; i < 32; i++) {
    const item = run32.result.items[i];
    expect(item.ok).toBe(true);
    if (item.ok) {
      const single = await hostFileDiff(
        root,
        batch32[i].relative,
        batch32[i].staged,
      );
      expect(item.diff).toEqual(single);
    }
  }

  // 2. All-untracked batch skips cat-file completely (only 1 git subprocess).
  const untrackedRun = await countGitCalls(() =>
    hostFileDiffsBatch(root, [
      { relative: "untracked.txt", staged: false, untracked: true },
    ]),
  );
  expect(untrackedRun.calls).toHaveLength(1);
  expect(untrackedRun.result.items).toEqual([
    {
      ok: true,
      diff: {
        path: "untracked.txt",
        relative: "untracked.txt",
        status: "untracked",
        original: "",
        current: "fresh\n",
        binary: false,
        tooLarge: false,
      },
    },
  ]);

  // 3. Mixed edge cases: special paths, deleted, binary, tooLarge, invalid path, unchanged file.
  const mixedReqs = [
    { relative: "my file.txt", staged: false, untracked: false },
    { relative: "file missing", staged: false, untracked: false },
    { relative: "deleted_wt.txt", staged: false, untracked: false },
    { relative: "deleted_staged.txt", staged: true, untracked: false },
    { relative: "bin.dat", staged: false, untracked: true },
    { relative: "huge_wt.txt", staged: false, untracked: true },
    { relative: "huge_staged.txt", staged: true, untracked: false },
    { relative: "../escape.txt", staged: false, untracked: false },
    { relative: ".git/config", staged: false, untracked: false },
    { relative: "unchanged.txt", staged: false, untracked: false },
  ];
  const mixed = await hostFileDiffsBatch(root, mixedReqs);
  expect(mixed.nextOffset).toBeNull();
  expect(mixed.items).toHaveLength(mixedReqs.length);
  expect(mixed.items[0]).toEqual({
    ok: true,
    diff: await hostFileDiff(root, "my file.txt", false),
  });
  expect(mixed.items[1]).toEqual({
    ok: true,
    diff: await hostFileDiff(root, "file missing", false),
  });
  expect(mixed.items[2]).toEqual({
    ok: true,
    diff: await hostFileDiff(root, "deleted_wt.txt", false),
  });
  expect(mixed.items[3]).toEqual({
    ok: true,
    diff: await hostFileDiff(root, "deleted_staged.txt", true),
  });
  expect(mixed.items[4]).toMatchObject({
    ok: true,
    diff: { relative: "bin.dat", binary: true, original: "", current: "" },
  });
  expect(mixed.items[5]).toMatchObject({
    ok: true,
    diff: {
      relative: "huge_wt.txt",
      tooLarge: true,
      original: "",
      current: "",
    },
  });
  expect(mixed.items[6]).toMatchObject({
    ok: true,
    diff: {
      relative: "huge_staged.txt",
      tooLarge: true,
      original: "",
      current: "",
    },
  });
  expect(mixed.items[7]).toEqual({
    ok: false,
    error: "Path is outside the workspace",
  });
  expect(mixed.items[8]).toEqual({
    ok: false,
    error: "Path is outside the workspace",
  });
  expect(mixed.items[9]).toEqual({
    ok: false,
    error: "File has no uncommitted changes",
  });

  // 4. Byte-budget slicing & continuation reassembles all 32 items in exact order.
  const reassembled = [];
  let cursor = 0;
  let slices = 0;
  while (cursor < batch32.length) {
    const part = await hostFileDiffsBatch(root, batch32.slice(cursor), {
      maxResponseBytes: 1200,
    });
    expect(part.items.length).toBeGreaterThan(0);
    reassembled.push(...part.items);
    slices++;
    if (part.nextOffset === null) {
      cursor = batch32.length;
    } else {
      expect(part.nextOffset).toBe(part.items.length);
      cursor += part.nextOffset;
    }
  }
  expect(slices).toBeGreaterThan(1);
  expect(reassembled).toEqual(run32.result.items);

  // 5. Server hard cap rejects batches above MAX_DIFF_BATCH_FILES.
  const tooMany = Array.from({ length: MAX_DIFF_BATCH_FILES + 1 }, () => ({
    relative: "f_00.txt",
    staged: true,
  }));
  await expect(hostFileDiffsBatch(root, tooMany)).rejects.toThrow(
    `Too many files in one request (at most ${MAX_DIFF_BATCH_FILES})`,
  );
});

it("caches hostFilePaths across repeated and concurrent queries and invalidates on mutations and .git/index updates", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-file-paths-cache-")),
  );
  roots.push(root);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  git("init", "-q");
  git("config", "user.name", "Cache Test");
  git("config", "user.email", "cache@example.test");
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src", "alpha.ts"), "export const a = 1;\n");
  writeFileSync(join(root, "src", "beta.ts"), "export const b = 2;\n");
  git("add", ".");
  git("commit", "-qm", "initial");

  // 10 consecutive searches / index calls only spawn 1 pair of git subprocesses (rev-parse + ls-files).
  const sequential = await countGitCalls(async () => {
    const results: string[][] = [];
    for (let i = 0; i < 10; i++) {
      results.push(await indexHostFiles(root));
    }
    return results;
  });
  expect(sequential.calls).toHaveLength(2);
  expect(sequential.result[0]).toEqual(["src/alpha.ts", "src/beta.ts"]);
  expect(sequential.result[9]).toEqual(["src/alpha.ts", "src/beta.ts"]);

  // Mutating the array returned by indexHostFiles does not pollute the cache.
  sequential.result[0].push("mutated.ts");
  expect(await indexHostFiles(root)).toEqual(["src/alpha.ts", "src/beta.ts"]);

  // Concurrent requests after invalidation share a single git enumeration pair.
  invalidateHostFilePaths(root);
  const concurrent = await countGitCalls(() =>
    Promise.all([
      indexHostFiles(root),
      searchHostFiles(root, "alpha"),
      searchHostFiles(root, "beta"),
      indexHostFiles(root),
    ]),
  );
  expect(concurrent.calls).toHaveLength(2);
  expect(concurrent.result[0]).toEqual(["src/alpha.ts", "src/beta.ts"]);
  expect(concurrent.result[1].map((entry) => entry.path)).toEqual([
    "src/alpha.ts",
  ]);
  expect(concurrent.result[2].map((entry) => entry.path)).toEqual([
    "src/beta.ts",
  ]);

  // createHostPath invalidates the cache so the newly created file is immediately searchable.
  await createHostPath(root, "src", "gamma.ts", false);
  expect(
    (await searchHostFiles(root, "gamma")).map((entry) => entry.path),
  ).toEqual(["src/gamma.ts"]);

  // hostGitAction("discard") removes the untracked file and invalidates the cache immediately.
  await hostGitAction(root, "discard", "src/gamma.ts");
  expect(await searchHostFiles(root, "gamma")).toEqual([]);

  // External .git/index change (git add) is detected automatically without manual invalidation.
  writeFileSync(join(root, "src", "delta.ts"), "export const d = 4;\n");
  git("add", "src/delta.ts");
  expect(
    (await searchHostFiles(root, "delta")).map((entry) => entry.path),
  ).toEqual(["src/delta.ts"]);

  // Worktree `.git` file pointer also detects external .git/index changes automatically.
  const wtParent = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-file-paths-wt-")),
  );
  roots.push(wtParent);
  const wtDir = join(wtParent, "wt");
  git("worktree", "add", "-q", "-b", "wt-cache-test", wtDir);
  expect(await indexHostFiles(wtDir)).toEqual(["src/alpha.ts", "src/beta.ts"]);
  writeFileSync(join(wtDir, "src", "epsilon.ts"), "export const e = 5;\n");
  execFileSync("git", ["add", "src/epsilon.ts"], { cwd: wtDir });
  expect(
    (await searchHostFiles(wtDir, "epsilon")).map((entry) => entry.path),
  ).toEqual(["src/epsilon.ts"]);
});

it("runs hostGitSyncStatus in <= 4 git subprocesses with 0 untracked file reads and matches hostGitIndex", async () => {
  // Non-Git directory: 1 git call.
  const plain = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-sync-plain-")),
  );
  roots.push(plain);
  writeFileSync(join(plain, "note.txt"), "hello\n");
  const plainSync = await countGitCalls(() => hostGitSyncStatus(plain));
  expect(plainSync.result).toEqual({
    branch: null,
    files: 0,
    remote: null,
    upstream: null,
    defaultBranch: null,
    ahead: 0,
    behind: 0,
    aheadOfDefault: 0,
  });
  expect(plainSync.calls).toHaveLength(1);

  // Git repo with bare origin remote.
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-sync-repo-")),
  );
  const remote = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-sync-remote-")),
  );
  roots.push(root, remote);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");

  // Unborn HEAD with untracked file.
  writeFileSync(join(root, "unborn.ts"), "line1\nline2\n");
  const unbornIndex = await hostGitIndex(root);
  const unbornSync = await countGitCalls(() => hostGitSyncStatus(root));
  expect(unbornSync.result).toEqual({
    branch: unbornIndex.branch,
    files: unbornIndex.files.length,
    remote: unbornIndex.remote,
    upstream: unbornIndex.upstream,
    defaultBranch: unbornIndex.defaultBranch,
    ahead: unbornIndex.ahead,
    behind: unbornIndex.behind,
    aheadOfDefault: unbornIndex.aheadOfDefault,
  });
  expect(unbornSync.calls.length).toBeLessThanOrEqual(4);

  // Initial commit + push main + origin/HEAD.
  writeFileSync(join(root, "a.ts"), "one\ntwo\n");
  writeFileSync(join(root, "b.ts"), "keep\n");
  git("add", ".");
  git("commit", "-qm", "initial");
  git("remote", "add", "origin", remote);
  git("push", "-qu", "origin", "main");
  git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main");

  // On default branch with upstream == origin/main: 3 git calls.
  writeFileSync(join(root, "a.ts"), "one\nchanged\n");
  writeFileSync(join(root, "untracked.ts"), "u1\nu2\n");
  git("mv", "b.ts", "b-renamed.ts");
  const mainIndex = await countGitCalls(() => hostGitIndex(root));
  const mainSync = await countGitCalls(() => hostGitSyncStatus(root));
  expect(mainSync.result).toEqual({
    branch: mainIndex.result.branch,
    files: mainIndex.result.files.length,
    remote: mainIndex.result.remote,
    upstream: mainIndex.result.upstream,
    defaultBranch: mainIndex.result.defaultBranch,
    ahead: mainIndex.result.ahead,
    behind: mainIndex.result.behind,
    aheadOfDefault: mainIndex.result.aheadOfDefault,
  });
  expect(mainSync.result.files).toBe(3);
  expect(mainIndex.calls.length).toBeGreaterThanOrEqual(10);
  expect(mainSync.calls.length).toBeLessThanOrEqual(3);

  // Feature branch without upstream, 2 commits ahead of origin/main: 4 git calls.
  git("checkout", "-qb", "feat/light");
  git("add", "-A");
  git("commit", "-qm", "feat 1");
  writeFileSync(join(root, "feat2.ts"), "f2\n");
  git("add", "feat2.ts");
  git("commit", "-qm", "feat 2");
  writeFileSync(join(root, "dirty-untracked.ts"), "secret-untracked\n");

  const featNoUpstreamIndex = await countGitCalls(() => hostGitIndex(root));
  const featNoUpstreamSync = await countGitCalls(() => hostGitSyncStatus(root));
  expect(featNoUpstreamSync.result).toEqual({
    branch: featNoUpstreamIndex.result.branch,
    files: featNoUpstreamIndex.result.files.length,
    remote: featNoUpstreamIndex.result.remote,
    upstream: featNoUpstreamIndex.result.upstream,
    defaultBranch: featNoUpstreamIndex.result.defaultBranch,
    ahead: featNoUpstreamIndex.result.ahead,
    behind: featNoUpstreamIndex.result.behind,
    aheadOfDefault: featNoUpstreamIndex.result.aheadOfDefault,
  });
  expect(featNoUpstreamSync.result).toMatchObject({
    branch: "feat/light",
    files: 1,
    remote: "origin",
    upstream: null,
    defaultBranch: "main",
    ahead: 2,
    behind: 0,
    aheadOfDefault: 2,
  });
  expect(featNoUpstreamIndex.calls.length).toBeGreaterThanOrEqual(11);
  expect(featNoUpstreamSync.calls.length).toBeLessThanOrEqual(4);

  // Push feature branch so upstream is origin/feat/light (ahead=0, aheadOfDefault=2): 4 git calls.
  git("push", "-qu", "origin", "feat/light");
  const featUpstreamIndex = await countGitCalls(() => hostGitIndex(root));
  const featUpstreamSync = await countGitCalls(() => hostGitSyncStatus(root));
  expect(featUpstreamSync.result).toEqual({
    branch: featUpstreamIndex.result.branch,
    files: featUpstreamIndex.result.files.length,
    remote: featUpstreamIndex.result.remote,
    upstream: featUpstreamIndex.result.upstream,
    defaultBranch: featUpstreamIndex.result.defaultBranch,
    ahead: featUpstreamIndex.result.ahead,
    behind: featUpstreamIndex.result.behind,
    aheadOfDefault: featUpstreamIndex.result.aheadOfDefault,
  });
  expect(featUpstreamSync.result).toMatchObject({
    branch: "feat/light",
    upstream: "origin/feat/light",
    ahead: 0,
    behind: 0,
    aheadOfDefault: 2,
  });
  expect(featUpstreamSync.calls.length).toBeLessThanOrEqual(4);

  // Detached HEAD: <= 4 git calls.
  git("checkout", "-q", "--detach", "HEAD");
  const detachedIndex = await hostGitIndex(root);
  const detachedSync = await countGitCalls(() => hostGitSyncStatus(root));
  expect(detachedSync.result).toEqual({
    branch: detachedIndex.branch,
    files: detachedIndex.files.length,
    remote: detachedIndex.remote,
    upstream: detachedIndex.upstream,
    defaultBranch: detachedIndex.defaultBranch,
    ahead: detachedIndex.ahead,
    behind: detachedIndex.behind,
    aheadOfDefault: detachedIndex.aheadOfDefault,
  });
  expect(detachedSync.calls.length).toBeLessThanOrEqual(4);
});

it("sees external untracked changes after two seconds or immediately on a tree refresh", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-external-")),
  );
  roots.push(root);
  execFileSync("git", ["init", "-q"], { cwd: root });
  const clock = vi.spyOn(Date, "now").mockReturnValue(1000);
  try {
    expect(await indexHostFiles(root)).toEqual([]);
    writeFileSync(join(root, "external.ts"), "");
    clock.mockReturnValue(2999);
    expect(await indexHostFiles(root)).toEqual([]);
    clock.mockReturnValue(3000);
    expect(await indexHostFiles(root)).toEqual(["external.ts"]);
    renameSync(join(root, "external.ts"), join(root, "renamed.ts"));
    expect(
      (await searchHostFiles(root, "renamed", true)).map((f) => f.path),
    ).toEqual(["renamed.ts"]);
    rmSync(join(root, "renamed.ts"));
    await listHostFiles(root, "");
    expect(await indexHostFiles(root)).toEqual([]);
  } finally {
    clock.mockRestore();
  }
});

it("chunks Git pathspecs by 256-arg and 16 KiB limits with 4-byte per-arg overhead", () => {
  expect(MAX_GIT_PATHSPEC_ARGS).toBe(256);
  expect(MAX_GIT_PATHSPEC_BYTES).toBe(16 * 1024);
  expect(chunkGitPathspecs([])).toEqual([]);
  expect(
    chunkGitPathspecs(["a.ts", "b.ts", "c.ts", "d.ts", "e.ts"], 2, 1000),
  ).toEqual([["a.ts", "b.ts"], ["c.ts", "d.ts"], ["e.ts"]]);
  // Clamps maxArgs < 1 to 1 so iteration always progresses.
  expect(chunkGitPathspecs(["a.ts", "b.ts"], 0, 1000)).toEqual([
    ["a.ts"],
    ["b.ts"],
  ]);
  // Each "abcd" is 4 bytes + 4 bytes overhead = 8 bytes; maxBytes = 16 fits 2 items (16 <= 16).
  expect(chunkGitPathspecs(["abcd", "efgh", "ijkl"], 100, 16)).toEqual([
    ["abcd", "efgh"],
    ["ijkl"],
  ]);
  // Multi-byte UTF-8 path still makes forward progress even when larger than maxBytes.
  expect(chunkGitPathspecs(["日本語ファイル.ts", "a.ts"], 100, 10)).toEqual([
    ["日本語ファイル.ts"],
    ["a.ts"],
  ]);
  // Default 256-arg limit splits 260 short paths into 256 + 4.
  const manyShort = Array.from({ length: 260 }, (_, i) => `f${i}.ts`);
  const shortChunks = chunkGitPathspecs(manyShort);
  expect(shortChunks.map((c) => c.length)).toEqual([256, 4]);
  // Default 16 KiB byte limit splits 120 paths of 160 bytes each (120 * 164 = 19,680 > 16,384).
  const longPaths = Array.from(
    { length: 120 },
    (_, i) => `${"a".repeat(150)}-${String(i).padStart(4, "0")}.txt`,
  );
  const longChunks = chunkGitPathspecs(longPaths);
  expect(longChunks.length).toBeGreaterThan(1);
  expect(longChunks.flat()).toEqual(longPaths);
});

it("handles literal pathspecs, merge conflicts, duplicate paths, untracked, and deleted files in hostFileDiffVersions", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-diff-versions-edges-")),
  );
  roots.push(root);
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" });
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");

  const specialPaths =
    process.platform === "win32"
      ? ["[a].txt", "-dash.txt"]
      : ["[a].txt", "-dash.txt", "*.txt", "file?.txt", ":(exclude)a.txt"];

  writeFileSync(join(root, "a.txt"), "base-a\n");
  writeFileSync(join(root, "conflict.txt"), "base\n");
  writeFileSync(join(root, "deleted-unstaged.txt"), "gone-unstaged\n");
  writeFileSync(join(root, "deleted-staged.txt"), "gone-staged\n");
  for (const name of specialPaths) {
    writeFileSync(join(root, name), `content:${name}\n`);
  }
  git("add", "--", ".");
  git("commit", "-qm", "base");

  // Create a 3-way merge conflict on conflict.txt (stages 1, 2, 3).
  git("checkout", "-qb", "side");
  writeFileSync(join(root, "conflict.txt"), "side-change\n");
  git("add", "--", "conflict.txt");
  git("commit", "-qm", "side");
  git("checkout", "-q", "main");
  writeFileSync(join(root, "conflict.txt"), "main-change\n");
  git("add", "--", "conflict.txt");
  git("commit", "-qm", "main");
  try {
    git("merge", "side");
  } catch {
    // Expected merge conflict.
  }

  // Create untracked, unstaged-deleted, and staged-deleted files.
  writeFileSync(join(root, "untracked.txt"), "new-file\n");
  rmSync(join(root, "deleted-unstaged.txt"));
  git("rm", "-q", "--", "deleted-staged.txt");

  const head = git("rev-parse", "HEAD").trim();
  const requestFiles = [
    ...specialPaths.map((relative) => ({
      relative,
      staged: true,
      unstaged: true,
    })),
    { relative: "conflict.txt", staged: true, unstaged: true },
    // Duplicate entries (exact and differently normalized) must be deduplicated.
    { relative: "a.txt", staged: true, unstaged: false },
    { relative: "./a.txt", staged: false, unstaged: true },
    { relative: "a.txt", staged: false, unstaged: true },
    { relative: "untracked.txt", staged: false, unstaged: true },
    { relative: "deleted-unstaged.txt", staged: false, unstaged: true },
    { relative: "deleted-staged.txt", staged: true, unstaged: false },
  ];

  const { result, calls } = await countGitCalls(() =>
    hostFileDiffVersions(root, head, requestFiles),
  );
  const lsCalls = calls.filter((args) => args.includes("ls-files"));
  expect(lsCalls).toHaveLength(1);
  expect(lsCalls[0]).toContain("--literal-pathspecs");
  const pathArgs = lsCalls[0].slice(lsCalls[0].indexOf("--") + 1);
  expect(pathArgs).not.toContain(".");
  // "a.txt" appears only once despite 3 entries referencing it.
  expect(pathArgs.filter((p) => p === "a.txt")).toHaveLength(1);

  for (const name of specialPaths) {
    const stageLines = result[`staged:${name}`].index.trim().split("\n");
    expect(stageLines).toHaveLength(1);
    expect(stageLines[0]).toMatch(/^100644 [0-9a-f]{40} 0$/);
    expect(result[`unstaged:${name}`].disk).not.toBeNull();
  }

  // Merge conflict preserves all 3 stages (1, 2, 3) concatenated with newlines.
  const conflictStages = result["staged:conflict.txt"].index.trim().split("\n");
  expect(conflictStages).toHaveLength(3);
  expect(conflictStages.map((line) => line.split(" ")[2])).toEqual([
    "1",
    "2",
    "3",
  ]);
  expect(result["unstaged:conflict.txt"].index).toBe(
    result["staged:conflict.txt"].index,
  );

  // Deduplicated paths must not repeat stage lines in the index value.
  expect(result["staged:a.txt"].index.trim().split("\n")).toHaveLength(1);
  expect(result["unstaged:./a.txt"].index).toBe(result["staged:a.txt"].index);
  expect(result["unstaged:a.txt"].index).toBe(result["staged:a.txt"].index);

  // Untracked and deleted edge cases.
  expect(result["unstaged:untracked.txt"].index).toBe("");
  expect(result["unstaged:untracked.txt"].disk).not.toBeNull();
  expect(result["unstaged:deleted-unstaged.txt"].index).toMatch(
    /^100644 [0-9a-f]{40} 0\n$/,
  );
  expect(result["unstaged:deleted-unstaged.txt"].disk).toBeNull();
  expect(result["staged:deleted-staged.txt"].index).toBe("");
  expect(result["staged:deleted-staged.txt"].disk).toBeNull();
});

it("scopes and batches ls-files pathspecs by count and byte limits in hostFileDiffVersions", async () => {
  const root = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-diff-versions-batch-")),
  );
  roots.push(root);
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" });
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  git("config", "user.name", "Workspace Test");
  git("config", "user.email", "workspace@example.test");

  // Create 270 short tracked files and 120 long tracked files (> 16 KiB total).
  const shortPaths: string[] = [];
  for (let i = 0; i < 270; i++) {
    const rel = `short/f-${String(i).padStart(3, "0")}.txt`;
    shortPaths.push(rel);
  }
  mkdirSync(join(root, "short"), { recursive: true });
  for (const rel of shortPaths) {
    writeFileSync(join(root, rel), `${rel}\n`);
  }

  const longDir = `long/${"segment-".repeat(16)}dir`;
  mkdirSync(join(root, longDir), { recursive: true });
  const longPaths: string[] = [];
  for (let i = 0; i < 120; i++) {
    const rel = `${longDir}/long-file-name-${String(i).padStart(4, "0")}.txt`;
    longPaths.push(rel);
    writeFileSync(join(root, rel), `${i}\n`);
  }

  git("add", "--", ".");
  git("commit", "-qm", "initial");
  const head = git("rev-parse", "HEAD").trim();

  // Regression: querying 3 changed files in a repo with 390 tracked files only passes those 3 paths.
  const subset = [shortPaths[0], shortPaths[10], shortPaths[20]];
  const smallRun = await countGitCalls(() =>
    hostFileDiffVersions(
      root,
      head,
      subset.map((relative) => ({ relative, staged: true, unstaged: true })),
    ),
  );
  const smallLsCalls = smallRun.calls.filter((args) =>
    args.includes("ls-files"),
  );
  expect(smallLsCalls).toHaveLength(1);
  expect(smallLsCalls[0].slice(2)).toEqual([
    "--literal-pathspecs",
    "ls-files",
    "--stage",
    "-z",
    "--",
    ...subset,
  ]);
  for (const rel of subset) {
    expect(smallRun.result[`staged:${rel}`].index).toMatch(
      /^100644 [0-9a-f]{40} 0\n$/,
    );
  }

  // Count-based batching: 270 paths (> 256) splits into 2 ls-files calls.
  const countRun = await countGitCalls(() =>
    hostFileDiffVersions(
      root,
      head,
      shortPaths.map((relative) => ({
        relative,
        staged: true,
        unstaged: false,
      })),
    ),
  );
  const countLsCalls = countRun.calls.filter((args) =>
    args.includes("ls-files"),
  );
  expect(countLsCalls).toHaveLength(2);
  for (const call of countLsCalls) {
    expect(call).toContain("--literal-pathspecs");
    expect(call.slice(call.indexOf("--") + 1).length).toBeLessThanOrEqual(
      MAX_GIT_PATHSPEC_ARGS,
    );
  }
  expect(Object.keys(countRun.result)).toHaveLength(270);
  expect(countRun.result[`staged:${shortPaths[269]}`].index).toMatch(
    /^100644 [0-9a-f]{40} 0\n$/,
  );

  // Byte-based batching: 120 long paths (> 16 KiB) splits into multiple ls-files calls.
  const byteRun = await countGitCalls(() =>
    hostFileDiffVersions(
      root,
      head,
      longPaths.map((relative) => ({
        relative,
        staged: true,
        unstaged: false,
      })),
    ),
  );
  const byteLsCalls = byteRun.calls.filter((args) => args.includes("ls-files"));
  expect(byteLsCalls.length).toBeGreaterThan(1);
  for (const call of byteLsCalls) {
    expect(call).toContain("--literal-pathspecs");
    const args = call.slice(call.indexOf("--") + 1);
    const totalBytes = args.reduce(
      (sum, path) => sum + Buffer.byteLength(path, "utf8") + 4,
      0,
    );
    expect(totalBytes).toBeLessThanOrEqual(MAX_GIT_PATHSPEC_BYTES);
  }
  expect(Object.keys(byteRun.result)).toHaveLength(120);
  expect(byteRun.result[`staged:${longPaths[119]}`].index).toMatch(
    /^100644 [0-9a-f]{40} 0\n$/,
  );
});

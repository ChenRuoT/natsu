import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const worktreeListProbe = vi.hoisted(() => ({
  active: false,
  listCalls: 0,
}));

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  const customSymbol = Symbol.for("nodejs.util.promisify.custom");
  const record = (file: unknown, args: unknown) => {
    if (
      worktreeListProbe.active &&
      file === "git" &&
      Array.isArray(args) &&
      args[0] === "worktree" &&
      args[1] === "list"
    ) {
      worktreeListProbe.listCalls++;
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
  return { ...actual, execFile };
});

import { HostEngine } from "./engine";
import {
  createHostWorktree,
  hostWorktrees,
  invalidateHostWorktreeCache,
  renameHostWorktreeBranch,
  resolveHostWorktreeAsync,
  WORKTREE_RESOLVE_TTL_MS,
  worktreePickerItems,
} from "./git-worktrees";
import { readProject, runGitAction } from "./mobile-project";
import { HostStore } from "./store";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  worktreeListProbe.active = false;
  worktreeListProbe.listCalls = 0;
  invalidateHostWorktreeCache();
  vi.restoreAllMocks();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

it.each([false, true])(
  "applies generated worktree names only to retained sessions (deleted: %s)",
  async (deleted) => {
    const cwd = mkdtempSync(
      join(realpathSync.native(tmpdir()), "natsu-host-names-"),
    );
    const git = (...args: string[]) => execFileSync("git", args, { cwd });
    git("init", "-q");
    git("checkout", "-q", "-b", "main");
    writeFileSync(join(cwd, "file.txt"), "initial\n");
    git("add", "file.txt");
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "commit",
      "-q",
      "-m",
      "initial",
    );
    const store = new HostStore(join(cwd, "host.db"));
    const title = vi.fn(async () => ({
      title: "Fix remote naming",
      workItem: null,
    }));
    let finishBranch!: (branch: string) => void;
    const branch = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          finishBranch = resolve;
        }),
    );
    const engine = new HostEngine(store, {
      codex: {
        send: async () => {},
        cancel: async () => {},
        stop: async () => {},
        bind: () => {},
        approve: () => {},
        answer: () => {},
        generateTitle: title,
        generateBranchName: branch,
      },
    });
    const project = store.addProject(cwd, "Test");
    const root = (await hostWorktrees(cwd)).defaultRoot;
    cleanups.push(async () => {
      await engine.close();
      store.close();
      rmSync(root, { recursive: true, force: true });
      rmSync(cwd, { recursive: true, force: true });
    });
    const tree = await createHostWorktree(cwd, "natsu/12345678", "HEAD", false);
    const { sessionId } = await engine.command({
      type: "create",
      commandId: "create-named",
      projectId: project.id,
      worktreeCwd: tree.path,
      autoWorktreeBranch: tree.branch!,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    await engine.command({
      type: "send",
      commandId: "first",
      sessionId,
      text: "Fix remote session and worktree naming",
    });
    await vi.waitFor(() => expect(branch).toHaveBeenCalledTimes(1));
    if (deleted) {
      await vi.waitFor(() =>
        expect(store.session(sessionId).status).toBe("idle"),
      );
      store.deleteSession(sessionId);
      const logged = vi.spyOn(console, "debug").mockImplementation(() => {});
      try {
        finishBranch("remote-naming");
        await vi.waitFor(() =>
          expect(logged).toHaveBeenCalledWith(
            "[natsu] remote worktree branch",
            expect.any(Error),
          ),
        );
        expect(
          (await hostWorktrees(cwd)).worktrees.find(
            (item) => item.path === tree.path,
          )?.branch,
        ).toBe("natsu/12345678");
      } finally {
        logged.mockRestore();
      }
      return;
    }
    finishBranch("remote-naming");
    await vi.waitFor(() => {
      expect(store.session(sessionId).session).toMatchObject({
        title: "codex · Fix remote naming",
        branch: "natsu/remote-naming",
        worktreeCwd: tree.path,
      });
    });
    expect(
      (await hostWorktrees(cwd)).worktrees.find(
        (item) => item.path === tree.path,
      )?.branch,
    ).toBe("natsu/remote-naming");
    expect(title).toHaveBeenCalledTimes(1);
    expect(branch).toHaveBeenCalledTimes(1);
    await engine.command({
      type: "send",
      commandId: "second",
      sessionId,
      text: "More work",
    });
    await vi.waitFor(() =>
      expect(store.session(sessionId).status).toBe("idle"),
    );
    expect(title).toHaveBeenCalledTimes(1);
    expect(branch).toHaveBeenCalledTimes(1);
    await expect(
      renameHostWorktreeBranch(cwd, tree.path, "natsu/12345678", "natsu/other"),
    ).rejects.toThrow("changed");
  },
);

it("creates registered host worktrees and binds new sessions to the selected checkout", async () => {
  const cwd = mkdtempSync(
    join(realpathSync.native(tmpdir()), "natsu-host-worktrees-"),
  );
  const git = (...args: string[]) => execFileSync("git", args, { cwd });
  git("init", "-q");
  git("checkout", "-q", "-b", "main");
  writeFileSync(join(cwd, "file.txt"), "initial\n");
  git("add", "file.txt");
  git(
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "commit",
    "-q",
    "-m",
    "initial",
  );
  git("branch", "existing");
  const store = new HostStore(join(cwd, "host.db"));
  const engine = new HostEngine(store, {
    codex: {
      send: async () => {},
      cancel: async () => {},
      stop: async () => {},
      bind: () => {},
      approve: () => {},
      answer: () => {},
    },
  });
  const project = store.addProject(cwd, "Test");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(async () => {
    await engine.close();
    store.close();
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  const tree = await createHostWorktree(cwd, "feature/task", "HEAD", false);
  expect(tree).toMatchObject({
    branch: "feature/task",
    isMain: false,
    missing: false,
  });
  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
  const listed = await hostWorktrees(cwd);
  expect(listed.worktrees.map((item) => item.branch)).toEqual([
    "main",
    "feature/task",
  ]);
  const receipt = await engine.command({
    type: "create",
    commandId: "worktree-session",
    projectId: project.id,
    worktreeCwd: tree.path,
    harness: "codex",
    model: "codex:test",
    runtimeMode: "supervised",
  });
  expect(store.session(receipt.sessionId).session.cwd).toBe(tree.path);
  await expect(
    engine.command({
      type: "create",
      commandId: "outside",
      projectId: project.id,
      worktreeCwd: tmpdir(),
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    }),
  ).rejects.toThrow("Choose an available worktree");
  await expect(
    createHostWorktree(cwd, "feature/task", "HEAD", false),
  ).rejects.toThrow("already has a working copy");
  const existing = await createHostWorktree(cwd, "existing", "HEAD", true);
  expect(existing.branch).toBe("existing");
});

it("caches only picker items within TTL, detects deleted directories, and invalidates on create", async () => {
  const cwd = mkdtempSync(
    join(realpathSync.native(tmpdir()), "natsu-host-wt-cache-"),
  );
  const git = (...args: string[]) => execFileSync("git", args, { cwd });
  git("init", "-q");
  git("checkout", "-q", "-b", "main");
  writeFileSync(join(cwd, "file.txt"), "initial\n");
  git("add", "file.txt");
  git(
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "commit",
    "-q",
    "-m",
    "initial",
  );
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  const tree = await createHostWorktree(cwd, "feature/cached", "HEAD", false);
  worktreeListProbe.listCalls = 0;
  worktreeListProbe.active = true;

  // Cold cache: runs git worktree list once.
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: tree.path,
    name: tree.branch,
  });
  expect(worktreeListProbe.listCalls).toBe(1);

  // Warm cache: 0 additional git worktree list calls.
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: tree.path,
    name: tree.branch,
  });
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: tree.path,
    name: tree.branch,
  });
  expect(worktreeListProbe.listCalls).toBe(1);

  // Creating another worktree invalidates the cache immediately.
  const second = await createHostWorktree(cwd, "feature/second", "HEAD", false);
  worktreeListProbe.listCalls = 0;
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: second.path,
    name: second.branch,
  });
  expect(worktreeListProbe.listCalls).toBe(1);
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: second.path,
    name: second.branch,
  });
  expect(worktreeListProbe.listCalls).toBe(1);

  // After TTL expires, refreshes via git worktree list.
  const baseNow = Date.now();
  const nowSpy = vi
    .spyOn(Date, "now")
    .mockReturnValue(baseNow + WORKTREE_RESOLVE_TTL_MS + 1);
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: second.path,
    name: second.branch,
  });
  expect(worktreeListProbe.listCalls).toBe(2);
  nowSpy.mockRestore();

  // Removing a worktree directory is caught immediately even within TTL.
  rmSync(tree.path, { recursive: true, force: true });
  await expect(resolveHostWorktreeAsync(cwd, tree.path)).rejects.toThrow(
    "Choose an available worktree",
  );

  expect(await worktreePickerItems(cwd)).toHaveLength(1);
  mkdirSync(tree.path);
  const file = join(tree.path, "file.txt");
  writeFileSync(file, "replacement");
  const params = {
    worktreePath: tree.path,
    path: "file.txt",
    action: "stageAll",
  };
  await expect(readProject("project.file", cwd, params)).rejects.toThrow(
    "Choose an available worktree",
  );
  execFileSync("git", ["init", "-q"], { cwd: tree.path });
  await expect(runGitAction(cwd, params)).rejects.toThrow(
    "Choose an available worktree",
  );
  expect(
    execFileSync("git", ["ls-files"], { cwd: tree.path, encoding: "utf8" }),
  ).toBe("");
  rmSync(tree.path, { recursive: true });
  mkdirSync(tree.path);
  writeFileSync(
    join(tree.path, ".git"),
    readFileSync(join(second.path, ".git")),
  );
  await expect(resolveHostWorktreeAsync(cwd, tree.path)).rejects.toThrow(
    "Choose an available worktree",
  );
  rmSync(tree.path, { recursive: true });
  const outside = join(root, "outside");
  mkdirSync(outside);
  symlinkSync(
    outside,
    tree.path,
    process.platform === "win32" ? "junction" : "dir",
  );
  await expect(resolveHostWorktreeAsync(cwd, tree.path)).rejects.toThrow(
    "Choose an available worktree",
  );
  rmSync(tree.path, { recursive: true });
  git("worktree", "prune");
  git("worktree", "add", tree.path, "feature/cached");
  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
});

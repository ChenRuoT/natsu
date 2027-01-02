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
  discoverHostWorktrees,
  type HostWorktrees,
  hostWorktreeProbe,
  hostWorktrees,
  invalidateHostWorktreeCache,
  renameHostWorktreeBranch,
  resolveHostWorktreeAsync,
  WORKTREE_RESOLVE_TTL_MS,
  worktreePickerItems,
} from "./git-worktrees";
import { readProject, runGitAction } from "./mobile-project";
import { HostStore } from "./store";
import { WorkspaceCommands } from "./workspace-commands";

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
  const send = vi.fn(async () => {});
  const engine = new HostEngine(store, {
    codex: {
      send,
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
  await worktreePickerItems(cwd);
  git("worktree", "remove", tree.path);
  mkdirSync(tree.path);
  execFileSync("git", ["init", "-q"], { cwd: tree.path });
  for (const type of ["send", "compact"] as const) {
    await expect(
      engine.command({
        type,
        commandId: type,
        sessionId: receipt.sessionId,
        text: "test",
      }),
    ).rejects.toThrow("Choose an available worktree");
  }
  expect(send).not.toHaveBeenCalled();
});

function createTestRepo(prefix: string) {
  const cwd = mkdtempSync(join(realpathSync.native(tmpdir()), prefix));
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
  return { cwd, git };
}

it("caches only picker items within TTL, detects deleted directories, and invalidates on create", async () => {
  const { cwd, git } = createTestRepo("natsu-host-wt-cache-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  const tree = await createHostWorktree(cwd, "feature/cached", "HEAD", false);
  worktreeListProbe.listCalls = 0;
  worktreeListProbe.active = true;

  expect(WORKTREE_RESOLVE_TTL_MS).toBe(5000);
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

it("resolves linked worktrees with zero Git subprocesses and deduplicates concurrent discoverHostWorktrees probes", async () => {
  const { cwd } = createTestRepo("natsu-wt-cache-burst-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });
  const tree = await createHostWorktree(cwd, "feature/burst", "HEAD", false);
  invalidateHostWorktreeCache();

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");
  worktreeListProbe.listCalls = 0;
  worktreeListProbe.active = true;

  // Linked worktree resolution uses pure-filesystem ownership verification with 0 Git subprocesses.
  const burst = await Promise.all(
    Array.from({ length: 20 }, () => resolveHostWorktreeAsync(cwd, tree.path)),
  );
  expect(burst).toEqual(Array.from({ length: 20 }, () => tree.path));
  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
  expect(probeSpy).not.toHaveBeenCalled();
  expect(worktreeListProbe.listCalls).toBe(0);

  // Concurrent discoverHostWorktrees burst shares 1 in-flight git worktree probe.
  const discoveryBurst = await Promise.all(
    Array.from({ length: 20 }, () => discoverHostWorktrees(cwd)),
  );
  expect(
    discoveryBurst.every((item) =>
      item.worktrees.some(
        (entry) => entry.path === tree.path && !entry.missing,
      ),
    ),
  ).toBe(true);
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Subsequent sequential discovery re-probes rather than reusing a completed list.
  await discoverHostWorktrees(cwd);
  expect(probeSpy).toHaveBeenCalledTimes(2);
});

it("prevents stale in-flight refreshes from evicting newer in-flight entries on invalidateHostWorktreeCache(cwd)", async () => {
  const repoA = createTestRepo("natsu-wt-gen-a-");
  const repoB = createTestRepo("natsu-wt-gen-b-");
  cleanups.push(() => {
    rmSync(repoA.cwd, { recursive: true, force: true });
    rmSync(repoB.cwd, { recursive: true, force: true });
  });

  const deferred = () => {
    let resolve!: (value: HostWorktrees & { common: string }) => void;
    const promise = new Promise<HostWorktrees & { common: string }>((res) => {
      resolve = res;
    });
    return { promise, resolve };
  };

  const aGen1 = deferred();
  const aGen2 = deferred();
  const bGen1 = deferred();
  let aCalls = 0;
  const spy = vi
    .spyOn(hostWorktreeProbe, "list")
    .mockImplementation((targetCwd) => {
      if (targetCwd === repoB.cwd) return bGen1.promise;
      aCalls++;
      return aCalls === 1 ? aGen1.promise : aGen2.promise;
    });

  // Start concurrent probes for A and B.
  const staleA = hostWorktrees(repoA.cwd);
  const probeB1 = hostWorktrees(repoB.cwd);
  expect(spy).toHaveBeenCalledTimes(2);

  // Invalidate only A while both are in flight.
  invalidateHostWorktreeCache(repoA.cwd);

  // Start generation 2 for A (two concurrent callers share aGen2).
  const freshA1 = hostWorktrees(repoA.cwd);
  const freshA2 = hostWorktrees(repoA.cwd);
  // B's in-flight probe was unaffected by invalidating A.
  const probeB2 = hostWorktrees(repoB.cwd);
  expect(spy).toHaveBeenCalledTimes(3);

  // Stale generation 1 for A resolves first; it must not drop aGen2.
  aGen1.resolve({
    common: join(repoA.cwd, ".git"),
    worktrees: [
      {
        path: repoA.cwd,
        branch: "main",
        head: "old",
        isMain: true,
        missing: false,
      },
    ],
    defaultRoot: `${repoA.cwd}-worktrees`,
  });
  await expect(staleA).rejects.toThrow("invalidated");

  // A third generation 2 caller still joins aGen2.
  const freshA3 = hostWorktrees(repoA.cwd);
  expect(spy).toHaveBeenCalledTimes(3);

  // B resolves and both concurrent callers receive the same result.
  bGen1.resolve({
    common: join(repoB.cwd, ".git"),
    worktrees: [
      {
        path: repoB.cwd,
        branch: "main",
        head: "b-head",
        isMain: true,
        missing: false,
      },
    ],
    defaultRoot: `${repoB.cwd}-worktrees`,
  });
  const [b1, b2] = await Promise.all([probeB1, probeB2]);
  expect(b1.worktrees[0].head).toBe("b-head");
  expect(b2.worktrees[0].head).toBe("b-head");

  // Generation 2 for A resolves and all three concurrent callers receive it.
  aGen2.resolve({
    common: join(repoA.cwd, ".git"),
    worktrees: [
      {
        path: repoA.cwd,
        branch: "main",
        head: "new",
        isMain: true,
        missing: false,
      },
    ],
    defaultRoot: `${repoA.cwd}-worktrees`,
  });
  const [r1, r2, r3] = await Promise.all([freshA1, freshA2, freshA3]);
  expect(r1.worktrees[0].head).toBe("new");
  expect(r2.worktrees[0].head).toBe("new");
  expect(r3.worktrees[0].head).toBe("new");
  expect(spy).toHaveBeenCalledTimes(3);
});

it("immediately exposes created and renamed worktrees to resolveHostWorktreeAsync and WorkspaceCommands", async () => {
  const { cwd } = createTestRepo("natsu-wt-mutate-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  const store = new HostStore(join(cwd, "host.db"));
  store.addProject(cwd, "Mutate");
  const commands = new WorkspaceCommands(store, async (_id, action) =>
    action(),
  );
  cleanups.push(() => {
    store.close();
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  // Prime the picker cache before mutation.
  await worktreePickerItems(cwd);

  // Create worktree: invalidates picker cache and is immediately visible.
  const created = await createHostWorktree(
    cwd,
    "natsu/abcdef12",
    "HEAD",
    false,
  );
  expect(await resolveHostWorktreeAsync(cwd, created.path)).toBe(created.path);
  const stats = (await commands.run("stat_files", {
    paths: [join(created.path, "file.txt")],
  })) as Array<{ path: string; mtimeMs: number | null }>;
  expect(typeof stats[0].mtimeMs).toBe("number");

  // Rename branch: invalidates picker cache and immediately reflects the new branch name.
  const renamed = await renameHostWorktreeBranch(
    cwd,
    created.path,
    "natsu/abcdef12",
    "natsu/renamed-branch",
  );
  expect(renamed.branch).toBe("natsu/renamed-branch");
  expect(await worktreePickerItems(cwd)).toContainEqual({
    path: created.path,
    name: "natsu/renamed-branch",
  });
});

it("preserves zero-subprocess fast paths and invalid path rejection in resolveHostWorktreeAsync", async () => {
  const { cwd } = createTestRepo("natsu-wt-fastpath-");
  const aliasCwd = `${cwd}-alias`;
  const symlinkPath = `${cwd}-link`;
  const linkType = process.platform === "win32" ? "junction" : "dir";
  symlinkSync(cwd, aliasCwd, linkType);
  symlinkSync(cwd, symlinkPath, linkType);
  cleanups.push(() => {
    rmSync(symlinkPath, { force: true });
    rmSync(aliasCwd, { force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  expect(await resolveHostWorktreeAsync(cwd, undefined)).toBe(cwd);
  expect(await resolveHostWorktreeAsync(cwd, null)).toBe(cwd);
  expect(await resolveHostWorktreeAsync(cwd, "")).toBe(cwd);
  expect(await resolveHostWorktreeAsync(cwd, cwd)).toBe(cwd);
  expect(await resolveHostWorktreeAsync(cwd, symlinkPath)).toBe(cwd);

  await expect(resolveHostWorktreeAsync(aliasCwd, cwd)).rejects.toThrow(
    "Choose an available worktree of this project",
  );
  await expect(resolveHostWorktreeAsync(cwd, 123)).rejects.toThrow(
    "Invalid working copy",
  );
  await expect(resolveHostWorktreeAsync(cwd, `${cwd}\0bad`)).rejects.toThrow(
    "Invalid working copy",
  );
  await expect(resolveHostWorktreeAsync(cwd, "a".repeat(4097))).rejects.toThrow(
    "Invalid working copy",
  );

  expect(probeSpy).not.toHaveBeenCalled();
});

it.each(["project", "global"])(
  "rejects a shared picker and discovery probe on %s invalidation",
  async (scope) => {
    const { cwd } = createTestRepo("natsu-wt-retire-");
    const root = (await hostWorktrees(cwd)).defaultRoot;
    cleanups.push(() => {
      rmSync(root, { recursive: true, force: true });
      rmSync(cwd, { recursive: true, force: true });
    });
    await createHostWorktree(cwd, "test", "HEAD", false);
    const snapshot = await hostWorktreeProbe.list(cwd);
    const gate = Promise.withResolvers<typeof snapshot>();
    const spy = vi
      .spyOn(hostWorktreeProbe, "list")
      .mockReturnValueOnce(gate.promise);
    const discovery = discoverHostWorktrees(cwd);
    await vi.waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    const picker = worktreePickerItems(cwd);
    const rejected = Promise.all(
      [discovery, picker].map((p) => expect(p).rejects.toThrow("invalidated")),
    );
    invalidateHostWorktreeCache(scope === "project" ? cwd : undefined);
    gate.resolve(snapshot);
    await rejected;
    expect(spy).toHaveBeenCalledTimes(1);
    await Promise.all(
      Array.from({ length: 20 }, () => worktreePickerItems(cwd)),
    );
    await Promise.all(
      Array.from({ length: 20 }, () => worktreePickerItems(cwd)),
    );
    expect(spy).toHaveBeenCalledTimes(2);
  },
);

it("verifies tampered worktrees in real time with zero subprocesses in resolveHostWorktreeAsync", async () => {
  const { cwd } = createTestRepo("natsu-wt-tamper-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });
  const first = await createHostWorktree(cwd, "feature/first", "HEAD", false);
  const second = await createHostWorktree(cwd, "feature/second", "HEAD", false);

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");
  worktreeListProbe.listCalls = 0;
  worktreeListProbe.active = true;

  expect(await resolveHostWorktreeAsync(cwd, first.path)).toBe(first.path);

  // 1. Deleted directory
  rmSync(first.path, { recursive: true, force: true });
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  // 2. Replaced with plain directory
  mkdirSync(first.path);
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  // 3. Re-initialized with git init
  execFileSync("git", ["init", "-q"], { cwd: first.path });
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  // 4. Copied .git pointer file from another worktree
  rmSync(first.path, { recursive: true, force: true });
  mkdirSync(first.path);
  writeFileSync(
    join(first.path, ".git"),
    readFileSync(join(second.path, ".git")),
  );
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  // 5. Symlinked .git marker pointing to another worktree's .git file
  rmSync(join(first.path, ".git"), { force: true });
  symlinkSync(join(second.path, ".git"), join(first.path, ".git"));
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  // 6. Replaced with symlink to outside directory
  rmSync(first.path, { recursive: true, force: true });
  const outside = join(root, "outside");
  mkdirSync(outside, { recursive: true });
  symlinkSync(
    outside,
    first.path,
    process.platform === "win32" ? "junction" : "dir",
  );
  await expect(resolveHostWorktreeAsync(cwd, first.path)).rejects.toThrow(
    "Choose an available worktree of this project",
  );

  expect(probeSpy).not.toHaveBeenCalled();
  expect(worktreeListProbe.listCalls).toBe(0);
});

it("resolves non-standard project layouts (linked worktree, separate git-dir, and repo subdirectory)", async () => {
  const base = mkdtempSync(
    join(realpathSync.native(tmpdir()), "natsu-wt-layouts-"),
  );
  const separateGitDir = join(base, "separate.git");
  const separateRepo = join(base, "separate-repo");
  const separateTree = join(base, "separate-tree");
  mkdirSync(separateRepo, { recursive: true });
  const runGit = (cwd: string, ...args: string[]) =>
    execFileSync("git", args, { cwd });
  runGit(separateRepo, "init", "-q", "--separate-git-dir", separateGitDir);
  runGit(separateRepo, "checkout", "-q", "-b", "main");
  writeFileSync(join(separateRepo, "a.txt"), "hello\n");
  runGit(separateRepo, "add", "a.txt");
  runGit(
    separateRepo,
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "commit",
    "-q",
    "-m",
    "init",
  );
  runGit(separateRepo, "worktree", "add", "-q", "-b", "wt", separateTree);

  const subDir = join(separateRepo, "packages", "app");
  mkdirSync(subDir, { recursive: true });

  const std = createTestRepo("natsu-wt-layout-std-");
  const wt1 = join(base, "std-wt1");
  const wt2 = join(base, "std-wt2");
  std.git("worktree", "add", "-q", "-b", "wt1", wt1);
  std.git("worktree", "add", "-q", "-b", "wt2", wt2);

  cleanups.push(() => {
    rmSync(base, { recursive: true, force: true });
    rmSync(std.cwd, { recursive: true, force: true });
  });

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  // Separate --git-dir project -> linked worktree (0 subprocesses)
  expect(await resolveHostWorktreeAsync(separateRepo, separateTree)).toBe(
    separateTree,
  );
  // Linked worktree registered as project -> sibling linked worktree and main checkout (0 subprocesses)
  expect(await resolveHostWorktreeAsync(wt1, wt2)).toBe(wt2);
  expect(await resolveHostWorktreeAsync(wt1, std.cwd)).toBe(std.cwd);
  expect(probeSpy).not.toHaveBeenCalled();

  // Repo subdirectory registered as project -> falls back safely to discoverHostWorktrees
  expect(await resolveHostWorktreeAsync(subDir, separateTree)).toBe(
    separateTree,
  );
  expect(probeSpy).toHaveBeenCalledTimes(1);
});

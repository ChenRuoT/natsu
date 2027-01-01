import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { HostEngine } from "./engine";
import {
  createHostWorktree,
  type HostWorktrees,
  hostWorktreeProbe,
  hostWorktrees,
  invalidateHostWorktrees,
  renameHostWorktreeBranch,
  resolveHostWorktreeAsync,
} from "./git-worktrees";
import { HostStore } from "./store";
import { WorkspaceCommands } from "./workspace-commands";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  vi.restoreAllMocks();
  invalidateHostWorktrees();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

it.each([false, true])(
  "applies generated worktree names only to retained sessions (deleted: %s)",
  async (deleted) => {
    const cwd = mkdtempSync(join(tmpdir(), "natsu-host-names-"));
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
  const cwd = mkdtempSync(join(tmpdir(), "natsu-host-worktrees-"));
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

function createTestRepo(prefix: string) {
  const cwd = realpathSync.native(mkdtempSync(join(tmpdir(), prefix)));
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

it("deduplicates 20 concurrent resolveHostWorktreeAsync calls on cold burst and hits TTL cache on warm burst", async () => {
  const { cwd } = createTestRepo("natsu-wt-cache-burst-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });
  const tree = await createHostWorktree(cwd, "feature/burst", "HEAD", false);
  invalidateHostWorktrees();

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  // Cold burst: 20 concurrent resolutions trigger only 1 git worktree list probe.
  const cold = await Promise.all(
    Array.from({ length: 20 }, () => resolveHostWorktreeAsync(cwd, tree.path)),
  );
  expect(cold).toEqual(Array.from({ length: 20 }, () => tree.path));
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Warm burst within 5s TTL: 0 additional probes.
  const warm = await Promise.all(
    Array.from({ length: 20 }, () => resolveHostWorktreeAsync(cwd, tree.path)),
  );
  expect(warm).toEqual(Array.from({ length: 20 }, () => tree.path));
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Explicit fresh refresh bypasses TTL and updates cache.
  const fresh = await hostWorktrees(cwd, { fresh: true });
  expect(fresh.worktrees.some((item) => item.path === tree.path)).toBe(true);
  expect(probeSpy).toHaveBeenCalledTimes(2);
});

it("refreshes cached worktrees after the 5s TTL expires", async () => {
  const { cwd } = createTestRepo("natsu-wt-ttl-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });
  const tree = await createHostWorktree(cwd, "feature/ttl", "HEAD", false);
  invalidateHostWorktrees();

  let now = 100_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Still valid at 4,999 ms.
  now += 4_999;
  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Expired at 5,000 ms.
  now += 1;
  expect(await resolveHostWorktreeAsync(cwd, tree.path)).toBe(tree.path);
  expect(probeSpy).toHaveBeenCalledTimes(2);
});

it("prevents stale in-flight refreshes from polluting cache or evicting newer in-flight entries on invalidateHostWorktrees(cwd)", async () => {
  const repoA = createTestRepo("natsu-wt-gen-a-");
  const repoB = createTestRepo("natsu-wt-gen-b-");
  cleanups.push(() => {
    rmSync(repoA.cwd, { recursive: true, force: true });
    rmSync(repoB.cwd, { recursive: true, force: true });
  });

  const deferred = () => {
    let resolve!: (value: HostWorktrees) => void;
    const promise = new Promise<HostWorktrees>((res) => {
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
  const probeB = hostWorktrees(repoB.cwd);
  expect(spy).toHaveBeenCalledTimes(2);

  // Invalidate only A while both are in flight.
  invalidateHostWorktrees(repoA.cwd);

  // Start generation 2 for A (two concurrent callers share aGen2).
  const freshA1 = hostWorktrees(repoA.cwd);
  const freshA2 = hostWorktrees(repoA.cwd);
  expect(spy).toHaveBeenCalledTimes(3);

  // Stale generation 1 for A resolves first; it must not pollute cache or drop aGen2.
  aGen1.resolve({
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
  await staleA;

  // A third generation 2 caller still joins aGen2.
  const freshA3 = hostWorktrees(repoA.cwd);
  expect(spy).toHaveBeenCalledTimes(3);

  // B's in-flight probe was unaffected by invalidating A and caches normally.
  bGen1.resolve({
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
  await probeB;
  expect((await hostWorktrees(repoB.cwd)).worktrees[0].head).toBe("b-head");
  expect(spy).toHaveBeenCalledTimes(3);

  // Generation 2 for A resolves and populates cache.
  aGen2.resolve({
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
  expect((await hostWorktrees(repoA.cwd)).worktrees[0].head).toBe("new");
  expect(spy).toHaveBeenCalledTimes(3);
});

it("immediately exposes created and renamed worktrees to resolveHostWorktreeAsync and WorkspaceCommands without waiting for TTL", async () => {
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

  // Prime the shared cache before mutation.
  await hostWorktrees(cwd);
  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  // Create worktree: invalidates and immediately warms cache.
  const created = await createHostWorktree(
    cwd,
    "natsu/abcdef12",
    "HEAD",
    false,
  );
  const probesAfterCreate = probeSpy.mock.calls.length;

  // Both resolveHostWorktreeAsync and WorkspaceCommands see the new worktree with 0 extra probes.
  expect(await resolveHostWorktreeAsync(cwd, created.path)).toBe(created.path);
  const stats = (await commands.run("stat_files", {
    paths: [join(created.path, "file.txt")],
  })) as Array<{ path: string; mtimeMs: number | null }>;
  expect(typeof stats[0].mtimeMs).toBe("number");
  expect(probeSpy).toHaveBeenCalledTimes(probesAfterCreate);

  // Rename branch: invalidates and immediately warms cache with the new branch name.
  const renamed = await renameHostWorktreeBranch(
    cwd,
    created.path,
    "natsu/abcdef12",
    "natsu/renamed-branch",
  );
  expect(renamed.branch).toBe("natsu/renamed-branch");
  const probesAfterRename = probeSpy.mock.calls.length;

  const cached = await hostWorktrees(cwd);
  expect(
    cached.worktrees.find((item) => item.path === created.path)?.branch,
  ).toBe("natsu/renamed-branch");
  expect(probeSpy).toHaveBeenCalledTimes(probesAfterRename);
});

it("recovers via a single deduplicated forced refresh when a worktree is added externally within the TTL window", async () => {
  const { cwd, git } = createTestRepo("natsu-wt-external-");
  const root = (await hostWorktrees(cwd)).defaultRoot;
  const externalPath = join(root, "wt-external");
  cleanups.push(() => {
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });

  // Prime the cache before external CLI adds a worktree.
  await hostWorktrees(cwd);
  git("worktree", "add", "-q", "-b", "external-branch", externalPath);
  const resolvedExternal = realpathSync.native(externalPath);

  const probeSpy = vi.spyOn(hostWorktreeProbe, "list");

  // 20 concurrent resolutions on the newly added external worktree trigger only 1 forced refresh.
  const results = await Promise.all(
    Array.from({ length: 20 }, () =>
      resolveHostWorktreeAsync(cwd, resolvedExternal),
    ),
  );
  expect(results).toEqual(Array.from({ length: 20 }, () => resolvedExternal));
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Subsequent resolution hits the updated cache with 0 probes.
  expect(await resolveHostWorktreeAsync(cwd, resolvedExternal)).toBe(
    resolvedExternal,
  );
  expect(probeSpy).toHaveBeenCalledTimes(1);

  // Non-existent path does not trigger a redundant forced refresh and preserves error text.
  await expect(
    resolveHostWorktreeAsync(cwd, join(root, "does-not-exist")),
  ).rejects.toThrow("Choose an available worktree of this project");
  expect(probeSpy).toHaveBeenCalledTimes(1);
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
  expect(await resolveHostWorktreeAsync(aliasCwd, cwd)).toBe(aliasCwd);
  expect(await resolveHostWorktreeAsync(aliasCwd, symlinkPath)).toBe(aliasCwd);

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

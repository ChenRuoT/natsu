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

const probes = vi.hoisted(() => ({
  active: false,
  gitCalls: [] as string[][],
  ghCalls: [] as string[][],
  readFiles: [] as string[],
  ghStub: null as
    | null
    | ((args: string[]) => Promise<{ stdout: string; stderr: string }>),
}));

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  const customSymbol = Symbol.for("nodejs.util.promisify.custom");
  const record = (file: unknown, args: unknown) => {
    if (!probes.active || !Array.isArray(args)) return;
    if (file === "git") probes.gitCalls.push(args.map(String));
    if (file === "gh") probes.ghCalls.push(args.map(String));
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
        if (args[0] === "gh" && probes.ghStub && Array.isArray(args[1])) {
          return probes.ghStub(args[1].map(String));
        }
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

vi.mock("node:fs/promises", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:fs/promises")>();
  return {
    ...actual,
    readFile: ((...args: Parameters<typeof actual.readFile>) => {
      if (probes.active && typeof args[0] === "string") {
        probes.readFiles.push(args[0]);
      }
      return actual.readFile(...args);
    }) as typeof actual.readFile,
  };
});

import * as gitWorktrees from "./git-worktrees";
import { hostOpenPr, invalidateHostPrCache } from "./pr-status";
import { HostStore } from "./store";
import * as workspace from "./workspace";
import { WorkspaceCommands } from "./workspace-commands";

async function measure<T>(action: () => Promise<T>): Promise<{
  result: T;
  gitCalls: string[][];
  readFiles: string[];
}> {
  probes.gitCalls = [];
  probes.readFiles = [];
  probes.active = true;
  try {
    const result = await action();
    return {
      result,
      gitCalls: [...probes.gitCalls],
      readFiles: [...probes.readFiles],
    };
  } finally {
    probes.active = false;
  }
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  probes.active = false;
  probes.ghCalls = [];
  probes.ghStub = null;
  invalidateHostPrCache();
  vi.restoreAllMocks();
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

function fixture() {
  // Use the same native resolution as fs/promises.realpath in the host,
  // including expansion of Windows short directory names such as RUNNER~1.
  const home = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-selected-git-")),
  );
  const store = new HostStore(join(home, "host.db"));
  cleanups.push(() => {
    store.close();
    rmSync(home, { recursive: true, force: true });
  });
  const commands = new WorkspaceCommands(store, async (_id, action) =>
    action(),
  );
  const repo = (name = "a", initial = true) => {
    const cwd = join(home, name);
    mkdirSync(cwd, { recursive: true });
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
    git("init", "-q", "-b", "main");
    git("config", "user.name", "Test");
    git("config", "user.email", "test@example.com");
    git("config", "commit.gpgsign", "false");
    git("config", "core.autocrlf", "false");
    const write = (file: string, content: string) =>
      writeFileSync(join(cwd, file), content);
    if (initial) {
      for (const file of ["chosen.txt", "other.txt", "deleted.txt"])
        write(file, "old\n");
      git("add", ".");
      git("commit", "-q", "-m", "Initial");
    }
    store.addProject(cwd, name);
    commands.invalidateRoots();
    return { cwd, git, write };
  };
  return { home, commands, repo };
}

const apiRoot = (path: string) =>
  process.platform === "win32" ? path.replace(/\\/g, "/") : path;

it("commits only selected working files and preserves other staging and repos", async () => {
  const { commands, repo } = fixture();
  const a = repo("a"),
    b = repo("b");
  a.write("other.txt", "unrelated staged\n");
  a.git("add", "other.txt");
  a.write("chosen.txt", "partial staging\n");
  a.git("add", "chosen.txt");
  a.write("chosen.txt", "selected work\n");
  b.write("chosen.txt", "second repo work\n");
  const bHead = b.git("rev-parse", "HEAD");
  await commands.run("git_commit", {
    cwd: a.cwd,
    message: "Selected",
    paths: ["chosen.txt"],
  });
  expect(a.git("show", "HEAD:chosen.txt")).toBe("selected work");
  expect(a.git("show", "HEAD:other.txt")).toBe("old");
  expect(a.git("show", ":other.txt")).toBe("unrelated staged");
  expect(a.git("diff", "--cached", "--name-only")).toBe("other.txt");
  expect(b.git("rev-parse", "HEAD")).toBe(bHead);
  expect(readFileSync(join(b.cwd, "chosen.txt"), "utf8")).toBe(
    "second repo work\n",
  );
  await commands.run("git_commit", {
    cwd: a.cwd,
    message: "Existing staged workflow",
  });
  expect(a.git("show", "HEAD:other.txt")).toBe("unrelated staged");
});

it("generates context for selected added and deleted files without reading excluded changes or altering the index", async () => {
  const { commands, repo } = fixture();
  const { cwd, git, write } = repo();
  write("other.txt", "EXCLUDED_SECRET\n");
  write("chosen.txt", "partial staging\n");
  git("add", ".");
  write("chosen.txt", "selected work\n");
  write("new.txt", "new selected work\n");
  rmSync(join(cwd, "deleted.txt"));
  git("add", "deleted.txt");
  const before = readFileSync(join(cwd, ".git/index"));
  const paths = ["chosen.txt", "new.txt", "deleted.txt"];
  const context = (await commands.run("git_staged_context", {
    cwd,
    paths,
  })) as { summary: string; patch: string };
  expect(context.patch).toContain("+selected work");
  expect(context.patch).toContain("+new selected work");
  expect(context.patch).toContain("deleted file mode");
  expect(context.patch).not.toContain("EXCLUDED_SECRET");
  expect(context.summary).not.toContain("other.txt");
  expect(readFileSync(join(cwd, ".git/index"))).toEqual(before);
  await commands.run("git_commit", {
    cwd,
    message: "Selected add and delete",
    paths,
  });
  expect(git("ls-tree", "--name-only", "HEAD").split("\n")).toEqual([
    "chosen.txt",
    "new.txt",
    "other.txt",
  ]);
  expect(git("show", ":other.txt")).toBe("EXCLUDED_SECRET");
});

it("supports the first commit while leaving other staged new files out", async () => {
  const { commands, repo } = fixture();
  const { cwd, git, write } = repo("new", false);
  write("chosen.txt", "chosen\n");
  write("other.txt", "other\n");
  git("add", "other.txt");
  const context = (await commands.run("git_staged_context", {
    cwd,
    paths: ["chosen.txt"],
  })) as { patch: string };
  expect(context.patch).toContain("+chosen");
  await commands.run("git_commit", {
    cwd,
    message: "First",
    paths: ["chosen.txt"],
  });
  expect(git("ls-tree", "--name-only", "HEAD")).toBe("chosen.txt");
  expect(git("diff", "--cached", "--name-only")).toBe("other.txt");
});

it("rejects invalid and cross-repo selections before touching staging", async () => {
  const { commands, repo } = fixture();
  const { cwd, git, write } = repo();
  repo("a/nested");
  mkdirSync(join(cwd, "folder"));
  write("folder/child.txt", "new\n");
  git("add", "folder/child.txt");
  rmSync(join(cwd, "folder"), { recursive: true });
  write("chosen.txt", "unstaged\n");
  const index = readFileSync(join(cwd, ".git/index"));
  for (const invalid of [
    "",
    "../escape",
    ".git/config",
    "./chosen.txt",
    "nested/chosen.txt",
    "folder",
    "missing.txt",
  ]) {
    const args = { cwd, message: "Invalid", paths: ["chosen.txt", invalid] };
    await expect(commands.run("git_commit", args)).rejects.toThrow();
    await expect(commands.run("git_staged_context", args)).rejects.toThrow();
    expect(readFileSync(join(cwd, ".git/index"))).toEqual(index);
  }
  await expect(
    commands.run("git_commit", { cwd, message: "Empty", paths: [] }),
  ).rejects.toThrow();
  await expect(
    commands.run("git_commit", {
      cwd,
      message: "Amend",
      amend: true,
      paths: ["chosen.txt"],
    }),
  ).rejects.toThrow("cannot amend");
});

it.skipIf(process.platform === "win32")(
  "treats wildcard, pathspec, newline and backslash filenames literally",
  async () => {
    const { commands, repo } = fixture();
    const { cwd, git, write } = repo();
    const paths = [
      "*",
      ":(glob)*",
      "-flag",
      "line\nbreak",
      "back\\slash",
      "hello é.txt",
    ];
    for (const path of paths) write(path, "literal\n");
    write("other.txt", "excluded\n");
    await commands.run("git_commit", { cwd, message: "Literal", paths });
    for (const path of paths)
      expect(git("show", `HEAD:${path}`)).toBe("literal");
    expect(git("show", "HEAD:other.txt")).toBe("old");
  },
);

it("locates each checkout and deleted parents while enforcing host boundaries", async () => {
  const { home, commands, repo } = fixture();
  const a = repo("a"),
    b = repo("b");
  repo("a/nested");
  const tree = join(home, "tree");
  a.git("worktree", "add", "-b", "other", tree);
  commands.invalidateRoots();
  const relatives = [
    "deleted/folder/file.txt",
    "chosen.txt",
    "chosen.txt",
    "nested/chosen.txt",
  ];
  const roots = [a.cwd, b.cwd, tree, a.cwd];
  expect(
    await commands.run("git_locate_files", {
      paths: relatives.map((path, i) => join(roots[i], path)),
    }),
  ).toEqual([
    { root: apiRoot(a.cwd), relative: relatives[0] },
    { root: apiRoot(b.cwd), relative: "chosen.txt" },
    { root: apiRoot(tree), relative: "chosen.txt" },
    { root: apiRoot(join(a.cwd, "nested")), relative: "chosen.txt" },
  ]);
  await expect(
    commands.run("git_locate_files", { paths: [join(home, "outside.txt")] }),
  ).rejects.toThrow();
  const outside = join(home, "non-git");
  mkdirSync(outside);
  const store = new HostStore(join(outside, "host.db"));
  cleanups.push(() => store.close());
  store.addProject(outside, "non-git");
  const nonGit = new WorkspaceCommands(store, async (_id, action) => action());
  expect(
    await nonGit.run("git_locate_files", {
      paths: [join(outside, "file.txt")],
    }),
  ).toEqual([null]);
});

it.skipIf(process.platform === "win32")(
  "keeps file symlinks in their checkout and rejects traversal through outside directories",
  async () => {
    const { home, commands, repo } = fixture();
    const { cwd } = repo();
    writeFileSync(join(home, "secret.txt"), "OUTSIDE_SECRET\n");
    symlinkSync(join(home, "secret.txt"), join(cwd, "file-link"));
    symlinkSync(home, join(cwd, "dir-link"));
    expect(
      await commands.run("git_locate_files", {
        paths: [join(cwd, "file-link")],
      }),
    ).toEqual([{ root: apiRoot(cwd), relative: "file-link" }]);
    const context = (await commands.run("git_staged_context", {
      cwd,
      paths: ["file-link"],
    })) as { patch: string };
    expect(context.patch).toContain("new file mode 120000");
    expect(context.patch).not.toContain("OUTSIDE_SECRET");
    await expect(
      commands.run("git_staged_context", {
        cwd,
        paths: ["dir-link/secret.txt"],
      }),
    ).rejects.toThrow();
    await expect(
      commands.run("git_commit", {
        cwd,
        message: "Escape",
        paths: ["dir-link/secret.txt"],
      }),
    ).rejects.toThrow();
  },
);

it("authorizes linked worktrees with zero Git probes while discoverHostWorktrees deduplicates and bounds concurrency to 4", async () => {
  const { home, commands, repo } = fixture();
  const repos = ["p1", "p2", "p3", "p4", "p5", "p6"].map((name) => repo(name));
  const trees = repos.map((r, i) => {
    const tree = join(home, "linked-" + i);
    r.git("worktree", "add", "-b", "linked", tree);
    return tree;
  });
  const paths = Array.from({ length: 64 }, (_, i) =>
    join(trees[i % trees.length], "chosen.txt"),
  );

  const actual = gitWorktrees.hostWorktreeProbe.list;
  let active = 0;
  let maxActive = 0;
  const counts = new Map<string, number>();
  const spy = vi
    .spyOn(gitWorktrees.hostWorktreeProbe, "list")
    .mockImplementation(async (cwd) => {
      active++;
      maxActive = Math.max(maxActive, active);
      counts.set(cwd, (counts.get(cwd) ?? 0) + 1);
      try {
        await new Promise((resolve) => setTimeout(resolve, 15));
        return await actual(cwd);
      } finally {
        active--;
      }
    });

  // 64 concurrent stat_files on linked worktrees use pure-FS verification (0 Git probes).
  const first = (await commands.run("stat_files", { paths })) as Array<{
    path: string;
    mtimeMs: number | null;
  }>;
  expect(first).toHaveLength(64);
  expect(first.every((entry) => typeof entry.mtimeMs === "number")).toBe(true);
  expect(spy).not.toHaveBeenCalled();

  // Direct discoverHostWorktrees burst across 6 repos deduplicates and caps concurrency at 4.
  await Promise.all(
    Array.from({ length: 64 }, (_, i) =>
      gitWorktrees.discoverHostWorktrees(repos[i % repos.length].cwd),
    ),
  );
  expect(spy).toHaveBeenCalledTimes(repos.length);
  for (const r of repos) expect(counts.get(r.cwd)).toBe(1);
  expect(maxActive).toBeLessThanOrEqual(4);
  expect(maxActive).toBeGreaterThan(1);

  // A new discovery wave refreshes membership.
  await Promise.all(
    Array.from({ length: 64 }, (_, i) =>
      gitWorktrees.discoverHostWorktrees(repos[i % repos.length].cwd),
    ),
  );
  expect(spy).toHaveBeenCalledTimes(repos.length * 2);

  // After invalidateRoots(): another 64-call burst still probes each project once.
  commands.invalidateRoots();
  await Promise.all(
    Array.from({ length: 64 }, (_, i) =>
      gitWorktrees.discoverHostWorktrees(repos[i % repos.length].cwd),
    ),
  );
  expect(spy).toHaveBeenCalledTimes(repos.length * 3);
  for (const r of repos) expect(counts.get(r.cwd)).toBe(3);
  expect(maxActive).toBeLessThanOrEqual(4);
});

it("does not pollute cache or drop newer in-flight refreshes when invalidateRoots runs mid-refresh", async () => {
  const { home, commands, repo } = fixture();
  const a = repo("a");
  const tree = join(home, "tree-new");
  a.git("worktree", "add", "-b", "new-branch", tree);
  commands.invalidateRoots();

  const deferred = () => {
    let resolve!: (
      value: gitWorktrees.HostWorktrees & { common: string },
    ) => void;
    const promise = new Promise<
      gitWorktrees.HostWorktrees & { common: string }
    >((res) => {
      resolve = res;
    });
    return { promise, resolve };
  };

  const firstProbe = deferred();
  const secondProbe = deferred();
  let callIndex = 0;
  const spy = vi
    .spyOn(gitWorktrees.hostWorktreeProbe, "list")
    .mockImplementation(() => {
      callIndex++;
      if (callIndex === 1) return firstProbe.promise;
      return secondProbe.promise;
    });

  // Generation 1 starts probing project a.
  const staleCall = gitWorktrees.hostWorktrees(a.cwd);
  await vi.waitFor(() => expect(spy).toHaveBeenCalledTimes(1));

  // Invalidate while generation 1 is still in flight.
  commands.invalidateRoots();

  // Generation 2 starts two concurrent calls that must share one new probe.
  const freshCall1 = gitWorktrees.hostWorktrees(a.cwd);
  const freshCall2 = gitWorktrees.hostWorktrees(a.cwd);
  await vi.waitFor(() => expect(spy).toHaveBeenCalledTimes(2));

  // Stale generation 1 resolves first without the new worktree and is rejected.
  firstProbe.resolve({
    common: join(a.cwd, ".git"),
    worktrees: [
      {
        path: a.cwd,
        branch: "main",
        head: "HEAD",
        isMain: true,
        missing: false,
      },
    ],
    defaultRoot: join(home, "a-worktrees"),
  });
  await expect(staleCall).rejects.toThrow("invalidated");

  // A third generation 2 call still deduplicates onto secondProbe.
  const freshCall3 = gitWorktrees.hostWorktrees(a.cwd);
  expect(spy).toHaveBeenCalledTimes(2);

  // Generation 2 resolves with the new worktree included.
  secondProbe.resolve({
    common: join(a.cwd, ".git"),
    worktrees: [
      {
        path: a.cwd,
        branch: "main",
        head: "HEAD",
        isMain: true,
        missing: false,
      },
      {
        path: tree,
        branch: "new-branch",
        head: "HEAD",
        isMain: false,
        missing: false,
      },
    ],
    defaultRoot: join(home, "a-worktrees"),
  });

  const [res1, res2, res3] = await Promise.all([
    freshCall1,
    freshCall2,
    freshCall3,
  ]);
  expect(res1.worktrees.some((entry) => entry.path === tree)).toBe(true);
  expect(res2.worktrees.some((entry) => entry.path === tree)).toBe(true);
  expect(res3.worktrees.some((entry) => entry.path === tree)).toBe(true);

  // A later operation must not reuse a completed discovery.
  await gitWorktrees.hostWorktrees(a.cwd);
  expect(spy).toHaveBeenCalledTimes(3);
});

it("falls back to project.cwd for non-Git projects with zero probes and cleans up in-flight state", async () => {
  const { home } = fixture();
  const nonGitDir = join(home, "plain-folder");
  mkdirSync(nonGitDir, { recursive: true });
  writeFileSync(join(nonGitDir, "note.txt"), "hello\n");
  writeFileSync(join(home, "outside.txt"), "nope\n");

  const store = new HostStore(join(home, "non-git-host.db"));
  cleanups.push(() => store.close());
  store.addProject(nonGitDir, "plain");
  const commands = new WorkspaceCommands(store, async (_id, action) =>
    action(),
  );

  const spy = vi.spyOn(gitWorktrees.hostWorktreeProbe, "list");
  const paths = [
    ...Array.from({ length: 63 }, () => join(nonGitDir, "note.txt")),
    join(home, "outside.txt"),
  ];
  const result = (await commands.run("stat_files", { paths })) as Array<{
    path: string;
    mtimeMs: number | null;
  }>;
  expect(spy).not.toHaveBeenCalled();
  expect(
    result.slice(0, 63).every((entry) => typeof entry.mtimeMs === "number"),
  ).toBe(true);
  expect(result[63].mtimeMs).toBeNull();

  // Direct project access requires no worktree discovery.
  commands.invalidateRoots();
  const retry = (await commands.run("stat_files", {
    paths: [join(nonGitDir, "note.txt")],
  })) as Array<{ path: string; mtimeMs: number | null }>;
  expect(typeof retry[0].mtimeMs).toBe("number");
  expect(spy).not.toHaveBeenCalled();

  // Direct discovery on a non-Git folder rejects cleanly without leaving stale in-flight state.
  await expect(gitWorktrees.discoverHostWorktrees(nonGitDir)).rejects.toThrow();
  await expect(gitWorktrees.discoverHostWorktrees(nonGitDir)).rejects.toThrow();
  expect(spy).toHaveBeenCalledTimes(2);
});

it("uses lightweight git queries without hostGitIndex or untracked reads for diff_stats, history, staged_context, and range_context", async () => {
  const { home, commands, repo } = fixture();
  const remote = join(home, "remote.git");
  mkdirSync(remote, { recursive: true });
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });

  const { cwd, git, write } = repo("proj");
  git("remote", "add", "origin", remote);
  git("push", "-u", "origin", "main");
  git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main");

  // Create a feature branch with a commit ahead of origin/main and a custom base branch.
  git("checkout", "-qb", "develop");
  git("push", "origin", "develop");
  git("checkout", "-qb", "feature");
  write("chosen.txt", "feature line\n");
  git("add", "chosen.txt");
  git("commit", "-q", "-m", "Feature commit");

  // Stage a change and add untracked files to verify untracked files are not read when unnecessary.
  write("other.txt", "staged change\n");
  git("add", "other.txt");
  const untrackedPath = join(cwd, "untracked-noise.txt");
  write("untracked-noise.txt", "line1\nline2\nline3\n");

  // Warm roots cache so worktree discovery does not add git calls to measurements.
  await commands.run("git_diff_index", { cwd });

  const indexSpy = vi.spyOn(workspace, "hostGitIndex");

  // 1. git_diff_stats: <= 3 git subprocesses, no hostGitIndex.
  const fullIndex = (await commands.run("git_diff_index", { cwd })) as {
    files: unknown[];
    additions: number;
    deletions: number;
  };
  expect(indexSpy).toHaveBeenCalledTimes(1);
  indexSpy.mockClear();

  const statsRun = await measure(() => commands.run("git_diff_stats", { cwd }));
  expect(statsRun.result).toEqual({
    files: fullIndex.files.length,
    additions: fullIndex.additions,
    deletions: fullIndex.deletions,
  });
  expect(indexSpy).not.toHaveBeenCalled();
  expect(statsRun.gitCalls.length).toBeLessThanOrEqual(3);

  // 2. git_history: no hostGitIndex, 0 untracked file reads, includes origin/main tip.
  const historyRun = await measure(() =>
    commands.run("git_history", { cwd, limit: 10 }),
  );
  const history = historyRun.result as {
    head: string | null;
    commits: Array<{ subject: string }>;
  };
  expect(history.head).toBeTruthy();
  expect(history.commits.map((c) => c.subject)).toContain("Feature commit");
  expect(indexSpy).not.toHaveBeenCalled();
  expect(historyRun.readFiles).not.toContain(untrackedPath);
  expect(historyRun.gitCalls.length).toBeLessThanOrEqual(8);

  // 3. git_staged_context (without paths): 1 branch + 2 diff = 3 git calls, no hostGitIndex, 0 untracked reads.
  const stagedRun = await measure(() =>
    commands.run("git_staged_context", { cwd }),
  );
  expect(stagedRun.result).toMatchObject({
    branch: "feature",
    patch: expect.stringContaining("+staged change"),
  });
  expect(indexSpy).not.toHaveBeenCalled();
  expect(stagedRun.readFiles).not.toContain(untrackedPath);
  expect(stagedRun.gitCalls).toHaveLength(3);

  // 3b. git_staged_context (with paths): no hostGitIndex, 0 reads of excluded untracked file.
  const selectedRun = await measure(() =>
    commands.run("git_staged_context", { cwd, paths: ["other.txt"] }),
  );
  expect(selectedRun.result).toMatchObject({
    branch: "feature",
    patch: expect.stringContaining("+staged change"),
  });
  expect(indexSpy).not.toHaveBeenCalled();
  expect(selectedRun.readFiles).not.toContain(untrackedPath);

  // 4a. git_range_context with explicit base (onto): 1 branch + 3 range git calls = 4, no hostGitIndex, 0 untracked reads.
  const rangeOntoRun = await measure(() =>
    commands.run("git_range_context", { cwd, base: "develop" }),
  );
  expect(rangeOntoRun.result).toMatchObject({
    base: "develop",
    head: "feature",
    commitSummary: expect.stringContaining("Feature commit"),
  });
  expect(indexSpy).not.toHaveBeenCalled();
  expect(rangeOntoRun.readFiles).not.toContain(untrackedPath);
  expect(rangeOntoRun.gitCalls).toHaveLength(4);

  // 4b. git_range_context without base (onto): 1 branch + 3 default-branch + 3 range = 7, no hostGitIndex, 0 untracked reads.
  const rangeDefaultRun = await measure(() =>
    commands.run("git_range_context", { cwd }),
  );
  expect(rangeDefaultRun.result).toMatchObject({
    base: "main",
    head: "feature",
    commitSummary: expect.stringContaining("Feature commit"),
  });
  expect(indexSpy).not.toHaveBeenCalled();
  expect(rangeDefaultRun.readFiles).not.toContain(untrackedPath);
  expect(rangeDefaultRun.gitCalls).toHaveLength(7);

  // Invalid base throws "Invalid base branch".
  await expect(
    commands.run("git_range_context", { cwd, base: "..bad" }),
  ).rejects.toThrow("Invalid base branch");

  // Detached HEAD preserves branch: null for staged_context and head: "HEAD" for range_context.
  git("checkout", "-q", "--detach", "HEAD");
  const detachedStaged = (await commands.run("git_staged_context", {
    cwd,
  })) as { branch: string | null };
  expect(detachedStaged.branch).toBeNull();
  const detachedRange = (await commands.run("git_range_context", {
    cwd,
    base: "main",
  })) as { head: string };
  expect(detachedRange.head).toBe("HEAD");
  expect(indexSpy).not.toHaveBeenCalled();

  // Repo with no origin remote throws "Default branch is unknown" when onto is omitted.
  const localOnly = repo("local-only");
  await expect(
    commands.run("git_range_context", { cwd: localOnly.cwd }),
  ).rejects.toThrow("Default branch is unknown");

  // Non-Git directory returns zeros for git_diff_stats and empty history for git_history.
  const nonGitDir = join(home, "non-git-stats");
  mkdirSync(nonGitDir, { recursive: true });
  const store = new HostStore(join(home, "non-git-stats.db"));
  cleanups.push(() => store.close());
  store.addProject(nonGitDir, "non-git-stats");
  const nonGitCommands = new WorkspaceCommands(store, async (_id, action) =>
    action(),
  );
  expect(
    await nonGitCommands.run("git_diff_stats", { cwd: nonGitDir }),
  ).toEqual({
    files: 0,
    additions: 0,
    deletions: 0,
  });
  expect(await nonGitCommands.run("git_history", { cwd: nonGitDir })).toEqual({
    head: null,
    commits: [],
  });
  expect(indexSpy).not.toHaveBeenCalled();
});

it("reports a repository Git cannot read instead of an empty history or a missing default branch", async () => {
  const { commands, repo } = fixture();
  const { cwd } = repo("broken");
  await commands.run("git_history", { cwd });
  writeFileSync(join(cwd, ".git", "config"), "[broken\n");
  for (const command of [
    "git_history",
    "git_range_context",
    "git_staged_context",
    "git_diff_stats",
  ])
    await expect(commands.run(command, { cwd }), command).rejects.toThrow(
      "bad config",
    );
});

it("deduplicates parent-directory git probes in git_locate_files and batches git_staged_context / git_commit for 100 files", async () => {
  const { commands, repo } = fixture();
  const { cwd, git, write } = repo("batch");

  // Create 100 files across 4 subdirectories (25 each): 80 modified, 10 new, 10 deleted.
  const dirs = ["d0", "d1", "d2", "d3"];
  for (const dir of dirs) mkdirSync(join(cwd, dir), { recursive: true });
  const relativePaths: string[] = [];
  for (let i = 0; i < 100; i++) {
    const dir = dirs[i % dirs.length];
    const rel = `${dir}/file-${String(i).padStart(3, "0")}.txt`;
    relativePaths.push(rel);
    if (i < 90) write(rel, `initial-${i}\n`);
  }
  git("add", ".");
  git("commit", "-q", "-m", "Seed 90 files");

  for (let i = 0; i < 80; i++) write(relativePaths[i], `updated-${i}\n`);
  for (let i = 80; i < 90; i++) rmSync(join(cwd, relativePaths[i]));
  for (let i = 90; i < 100; i++) write(relativePaths[i], `added-${i}\n`);

  // Warm roots cache so worktree discovery is excluded from per-request git counts.
  await commands.run("git_diff_stats", { cwd });

  // 1. git_locate_files across 4 directories (100 files): exactly 4 rev-parse calls, exact order.
  const absPaths = relativePaths.map((rel) => join(cwd, rel));
  const locateMulti = await measure(() =>
    commands.run("git_locate_files", { paths: absPaths }),
  );
  expect(locateMulti.result).toEqual(
    relativePaths.map((rel) => ({ root: apiRoot(cwd), relative: rel })),
  );
  const revParseMulti = locateMulti.gitCalls.filter((args) =>
    args.includes("rev-parse"),
  );
  expect(revParseMulti).toHaveLength(4);

  // 2. git_locate_files within a single directory (25 files): exactly 1 rev-parse call.
  const singleDirAbs = relativePaths
    .filter((rel) => rel.startsWith("d0/"))
    .map((rel) => join(cwd, rel));
  const locateSingle = await measure(() =>
    commands.run("git_locate_files", { paths: singleDirAbs }),
  );
  expect(
    locateSingle.gitCalls.filter((args) => args.includes("rev-parse")),
  ).toHaveLength(1);

  // 3. git_staged_context for 100 files: 4 rev-parse + 1 ls-files + 1 cat-file --batch-check.
  const stagedRun = await measure(() =>
    commands.run("git_staged_context", { cwd, paths: relativePaths }),
  );
  const context = stagedRun.result as { summary: string; patch: string };
  expect(context.patch).toContain("+updated-0");
  expect(context.patch).toContain("+added-99");
  expect(context.patch).toContain("deleted file mode");

  const validationRevParse = stagedRun.gitCalls.filter(
    (args) => args.includes("rev-parse") && args.includes("--show-toplevel"),
  );
  const lsFilesCalls = stagedRun.gitCalls.filter((args) =>
    args.includes("ls-files"),
  );
  const catFileCalls = stagedRun.gitCalls.filter((args) =>
    args.includes("cat-file"),
  );
  expect(validationRevParse).toHaveLength(4);
  expect(lsFilesCalls).toHaveLength(1);
  expect(catFileCalls).toHaveLength(1);
  expect(catFileCalls[0]).toContain("--batch-check=%(objecttype)");
  expect(
    validationRevParse.length + lsFilesCalls.length + catFileCalls.length,
  ).toBe(6);

  // 4. git_commit for 100 files: uses batched validation and commits all 100 paths.
  const commitRun = await measure(() =>
    commands.run("git_commit", {
      cwd,
      message: "Batch 100 files",
      paths: relativePaths,
    }),
  );
  expect(
    commitRun.gitCalls.filter(
      (args) => args.includes("rev-parse") && args.includes("--show-toplevel"),
    ),
  ).toHaveLength(4);
  expect(
    commitRun.gitCalls.filter((args) => args.includes("ls-files")),
  ).toHaveLength(1);
  expect(
    commitRun.gitCalls.filter((args) => args.includes("cat-file")),
  ).toHaveLength(1);
  expect(git("show", "HEAD:d0/file-000.txt")).toBe("updated-0");
  expect(git("show", "HEAD:d3/file-099.txt")).toBe("added-99");
  expect(() => git("show", "HEAD:d0/file-080.txt")).toThrow();
});

it("chunks git ls-files when more than 256 paths are selected", async () => {
  const { commands, repo } = fixture();
  const { cwd, write } = repo("chunked");
  const paths: string[] = [];
  for (let i = 0; i < 270; i++) {
    const name = `f-${String(i).padStart(3, "0")}.txt`;
    write(name, `v-${i}\n`);
    paths.push(name);
  }
  await commands.run("git_diff_stats", { cwd });

  const run = await measure(() =>
    commands.run("git_staged_context", { cwd, paths }),
  );
  const lsCalls = run.gitCalls.filter((args) => args.includes("ls-files"));
  const catCalls = run.gitCalls.filter((args) => args.includes("cat-file"));
  const revParseCalls = run.gitCalls.filter(
    (args) => args.includes("rev-parse") && args.includes("--show-toplevel"),
  );
  expect(revParseCalls).toHaveLength(1);
  expect(lsCalls).toHaveLength(2);
  expect(catCalls).toHaveLength(1);
});

it("preserves exact error messages for all selected-path boundary and error cases", async () => {
  const { home, commands, repo } = fixture();
  const { cwd, git, write } = repo("edges");
  repo("edges/nested");

  // Existing disk directory
  mkdirSync(join(cwd, "existing-dir"));
  write("existing-dir/a.txt", "a\n");

  // Deleted directory whose child is still in index
  mkdirSync(join(cwd, "indexed-dir"));
  write("indexed-dir/child.txt", "c\n");
  git("add", "indexed-dir/child.txt");
  rmSync(join(cwd, "indexed-dir"), { recursive: true });

  // Deleted directory removed from index (git rm -r) but still a tree in HEAD
  mkdirSync(join(cwd, "head-tree-dir"));
  write("head-tree-dir/leaf.txt", "leaf\n");
  git("add", "head-tree-dir/leaf.txt");

  // File with spaces and special characters
  write("space name (1).txt", "spaces\n");
  git("add", "space name (1).txt");
  git("commit", "-q", "-m", "Add head-tree-dir and spaced file");

  // Remove head-tree-dir from both working tree and index, leaving it only as a tree in HEAD.
  git("rm", "-rq", "head-tree-dir");
  write("space name (1).txt", "spaces updated\n");

  const validContext = (await commands.run("git_staged_context", {
    cwd,
    paths: ["space name (1).txt", "space name (1).txt"],
  })) as { patch: string };
  expect(validContext.patch).toContain("+spaces updated");

  // Exact error messages
  await expect(
    commands.run("git_staged_context", { cwd, paths: [] }),
  ).rejects.toThrow("Select at least one file");

  await expect(
    commands.run("git_staged_context", { cwd, paths: ["../escape"] }),
  ).rejects.toThrow("Invalid selected file path");

  await expect(
    commands.run("git_staged_context", { cwd, paths: ["existing-dir"] }),
  ).rejects.toThrow("Select files rather than directories");

  await expect(
    commands.run("git_staged_context", { cwd, paths: ["indexed-dir"] }),
  ).rejects.toThrow("Select files rather than directories");

  await expect(
    commands.run("git_staged_context", { cwd, paths: ["head-tree-dir"] }),
  ).rejects.toThrow("Select files rather than directories");

  await expect(
    commands.run("git_staged_context", {
      cwd,
      paths: ["nested/chosen.txt"],
    }),
  ).rejects.toThrow("Selected files must belong to this repository");

  await expect(
    commands.run("git_staged_context", { cwd, paths: ["does-not-exist.txt"] }),
  ).rejects.toThrow("Selected file does not exist in this repository");

  // Empty repository (no HEAD): untracked file succeeds, missing file fails.
  const empty = repo("empty-repo", false);
  empty.write("fresh.txt", "fresh\n");
  const emptyContext = (await commands.run("git_staged_context", {
    cwd: empty.cwd,
    paths: ["fresh.txt"],
  })) as { patch: string };
  expect(emptyContext.patch).toContain("+fresh");
  await expect(
    commands.run("git_staged_context", {
      cwd: empty.cwd,
      paths: ["no-such-file.txt"],
    }),
  ).rejects.toThrow("Selected file does not exist in this repository");

  // Request-scoped cache isolation: initializing a nested git repo between requests is detected immediately.
  const sub = join(cwd, "dynamic-sub");
  mkdirSync(sub, { recursive: true });
  write("dynamic-sub/item.txt", "before\n");
  expect(
    await commands.run("git_locate_files", {
      paths: [join(sub, "item.txt")],
    }),
  ).toEqual([{ root: apiRoot(cwd), relative: "dynamic-sub/item.txt" }]);

  execFileSync("git", ["init", "-q", "-b", "main"], { cwd: sub });
  await expect(
    commands.run("git_staged_context", {
      cwd,
      paths: ["dynamic-sub/item.txt"],
    }),
  ).rejects.toThrow("Selected files must belong to this repository");

  // Out-of-bounds symlink directory (non-Windows).
  if (process.platform !== "win32") {
    writeFileSync(join(home, "outside-secret.txt"), "secret\n");
    symlinkSync(home, join(cwd, "escape-dir"));
    await expect(
      commands.run("git_staged_context", {
        cwd,
        paths: ["escape-dir/outside-secret.txt"],
      }),
    ).rejects.toThrow("Path is outside this machine’s projects");
  }
});

it("checks both batch roots and isolates invalid paths at the blob limit", async () => {
  const { commands, repo, home } = fixture();
  const { cwd, write, git } = repo();
  const names = [
    "-字 [1].txt",
    ...(process.platform === "win32"
      ? []
      : ["line\nbreak", "literal\\name", "tab\tfile"]),
  ];
  const limit = 1024 * 1024;
  write("exact", "a".repeat(limit));
  write("over", "a".repeat(limit + 1));
  for (const name of names) write(name, "before");
  git("add", ".");
  git("commit", "-qm", "boundaries");
  const sha = git("rev-parse", "HEAD");
  for (const name of names) write(name, "after");
  write("exact", "new");
  write("over", "new");
  const relatives = [
    "over",
    "../host.db",
    "exact",
    ".git/config",
    "bad\0path",
    ...names,
  ];
  const files = relatives.map((relative) => ({ relative, staged: false }));
  for (const command of [
    "git_file_diffs_batch",
    "git_commit_file_diffs_batch",
  ]) {
    await expect(
      commands.run(command, { cwd: home, sha, relatives, files }),
    ).rejects.toThrow("outside");
    const { items } = (await commands.run(command, {
      cwd,
      sha,
      relatives,
      files,
    })) as { items: unknown[] };
    const commit = command === "git_commit_file_diffs_batch";
    expect(items).toHaveLength(relatives.length);
    expect(items[0]).toMatchObject({
      ok: true,
      diff: { tooLarge: true, current: "", original: "" },
    });
    for (const i of [1, 3, 4])
      expect(items[i]).toMatchObject({ ok: false, error: expect.any(String) });
    expect(items[2]).toMatchObject({
      ok: true,
      diff: {
        tooLarge: false,
        [commit ? "current" : "original"]: "a".repeat(limit),
      },
    });
    for (const [i, relative] of names.entries()) {
      expect(items[i + 5]).toMatchObject({
        ok: true,
        diff: {
          relative,
          original: commit ? "" : "before",
          current: commit ? "before" : "after",
        },
      });
    }
  }
});

it("runs git_file_diffs_batch and git_commit_file_diffs_batch with constant git subprocesses and byte-budget slicing", async () => {
  const { commands, repo } = fixture();
  const { cwd, git, write } = repo("batch-diffs");

  // Warm root cache before measuring subprocess counts.
  await commands.run("git_diff_stats", { cwd });

  // Create 32 files in a root-like initial commit, then modify/add/delete in a second commit.
  const fileNames: string[] = [];
  for (let i = 0; i < 32; i++) {
    const name = `file_${String(i).padStart(2, "0")}.txt`;
    fileNames.push(name);
    write(name, `v1 content ${i}\n`);
  }
  write("bin.dat", "\0binary\x01");
  write("to_delete.txt", "bye\n");
  git("add", ".");
  git("commit", "-q", "-m", "commit 1");
  const firstSha = git("rev-parse", "HEAD");

  for (let i = 0; i < 32; i++) {
    write(fileNames[i], `v2 content ${i}\n`);
  }
  rmSync(join(cwd, "to_delete.txt"));
  write("brand_new.txt", "hello new\n");
  write("huge.txt", "x".repeat(1024 * 1024 + 32));
  git("add", "-A");
  git("commit", "-q", "-m", "commit 2");
  const secondSha = git("rev-parse", "HEAD");

  // 1. Commit batch diff on 32 files spawns exactly 3 git processes (rev-parse sha, rev-parse sha^, cat-file --batch).
  const commitRun = await measure(
    () =>
      commands.run("git_commit_file_diffs_batch", {
        cwd,
        sha: secondSha,
        relatives: fileNames,
      }) as Promise<
        workspace.GitBatchBlob extends never
          ? never
          : {
              items: Array<
                | { ok: true; diff: Record<string, unknown> }
                | { ok: false; error: string }
              >;
              nextOffset: number | null;
            }
      >,
  );
  expect(commitRun.result.nextOffset).toBeNull();
  expect(commitRun.result.items).toHaveLength(32);
  expect(commitRun.gitCalls).toHaveLength(3);
  expect(
    commitRun.gitCalls.filter(
      (args) => args.includes("cat-file") && args.includes("--batch"),
    ),
  ).toHaveLength(1);
  expect(commitRun.gitCalls.some((args) => args.includes("show"))).toBe(false);
  for (let i = 0; i < 32; i++) {
    const item = commitRun.result.items[i];
    expect(item.ok).toBe(true);
    if (item.ok) {
      const single = await commands.run("git_commit_file_diff", {
        cwd,
        sha: secondSha,
        relative: fileNames[i],
      });
      expect(item.diff).toEqual(single);
    }
  }

  // 2. Commit batch diff handles added, deleted, binary, tooLarge, and invalid paths in one call.
  const mixedCommit = (await commands.run("git_commit_file_diffs_batch", {
    cwd,
    sha: secondSha,
    relatives: [
      "brand_new.txt",
      "to_delete.txt",
      "bin.dat",
      "huge.txt",
      "../bad",
    ],
  })) as {
    items: Array<
      { ok: true; diff: Record<string, unknown> } | { ok: false; error: string }
    >;
    nextOffset: number | null;
  };
  expect(mixedCommit.nextOffset).toBeNull();
  expect(mixedCommit.items[0]).toEqual({
    ok: true,
    diff: await commands.run("git_commit_file_diff", {
      cwd,
      sha: secondSha,
      relative: "brand_new.txt",
    }),
  });
  expect(mixedCommit.items[1]).toEqual({
    ok: true,
    diff: await commands.run("git_commit_file_diff", {
      cwd,
      sha: secondSha,
      relative: "to_delete.txt",
    }),
  });
  expect(mixedCommit.items[2]).toMatchObject({
    ok: true,
    diff: { relative: "bin.dat", binary: true, original: "", current: "" },
  });
  expect(mixedCommit.items[3]).toMatchObject({
    ok: true,
    diff: { relative: "huge.txt", tooLarge: true, original: "", current: "" },
  });
  expect(mixedCommit.items[4]).toEqual({
    ok: false,
    error: "Path is outside the workspace",
  });

  // 3. Working-tree batch diff through WorkspaceCommands on 32 files uses 2 git processes.
  for (let i = 0; i < 32; i++) {
    write(fileNames[i], `wt edit ${i}\n`);
  }
  const wtRun = await measure(
    () =>
      commands.run("git_file_diffs_batch", {
        cwd,
        files: fileNames.map((relative) => ({
          relative,
          staged: false,
          untracked: false,
        })),
      }) as Promise<{
        items: Array<{ ok: boolean; diff?: Record<string, unknown> }>;
        nextOffset: number | null;
      }>,
  );
  expect(wtRun.result.nextOffset).toBeNull();
  expect(wtRun.result.items).toHaveLength(32);
  expect(wtRun.gitCalls).toHaveLength(2);
  expect(wtRun.result.items[0]).toMatchObject({
    ok: true,
    diff: {
      relative: "file_00.txt",
      original: "v2 content 0\n",
      current: "wt edit 0\n",
    },
  });

  // 4. Real 12 MiB byte-budget slicing with large ~900 KiB text files.
  const largePayload = "a".repeat(900 * 1024);
  const largeNames: string[] = [];
  for (let i = 0; i < 16; i++) {
    const name = `large_${String(i).padStart(2, "0")}.txt`;
    largeNames.push(name);
    write(name, largePayload);
  }
  const sliced = (await commands.run("git_file_diffs_batch", {
    cwd,
    files: largeNames.map((relative) => ({
      relative,
      staged: false,
      untracked: true,
    })),
  })) as {
    items: Array<{ ok: boolean }>;
    nextOffset: number | null;
  };
  expect(sliced.nextOffset).not.toBeNull();
  expect(sliced.items.length).toBeGreaterThan(0);
  expect(sliced.items.length).toBeLessThan(largeNames.length);
  expect(sliced.nextOffset).toBe(sliced.items.length);
  expect(Buffer.byteLength(JSON.stringify(sliced), "utf8")).toBeLessThan(
    12 * 1024 * 1024,
  );
  const rest = largeNames.slice(sliced.items.length);
  await expect(
    commands.run("git_file_diffs_batch", {
      cwd,
      files: rest.map((relative) => ({ relative })),
    }),
  ).resolves.toMatchObject({
    nextOffset: null,
    items: rest.map((relative) => ({ ok: true, diff: { relative } })),
  });

  // 5. Rejects > MAX_DIFF_BATCH_FILES and invalid commit sha.
  await expect(
    commands.run("git_commit_file_diffs_batch", {
      cwd,
      sha: firstSha,
      relatives: Array.from(
        { length: workspace.MAX_DIFF_BATCH_FILES + 1 },
        () => "file_00.txt",
      ),
    }),
  ).rejects.toThrow("Too many files in one request");
  await expect(
    commands.run("git_commit_file_diffs_batch", {
      cwd,
      sha: "not-a-sha",
      relatives: ["file_00.txt"],
    }),
  ).rejects.toThrow("Invalid commit");
});

it("shares PR cache across git_pr_status and hostOpenPr, short-circuits default branch, and invalidates on git_pr_create", async () => {
  const { commands, repo, home } = fixture();
  const { cwd, git } = repo("pr-repo");
  const remote = join(home, "pr-remote.git");
  mkdirSync(remote, { recursive: true });
  execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
  git("remote", "add", "origin", remote);
  git("push", "-qu", "origin", "main");
  git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main");

  let prNumber = 101;
  probes.ghStub = async (args) => {
    if (args[0] === "pr" && args[1] === "create") {
      prNumber = 102;
      return {
        stdout: "https://github.com/example/repo/pull/102\n",
        stderr: "",
      };
    }
    return {
      stdout: JSON.stringify({
        number: prNumber,
        title: `PR #${prNumber}`,
        url: `https://github.com/example/repo/pull/${prNumber}`,
        state: "OPEN",
      }),
      stderr: "",
    };
  };

  // On default branch (main): short-circuits with 0 gh calls.
  probes.ghCalls = [];
  probes.active = true;
  expect(await commands.run("git_pr_status", { cwd })).toBeNull();
  expect(probes.ghCalls).toHaveLength(0);

  // Switch to feature branch: git_pr_status and hostOpenPr share 1 gh call (including concurrent calls).
  git("checkout", "-qb", "feat/shared-pr");
  const [desktopPr, mobilePr, desktopPrAgain] = await Promise.all([
    commands.run("git_pr_status", { cwd }),
    hostOpenPr(cwd, {
      branch: "feat/shared-pr",
      remote: "origin",
      defaultBranch: "main",
    }),
    commands.run("git_pr_status", { cwd }),
  ]);
  expect(desktopPr).toEqual({
    number: 101,
    title: "PR #101",
    url: "https://github.com/example/repo/pull/101",
    state: "open",
  });
  expect(desktopPrAgain).toEqual(desktopPr);
  expect(mobilePr).toEqual({
    number: 101,
    url: "https://github.com/example/repo/pull/101",
  });
  expect(probes.ghCalls).toHaveLength(1);

  writeFileSync(join(cwd, "chosen.txt"), "edited");
  git("add", "chosen.txt");
  await commands.run("git_commit", { cwd, message: "Edit" });
  await commands.run("git_pr_status", { cwd });
  expect(probes.ghCalls).toHaveLength(2);

  // git_pr_create invalidates the shared cache immediately.
  const createdUrl = await commands.run("git_pr_create", {
    cwd,
    title: "New PR",
    body: "Body",
    base: "main",
    head: "feat/shared-pr",
  });
  expect(createdUrl).toBe("https://github.com/example/repo/pull/102");

  probes.ghCalls = [];
  const refreshed = await commands.run("git_pr_status", { cwd });
  probes.active = false;
  expect(refreshed).toEqual({
    number: 102,
    title: "PR #102",
    url: "https://github.com/example/repo/pull/102",
    state: "open",
  });
  expect(probes.ghCalls).toHaveLength(1);
});

it("never authorizes reads or writes from a previously listed checkout", async () => {
  const { home, commands, repo } = fixture();
  const a = repo();
  const tree = join(home, "linked");
  a.git("worktree", "add", "-b", "linked", tree);
  const path = join(tree, "chosen.txt");
  await commands.run("read_text_file", { path });
  rmSync(tree, { recursive: true });
  mkdirSync(tree);
  writeFileSync(path, "private");
  await expect(commands.run("read_text_file", { path })).rejects.toThrow(
    "outside",
  );
  await expect(
    commands.run("write_text_file", { path, content: "changed" }),
  ).rejects.toThrow("outside");
  expect(readFileSync(path, "utf8")).toBe("private");
});

it("rechecks checkout links in real time across tampering scenarios and delayed fallback scans", async () => {
  const { home, commands, repo } = fixture();
  const a = repo("main");
  const tree = join(home, "tamper-target");
  const otherTree = join(home, "tamper-other");
  a.git("worktree", "add", "-b", "linked", tree);
  a.git("worktree", "add", "-b", "other", otherTree);
  const path = join(tree, "chosen.txt");
  await gitWorktrees.worktreePickerItems(a.cwd);

  const probeSpy = vi.spyOn(gitWorktrees.hostWorktreeProbe, "list");

  const assertRejected = async () => {
    const before = readFileSync(path, "utf8");
    await expect(commands.run("read_text_file", { path })).rejects.toThrow(
      "outside",
    );
    await expect(
      commands.run("write_text_file", { path, content: "changed" }),
    ).rejects.toThrow("outside");
    await expect(
      commands.run("rename_path", { path, name: "hijacked.txt" }),
    ).rejects.toThrow("outside");
    await expect(
      commands.run("git_create_branch", { cwd: tree, name: "forbidden" }),
    ).rejects.toThrow("outside");
    expect(readFileSync(path, "utf8")).toBe(before);
  };

  // 1. Removed and replaced with a plain directory
  a.git("worktree", "remove", "--force", tree);
  mkdirSync(tree);
  writeFileSync(path, "private-plain");
  await assertRejected();

  // 2. Re-initialized with git init
  execFileSync("git", ["init", "-q"], { cwd: tree });
  await assertRejected();

  // 3. Copied .git file from another valid worktree
  rmSync(tree, { recursive: true, force: true });
  mkdirSync(tree);
  writeFileSync(path, "private-copied");
  writeFileSync(join(tree, ".git"), readFileSync(join(otherTree, ".git")));
  await assertRejected();

  // 4. Symlinked .git file pointing to another worktree's .git
  rmSync(join(tree, ".git"), { force: true });
  symlinkSync(join(otherTree, ".git"), join(tree, ".git"));
  await assertRejected();

  // 5. Replaced with symlink to an outside directory
  rmSync(tree, { recursive: true, force: true });
  const outside = join(home, "outside-secret");
  mkdirSync(outside, { recursive: true });
  writeFileSync(join(outside, "chosen.txt"), "private-outside");
  symlinkSync(outside, tree, process.platform === "win32" ? "junction" : "dir");
  await assertRejected();
  expect(probeSpy).not.toHaveBeenCalled();

  // 6. Delayed scan fallback (repo subdirectory registered as project) still rechecks ownership
  const subDir = join(a.cwd, "packages", "sub");
  mkdirSync(subDir, { recursive: true });
  const subStore = new HostStore(join(home, "sub-host.db"));
  cleanups.push(() => subStore.close());
  subStore.addProject(subDir, "sub");
  const subCommands = new WorkspaceCommands(subStore, async (_id, action) =>
    action(),
  );
  const delayedTree = join(home, "delayed");
  a.git("worktree", "add", "-b", "delayed", delayedTree);
  const delayedPath = join(delayedTree, "chosen.txt");
  const snapshot = await gitWorktrees.hostWorktreeProbe.list(subDir);
  const gate = Promise.withResolvers<typeof snapshot>();
  probeSpy.mockClear();
  probeSpy.mockReturnValue(gate.promise);
  const requests = [
    subCommands.run("read_text_file", { path: delayedPath }),
    subCommands.run("write_text_file", {
      path: delayedPath,
      content: "changed",
    }),
    subCommands.run("git_create_branch", {
      cwd: delayedTree,
      name: "forbidden",
    }),
  ];
  const rejected = Promise.all(
    requests.map((p) => expect(p).rejects.toThrow("outside")),
  );
  await vi.waitFor(() => expect(probeSpy).toHaveBeenCalledTimes(1));
  a.git("worktree", "remove", "--force", delayedTree);
  mkdirSync(delayedTree);
  writeFileSync(delayedPath, "private");
  gate.resolve(snapshot);
  await rejected;
  expect(readFileSync(delayedPath, "utf8")).toBe("private");
});

it("handles linked worktree RPCs, nested submodules/repos, new files, and non-standard layouts with zero Git probes", async () => {
  const { home, commands, repo } = fixture();
  const repos = Array.from({ length: 6 }, (_, i) => repo(`proj-${i}`));
  const targetRepo = repos[repos.length - 1];
  const tree = join(home, "target-wt");
  targetRepo.git("worktree", "add", "-b", "wt-zero", tree);

  // Nested independent git repo inside the linked worktree
  const nestedRepo = join(tree, "nested-repo");
  mkdirSync(nestedRepo, { recursive: true });
  execFileSync("git", ["init", "-q"], { cwd: nestedRepo });
  writeFileSync(join(nestedRepo, "inner.txt"), "nested-repo-content\n");

  // Nested Git submodule-style .git file pointing into <common>/worktrees/<name>/modules/sub
  const submoduleDir = join(tree, "vendor-sub");
  mkdirSync(submoduleDir, { recursive: true });
  const subAdmin = join(
    targetRepo.cwd,
    ".git",
    "worktrees",
    "target-wt",
    "modules",
    "vendor-sub",
  );
  mkdirSync(subAdmin, { recursive: true });
  writeFileSync(join(submoduleDir, ".git"), `gitdir: ${subAdmin}\n`);
  writeFileSync(join(submoduleDir, "mod.txt"), "submodule-content\n");

  const probeSpy = vi.spyOn(gitWorktrees.hostWorktreeProbe, "list");
  probes.gitCalls = [];
  probes.active = true;

  // Read existing file, nested repo file, and nested submodule file
  expect(
    await commands.run("read_text_file", { path: join(tree, "chosen.txt") }),
  ).toBe("old\n");
  expect(
    await commands.run("read_text_file", {
      path: join(nestedRepo, "inner.txt"),
    }),
  ).toBe("nested-repo-content\n");
  expect(
    await commands.run("read_text_file", {
      path: join(submoduleDir, "mod.txt"),
    }),
  ).toBe("submodule-content\n");

  // Write a non-existent new file inside the linked worktree
  const newFile = join(tree, "brand-new.txt");
  await commands.run("write_text_file", {
    path: newFile,
    content: "created\n",
  });
  expect(await commands.run("read_text_file", { path: newFile })).toBe(
    "created\n",
  );

  // Rename, copy, move, and git_locate_files on linked worktree
  const renamed = (await commands.run("rename_path", {
    path: newFile,
    name: "renamed.txt",
  })) as string;
  const copyDir = join(tree, "copies");
  mkdirSync(copyDir, { recursive: true });
  const copied = (await commands.run("copy_path", {
    from: renamed,
    destParent: copyDir,
  })) as string;
  const moveDir = join(tree, "moved");
  mkdirSync(moveDir, { recursive: true });
  await commands.run("move_path", { from: copied, destParent: moveDir });
  const located = (await commands.run("git_locate_files", {
    paths: [join(tree, "chosen.txt")],
  })) as Array<{ root: string; relative: string }>;
  expect(located).toEqual([{ root: tree, relative: "chosen.txt" }]);

  // Illegal outside path rejects with 0 probes
  await expect(
    commands.run("read_text_file", { path: join(home, "outside.txt") }),
  ).rejects.toThrow("Path is outside this machine’s projects");

  probes.active = false;
  expect(probeSpy).not.toHaveBeenCalled();
  expect(
    probes.gitCalls.filter(
      (args) =>
        (args[0] === "worktree" && args[1] === "list") ||
        args.includes("--git-common-dir"),
    ),
  ).toHaveLength(0);
});

import { execFile } from "node:child_process";
import { access, mkdir, realpath, stat } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";
import { promisify } from "node:util";

const exec = promisify(execFile);
const options = (cwd: string) => ({
  cwd,
  timeout: 10_000,
  maxBuffer: 1024 * 1024,
});

const WORKTREES_TTL_MS = 5_000;
const MAX_WORKTREE_REFRESH_CONCURRENCY = 4;

type WorktreesCacheEntry =
  | { at: number; seq: number; ok: true; value: HostWorktrees }
  | { at: number; seq: number; ok: false; error: unknown };

type InFlightEntry = {
  generation: number;
  promise: Promise<HostWorktrees>;
};

const worktreesCache = new Map<string, WorktreesCacheEntry>();
const worktreesInFlight = new Map<string, InFlightEntry>();
const worktreesFreshInFlight = new Map<string, InFlightEntry>();
const keyGenerations = new Map<string, number>();
let generationSeq = 0;
let globalGeneration = 0;
let probeSeq = 0;
let activeWorktreeRefreshes = 0;
const pendingWorktreeRefreshes: Array<() => void> = [];

function normalizeCacheKey(cwd: string): string {
  const normalized = resolve(cwd);
  return process.platform === "win32" ? normalized.toLowerCase() : normalized;
}

function currentGeneration(key: string): number {
  return Math.max(globalGeneration, keyGenerations.get(key) ?? 0);
}

function runWorktreeRefresh<T>(task: () => Promise<T>): Promise<T> {
  const start = () => {
    activeWorktreeRefreshes++;
    let result: Promise<T>;
    try {
      result = task();
    } catch (error) {
      result = Promise.reject(error);
    }
    return result.finally(() => {
      activeWorktreeRefreshes--;
      pendingWorktreeRefreshes.shift()?.();
    });
  };
  if (activeWorktreeRefreshes < MAX_WORKTREE_REFRESH_CONCURRENCY)
    return start();
  return new Promise<T>((resolvePromise, reject) => {
    pendingWorktreeRefreshes.push(() => {
      start().then(resolvePromise, reject);
    });
  });
}

export function invalidateHostWorktrees(cwd?: string): void {
  const next = ++generationSeq;
  if (cwd === undefined) {
    globalGeneration = next;
    keyGenerations.clear();
    worktreesCache.clear();
    worktreesInFlight.clear();
    worktreesFreshInFlight.clear();
    return;
  }
  const key = normalizeCacheKey(cwd);
  keyGenerations.set(key, next);
  worktreesCache.delete(key);
  worktreesInFlight.delete(key);
  worktreesFreshInFlight.delete(key);
  for (const [entryKey, entry] of worktreesCache) {
    if (
      entry.ok &&
      entry.value.worktrees[0] &&
      normalizeCacheKey(entry.value.worktrees[0].path) === key
    ) {
      keyGenerations.set(entryKey, next);
      worktreesCache.delete(entryKey);
      worktreesInFlight.delete(entryKey);
      worktreesFreshInFlight.delete(entryKey);
    }
  }
}

async function resolveDirectory(path: string): Promise<string | null> {
  try {
    const info = await stat(path);
    if (!info.isDirectory()) return null;
    return await realpath(path);
  } catch {
    return null;
  }
}

async function pathExists(path: string): Promise<boolean> {
  try {
    await access(path);
    return true;
  } catch {
    return false;
  }
}

export type HostWorktree = {
  path: string;
  branch: string | null;
  head: string;
  isMain: boolean;
  missing: boolean;
};
export type HostWorktrees = { worktrees: HostWorktree[]; defaultRoot: string };
export type HostWorktreesOptions = { fresh?: boolean };

function parse(text: string): HostWorktree[] {
  const trees: HostWorktree[] = [];
  let tree: HostWorktree | undefined;
  for (const field of text.split("\0")) {
    if (field.startsWith("worktree ")) {
      tree = {
        path: field.slice(9),
        branch: null,
        head: "",
        isMain: trees.length === 0,
        missing: false,
      };
      trees.push(tree);
    } else if (tree && field.startsWith("HEAD ")) {
      tree.head = field.slice(5);
    } else if (tree && field.startsWith("branch refs/heads/")) {
      tree.branch = field.slice("branch refs/heads/".length);
    }
  }
  return trees;
}

async function probeHostWorktrees(cwd: string): Promise<HostWorktrees> {
  const { stdout } = await exec(
    "git",
    ["worktree", "list", "--porcelain", "-z"],
    options(cwd),
  );
  const worktrees = await Promise.all(
    parse(stdout).map(async (tree) => {
      const resolved = await resolveDirectory(tree.path);
      return {
        ...tree,
        path: resolved ?? tree.path,
        missing: resolved === null,
      };
    }),
  );
  const main = worktrees[0];
  if (!main) throw new Error("No working copies found");
  return {
    worktrees,
    defaultRoot: join(dirname(main.path), `${basename(main.path)}-worktrees`),
  };
}

/** @internal Exposed for spying/mocking the uncached Git worktree probe in tests. */
export const hostWorktreeProbe = {
  list: probeHostWorktrees,
};

type WorktreesLookupResult =
  | { ok: true; listed: HostWorktrees; fromCache: boolean }
  | { ok: false; error: unknown; fromCache: boolean };

function loadHostWorktreesWithSource(
  cwd: string,
  fresh: boolean,
): Promise<WorktreesLookupResult> {
  const key = normalizeCacheKey(cwd);
  const generation = currentGeneration(key);

  if (!fresh) {
    const cached = worktreesCache.get(key);
    if (cached && Date.now() - cached.at < WORKTREES_TTL_MS) {
      return Promise.resolve(
        cached.ok
          ? { ok: true, listed: cached.value, fromCache: true }
          : { ok: false, error: cached.error, fromCache: true },
      );
    }
    const inFlight = worktreesInFlight.get(key);
    if (inFlight && inFlight.generation === generation) {
      return inFlight.promise.then(
        (listed) => ({ ok: true, listed, fromCache: false }),
        (error) => ({ ok: false, error, fromCache: false }),
      );
    }
  } else {
    const freshInFlight = worktreesFreshInFlight.get(key);
    if (freshInFlight && freshInFlight.generation === generation) {
      return freshInFlight.promise.then(
        (listed) => ({ ok: true, listed, fromCache: false }),
        (error) => ({ ok: false, error, fromCache: false }),
      );
    }
  }

  const seq = ++probeSeq;
  const promise = runWorktreeRefresh(() => hostWorktreeProbe.list(cwd))
    .then(
      (value) => {
        const at = Date.now();
        if (generation === currentGeneration(key)) {
          const existing = worktreesCache.get(key);
          if (!existing || existing.seq < seq) {
            worktreesCache.set(key, { at, seq, ok: true, value });
          }
        }
        const mainPath = value.worktrees[0]?.path;
        if (mainPath) {
          const mainKey = normalizeCacheKey(mainPath);
          if (mainKey !== key && generation === currentGeneration(mainKey)) {
            const existingMain = worktreesCache.get(mainKey);
            if (!existingMain || existingMain.seq < seq) {
              worktreesCache.set(mainKey, { at, seq, ok: true, value });
            }
          }
        }
        return value;
      },
      (error) => {
        if (generation === currentGeneration(key)) {
          const existing = worktreesCache.get(key);
          if (!existing || existing.seq < seq) {
            worktreesCache.set(key, {
              at: Date.now(),
              seq,
              ok: false,
              error,
            });
          }
        }
        throw error;
      },
    )
    .finally(() => {
      if (worktreesInFlight.get(key)?.promise === promise) {
        worktreesInFlight.delete(key);
      }
      if (worktreesFreshInFlight.get(key)?.promise === promise) {
        worktreesFreshInFlight.delete(key);
      }
    });

  const entry: InFlightEntry = { generation, promise };
  worktreesInFlight.set(key, entry);
  if (fresh) {
    worktreesFreshInFlight.set(key, entry);
  }

  return promise.then(
    (listed) => ({ ok: true, listed, fromCache: false }),
    (error) => ({ ok: false, error, fromCache: false }),
  );
}

export async function resolveHostWorktreeAsync(
  projectCwd: string,
  requested: unknown,
): Promise<string> {
  if (requested == null || requested === "" || requested === projectCwd)
    return projectCwd;
  if (
    typeof requested !== "string" ||
    requested.includes("\0") ||
    requested.length > 4096
  )
    throw new Error("Invalid working copy");
  const resolvedDir = await resolveDirectory(requested);
  const actual = resolvedDir ?? requested;
  if (actual === projectCwd) return projectCwd;
  if (resolvedDir !== null) {
    const resolvedProject = await resolveDirectory(projectCwd);
    if (resolvedProject !== null && actual === resolvedProject)
      return projectCwd;
  }

  const hasWorktree = (listed: HostWorktrees) =>
    listed.worktrees.some((tree) => tree.path === actual && !tree.missing);

  const initial = await loadHostWorktreesWithSource(projectCwd, false);
  if (initial.ok) {
    if (hasWorktree(initial.listed)) return actual;
    if (initial.fromCache && resolvedDir !== null) {
      const refreshed = await hostWorktrees(projectCwd, { fresh: true });
      if (hasWorktree(refreshed)) return actual;
    }
    throw new Error("Choose an available worktree of this project");
  }

  if (initial.fromCache && resolvedDir !== null) {
    const refreshed = await hostWorktrees(projectCwd, { fresh: true });
    if (hasWorktree(refreshed)) return actual;
    throw new Error("Choose an available worktree of this project");
  }
  throw initial.error;
}

export async function hostWorktrees(
  cwd: string,
  options?: HostWorktreesOptions,
): Promise<HostWorktrees> {
  const result = await loadHostWorktreesWithSource(
    cwd,
    options?.fresh === true,
  );
  if (result.ok) return result.listed;
  throw result.error;
}

export async function createHostWorktree(
  cwd: string,
  branch: unknown,
  base: unknown,
  existing: unknown,
  sourceCwd = cwd,
): Promise<HostWorktree> {
  if (
    typeof branch !== "string" ||
    !branch ||
    branch.length > 120 ||
    branch.startsWith("-") ||
    branch.startsWith("@")
  )
    throw new Error("Enter a valid branch name");
  await exec("git", ["check-ref-format", "--branch", branch], options(cwd));
  if (
    typeof base !== "string" ||
    base.length > 255 ||
    typeof existing !== "boolean"
  )
    throw new Error("Invalid worktree base");
  const listed = await hostWorktrees(cwd, { fresh: true });
  if (listed.worktrees.some((tree) => tree.branch === branch))
    throw new Error(
      "This branch already has a working copy. Select it from the picker.",
    );
  const slug = `wt-${branch.replace(/[^a-zA-Z0-9_-]/g, "-")}`;
  const path = join(listed.defaultRoot, slug);
  if (await pathExists(path))
    throw new Error(`${path} already exists. Choose another branch name.`);
  const refs = (
    await exec(
      "git",
      ["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"],
      options(cwd),
    )
  ).stdout
    .split("\n")
    .filter(Boolean);
  const source = existing
    ? `refs/heads/${branch}`
    : base === "HEAD"
      ? "HEAD"
      : refs.find(
          (ref) =>
            ref === `refs/heads/${base}` || ref === `refs/remotes/${base}`,
        );
  if (!source || (existing && !refs.includes(source)))
    throw new Error("Choose an available base branch");
  const commit = (
    await exec(
      "git",
      ["rev-parse", "--verify", "--end-of-options", `${source}^{commit}`],
      options(sourceCwd),
    )
  ).stdout.trim();
  await mkdir(listed.defaultRoot, { recursive: true });
  if (existing)
    await exec("git", ["worktree", "add", "--", path, branch], options(cwd));
  else
    await exec(
      "git",
      ["worktree", "add", "--no-track", "-b", branch, "--", path, commit],
      options(cwd),
    );
  invalidateHostWorktrees(cwd);
  const created = (await hostWorktrees(cwd, { fresh: true })).worktrees.find(
    (tree) => tree.path === path,
  );
  if (!created)
    throw new Error(
      "Worktree created, but could not be found. Refresh the picker.",
    );
  return created;
}

/** Rename only the temporary branch created for this specific worktree. */
export async function renameHostWorktreeBranch(
  cwd: string,
  path: string,
  expectedBranch: string,
  branch: string,
  stillOwned: () => boolean = () => true,
): Promise<HostWorktree> {
  if (!/^(?:natsu|mc)\/[a-z0-9]{8}$/.test(expectedBranch))
    throw new Error("This is not an automatically created worktree branch");
  if (
    !branch ||
    branch.length > 120 ||
    branch.startsWith("-") ||
    branch.startsWith("@")
  )
    throw new Error("Enter a valid branch name");
  await exec("git", ["check-ref-format", "--branch", branch], options(cwd));
  const tree = (await hostWorktrees(cwd, { fresh: true })).worktrees.find(
    (entry) => entry.path === path && !entry.missing,
  );
  if (!tree || tree.isMain || tree.branch !== expectedBranch)
    throw new Error("The worktree branch has changed");
  if (branch === expectedBranch) return tree;
  if (!stillOwned()) throw new Error("The session no longer owns this branch");
  await exec(
    "git",
    ["branch", "-m", expectedBranch, branch],
    options(tree.path),
  );
  invalidateHostWorktrees(cwd);
  const renamed = (await hostWorktrees(cwd, { fresh: true })).worktrees.find(
    (entry) => entry.path === path,
  );
  if (!renamed)
    throw new Error("Branch renamed, but its worktree could not be found");
  return renamed;
}

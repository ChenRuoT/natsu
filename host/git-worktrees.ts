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

export const WORKTREE_RESOLVE_TTL_MS = 20_000;
export const MAX_WORKTREE_CACHE_ENTRIES = 256;

type WorktreeCacheEntry = {
  paths: Set<string>;
  expiresAt: number;
};

const resolvedWorktreeCache = new Map<string, WorktreeCacheEntry>();

function worktreePathKey(path: string): string {
  const normalized = resolve(path);
  return process.platform === "win32" ? normalized.toLowerCase() : normalized;
}

function pruneWorktreeCache(now: number): void {
  for (const [key, entry] of resolvedWorktreeCache) {
    if (entry.expiresAt <= now) {
      resolvedWorktreeCache.delete(key);
    }
  }
  while (resolvedWorktreeCache.size >= MAX_WORKTREE_CACHE_ENTRIES) {
    const oldest = resolvedWorktreeCache.keys().next().value;
    if (oldest === undefined) break;
    resolvedWorktreeCache.delete(oldest);
  }
}

function cacheListedWorktrees(
  projectCwd: string,
  listed: HostWorktrees,
  now = Date.now(),
): void {
  if (resolvedWorktreeCache.size >= MAX_WORKTREE_CACHE_ENTRIES) {
    pruneWorktreeCache(now);
  }
  const paths = new Set<string>();
  for (const tree of listed.worktrees) {
    if (!tree.missing) {
      paths.add(worktreePathKey(tree.path));
    }
  }
  resolvedWorktreeCache.set(worktreePathKey(projectCwd), {
    paths,
    expiresAt: now + WORKTREE_RESOLVE_TTL_MS,
  });
}

export function invalidateHostWorktreeCache(projectCwd?: string): void {
  if (projectCwd === undefined) {
    resolvedWorktreeCache.clear();
    return;
  }
  resolvedWorktreeCache.delete(worktreePathKey(projectCwd));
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
  const resolved = await resolveDirectory(requested);
  const actual = resolved ?? requested;
  if (actual === projectCwd) return projectCwd;

  const projectKey = worktreePathKey(projectCwd);
  const now = Date.now();
  const cached = resolvedWorktreeCache.get(projectKey);
  if (resolved !== null && cached) {
    if (cached.expiresAt > now) {
      if (cached.paths.has(worktreePathKey(resolved))) {
        return resolved;
      }
    } else {
      resolvedWorktreeCache.delete(projectKey);
    }
  } else if (resolved === null && cached) {
    // Directory no longer exists on disk; evict stale cache immediately.
    resolvedWorktreeCache.delete(projectKey);
  }

  const listed = await hostWorktrees(projectCwd);
  cacheListedWorktrees(projectCwd, listed);
  if (!listed.worktrees.some((tree) => tree.path === actual && !tree.missing))
    throw new Error("Choose an available worktree of this project");
  return actual;
}

export async function hostWorktrees(cwd: string): Promise<HostWorktrees> {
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
  const listed = await hostWorktrees(cwd);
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
  invalidateHostWorktreeCache(cwd);
  const created = (await hostWorktrees(cwd)).worktrees.find(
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
  const tree = (await hostWorktrees(cwd)).worktrees.find(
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
  invalidateHostWorktreeCache(cwd);
  const renamed = (await hostWorktrees(cwd)).worktrees.find(
    (entry) => entry.path === path,
  );
  if (!renamed)
    throw new Error("Branch renamed, but its worktree could not be found");
  return renamed;
}

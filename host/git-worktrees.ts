import { execFile } from "node:child_process";
import { access, mkdir, readFile, realpath, stat } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";
import { promisify } from "node:util";

const exec = promisify(execFile);
const options = (cwd: string) => ({
  cwd,
  timeout: 10_000,
  maxBuffer: 1024 * 1024,
});

export const WORKTREE_RESOLVE_TTL_MS = 5_000;
export const MAX_WORKTREE_CACHE_ENTRIES = 256;
const MAX_WORKTREE_REFRESH_CONCURRENCY = 4;

type WorktreeCacheEntry = {
  items: { path: string; name: string }[];
  expiresAt: number;
};

const worktreePickerCache = new Map<string, WorktreeCacheEntry>();
const worktreesInFlight = new Map<string, Promise<Discovery>>();

const keyGenerations = new Map<string, number>();
let generationSeq = 0;
let globalGeneration = 0;
let activeWorktreeRefreshes = 0;
const pendingWorktreeRefreshes: Array<() => void> = [];

function worktreePathKey(path: string): string {
  const normalized = resolve(path);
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

function pruneWorktreeCache(now: number): void {
  for (const [key, entry] of worktreePickerCache) {
    if (entry.expiresAt <= now) {
      worktreePickerCache.delete(key);
    }
  }
  while (worktreePickerCache.size >= MAX_WORKTREE_CACHE_ENTRIES) {
    const oldest = worktreePickerCache.keys().next().value;
    if (oldest === undefined) break;
    worktreePickerCache.delete(oldest);
  }
}

/** Display only. Never use picker data to select a working directory for an operation. */
export async function worktreePickerItems(cwd: string) {
  const key = worktreePathKey(cwd);
  const now = Date.now();
  const cached = worktreePickerCache.get(key);
  if (cached && cached.expiresAt > now) {
    if (
      (
        await Promise.all(
          cached.items.map(
            async ({ path }) => (await resolveDirectory(path)) === path,
          ),
        )
      ).every(Boolean) &&
      worktreePickerCache.get(key) === cached &&
      cached.expiresAt > Date.now()
    )
      return cached.items;
  }
  const { worktrees, current } = await discoverHostWorktrees(cwd);
  if (!current()) throw new Error("Worktree discovery invalidated");
  const items = worktrees
    .filter((tree) => !tree.isMain && !tree.missing)
    .map((tree) => ({
      path: tree.path,
      name: tree.branch ?? basename(tree.path),
    }));
  if (worktreePickerCache.size >= MAX_WORKTREE_CACHE_ENTRIES)
    pruneWorktreeCache(now);
  worktreePickerCache.set(key, {
    items,
    expiresAt: now + WORKTREE_RESOLVE_TTL_MS,
  });
  return items;
}

export function invalidateHostWorktreeCache(cwd?: string): void {
  const next = ++generationSeq;
  // Bound the invalidation history without letting a retired generation become valid again.
  if (cwd === undefined || keyGenerations.size >= MAX_WORKTREE_CACHE_ENTRIES) {
    globalGeneration = next;
    keyGenerations.clear();
    worktreesInFlight.clear();
    worktreePickerCache.clear();
    return;
  }
  const key = worktreePathKey(cwd);
  keyGenerations.set(key, next);
  worktreesInFlight.delete(key);
  worktreePickerCache.delete(key);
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
type Probe = HostWorktrees & { common: string };
type Discovery = Probe & { current: () => boolean };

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
  const project = await resolveDirectory(projectCwd);
  if (!project || worktreePathKey(project) !== worktreePathKey(projectCwd))
    throw new Error("Choose an available worktree of this project");
  if (requested == null || requested === "" || requested === projectCwd)
    return project;
  if (
    typeof requested !== "string" ||
    requested.includes("\0") ||
    requested.length > 4096
  )
    throw new Error("Invalid working copy");
  const actual = await resolveDirectory(requested);
  if (actual === project) return project;
  if (actual) {
    const listed = await discoverHostWorktrees(project);
    const tree = listed.worktrees.find((tree) => tree.path === actual);
    if (
      tree &&
      (await verifyHostCheckout(project, listed, tree)) &&
      (await resolveDirectory(requested)) === actual &&
      listed.current()
    )
      return actual;
  }
  throw new Error("Choose an available worktree of this project");
}

// Git can retain a worktree registration after its directory has been replaced.
// Check both directions of the link using the project's own administrative directory.
async function ownsCheckout(
  common: string,
  path: string,
  main: boolean,
): Promise<boolean> {
  try {
    const marker = join(path, ".git");
    if ((await realpath(marker)) !== marker) return false;
    if (marker === common) return main;
    const info = await stat(marker);
    if (!info.isFile() || info.size > 16_384) return false;
    const pointer = (await readFile(marker, "utf8")).replace(/[\r\n]+$/, "");
    if (!pointer.startsWith("gitdir: ")) return false;
    const admin = await realpath(resolve(path, pointer.slice(8)));
    if (main) return admin === common;
    if (dirname(admin) !== join(common, "worktrees")) return false;
    const backlink = (await readFile(join(admin, "gitdir"), "utf8")).replace(
      /[\r\n]+$/,
      "",
    );
    return (
      worktreePathKey(resolve(admin, backlink)) === worktreePathKey(marker) &&
      (await realpath(
        resolve(
          admin,
          (await readFile(join(admin, "commondir"), "utf8")).trimEnd(),
        ),
      )) === common
    );
  } catch {
    return false;
  }
}

async function probeHostWorktrees(cwd: string): Promise<Probe> {
  const project = await resolveDirectory(cwd);
  if (!project || worktreePathKey(project) !== worktreePathKey(cwd))
    throw new Error("Project is unavailable");
  const { stdout: commonDir } = await exec(
    "git",
    ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    options(project),
  );
  const common = await realpath(commonDir.trimEnd());
  const { stdout } = await exec(
    "git",
    ["worktree", "list", "--porcelain", "-z"],
    options(project),
  );
  const worktrees = await Promise.all(
    parse(stdout).map(async (tree) => {
      const resolved = await resolveDirectory(tree.path);
      if (!resolved || worktreePathKey(resolved) !== worktreePathKey(tree.path))
        return { ...tree, path: resolve(tree.path), missing: true };
      return {
        ...tree,
        path: resolved,
        missing: !(await ownsCheckout(common, resolved, tree.isMain)),
      };
    }),
  );
  const main = worktrees[0];
  if (!main) throw new Error("No working copies found");
  return {
    common,
    worktrees,
    defaultRoot: join(dirname(main.path), `${basename(main.path)}-worktrees`),
  };
}

/** @internal Exposed for spying/mocking the uncached Git worktree probe in tests. */
export const hostWorktreeProbe = {
  list: probeHostWorktrees,
};

/** Only active probes are shared. A retired probe cannot authorize even its original caller. */
export function discoverHostWorktrees(cwd: string): Promise<Discovery> {
  const key = worktreePathKey(cwd);
  const generation = currentGeneration(key);
  const pending = worktreesInFlight.get(key);
  if (pending) return pending;
  const current = () => generation === currentGeneration(key);
  const promise = runWorktreeRefresh(async () => {
    if (!current()) throw new Error("Worktree discovery invalidated");
    return hostWorktreeProbe.list(cwd);
  })
    .then((listed) => {
      if (!current()) throw new Error("Worktree discovery invalidated");
      return { ...listed, current };
    })
    .finally(() => {
      if (worktreesInFlight.get(key) === promise) worktreesInFlight.delete(key);
    });
  worktreesInFlight.set(key, promise);
  return promise;
}

/** A shared scan may have checked this directory before the caller arrived. */
export async function verifyHostCheckout(
  cwd: string,
  listed: Discovery,
  tree: HostWorktree,
) {
  const project = listed.worktrees.find((entry) => entry.path === cwd);
  return (
    !tree.missing &&
    listed.current() &&
    (await resolveDirectory(cwd)) === cwd &&
    (!project || (await ownsCheckout(listed.common, cwd, project.isMain))) &&
    (await resolveDirectory(tree.path)) === tree.path &&
    (await ownsCheckout(listed.common, tree.path, tree.isMain)) &&
    listed.current()
  );
}

export async function hostWorktrees(cwd: string): Promise<HostWorktrees> {
  const { worktrees, defaultRoot, current } = await discoverHostWorktrees(cwd);
  if (!current()) throw new Error("Worktree discovery invalidated");
  return { worktrees, defaultRoot };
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
  await resolveHostWorktreeAsync(cwd, undefined);
  await exec("git", ["check-ref-format", "--branch", branch], options(cwd));
  if (
    typeof base !== "string" ||
    base.length > 255 ||
    typeof existing !== "boolean"
  )
    throw new Error("Invalid worktree base");
  const listed = await discoverHostWorktrees(cwd);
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
  if (
    (await resolveHostWorktreeAsync(cwd, sourceCwd)) !== sourceCwd ||
    !listed.current()
  )
    throw new Error("Worktree source changed");
  const commit = (
    await exec(
      "git",
      ["rev-parse", "--verify", "--end-of-options", `${source}^{commit}`],
      options(sourceCwd),
    )
  ).stdout.trim();
  if (!listed.current()) throw new Error("Worktree discovery invalidated");
  await mkdir(listed.defaultRoot, { recursive: true });
  if (!listed.current()) throw new Error("Worktree discovery invalidated");
  invalidateHostWorktreeCache(cwd);
  try {
    if (existing)
      await exec("git", ["worktree", "add", "--", path, branch], options(cwd));
    else
      await exec(
        "git",
        ["worktree", "add", "--no-track", "-b", branch, "--", path, commit],
        options(cwd),
      );
  } finally {
    invalidateHostWorktreeCache(cwd);
  }
  const created = (await hostWorktrees(cwd)).worktrees.find(
    (tree) => tree.path === path,
  );
  if (!created || created.missing)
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
  await resolveHostWorktreeAsync(cwd, undefined);
  await exec("git", ["check-ref-format", "--branch", branch], options(cwd));
  const listed = await discoverHostWorktrees(cwd);
  const tree = listed.worktrees.find(
    (entry) => entry.path === path && !entry.missing,
  );
  if (
    !tree ||
    tree.isMain ||
    tree.branch !== expectedBranch ||
    !(await verifyHostCheckout(cwd, listed, tree))
  )
    throw new Error("The worktree branch has changed");
  if (branch === expectedBranch) return tree;
  if (!stillOwned()) throw new Error("The session no longer owns this branch");
  invalidateHostWorktreeCache(cwd);
  try {
    await exec(
      "git",
      ["branch", "-m", expectedBranch, branch],
      options(tree.path),
    );
  } finally {
    invalidateHostWorktreeCache(cwd);
  }
  const renamed = (await hostWorktrees(cwd)).worktrees.find(
    (entry) => entry.path === path,
  );
  if (!renamed || renamed.missing)
    throw new Error("Branch renamed, but its worktree could not be found");
  return renamed;
}

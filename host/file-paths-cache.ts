import { lstat, readFile, stat } from "node:fs/promises";
import { dirname, join, resolve, sep } from "node:path";

export const FILE_PATHS_TTL_MS = 2_000;
const WATCHED_TTL_MS = 10_000;
export const MAX_FILE_PATHS_CACHE_ENTRIES = 128;

export type GitIndexStamp =
  { exists: false } | { exists: true; mtimeMs: number; size: number };

export type FilePathsLoadResult = {
  paths: readonly string[];
  gitIndexPath: string | null;
  gitIndexStamp: GitIndexStamp | null;
};

export type FilePathsLoader = (
  normalizedRoot: string,
) => Promise<FilePathsLoadResult>;

export type GitIndexStatFn = (indexPath: string) => Promise<GitIndexStamp>;

export type FilePathsCacheOptions = {
  /** Only a continuous recursive source may supply a token. Rotate it on
   * changes, return undefined on loss/overflow, and never reuse after restart. */
  coverage?: (root: string) => symbol | undefined;
  ttlMs?: number;
  maxEntries?: number;
  load: FilePathsLoader;
  statIndex?: GitIndexStatFn;
  now?: () => number;
};

type CacheEntry = {
  paths: readonly string[];
  coverage: symbol | undefined;
  expiresAt: number;
  gitIndexPath: string | null;
  gitIndexStamp: GitIndexStamp | null;
};

function isMissingPathError(error: unknown): boolean {
  const code = (error as NodeJS.ErrnoException | null | undefined)?.code;
  return code === "ENOENT" || code === "ENOTDIR";
}

/** Normalizes a workspace path into a stable cache key across separators and platform casing. */
export function filePathsCacheKey(root: string): string {
  const normalized = resolve(root);
  return process.platform === "win32" ? normalized.toLowerCase() : normalized;
}

/**
 * Resolves the `.git/index` path for a Git worktree or subdirectory within one.
 * Handles both standard `.git` directories and worktree/submodule `.git` file pointers.
 */
export async function resolveGitIndexPath(
  root: string,
): Promise<string | null> {
  let dir = resolve(root);
  while (true) {
    const candidate = join(dir, ".git");
    try {
      const info = await lstat(candidate);
      if (info.isDirectory()) {
        return join(candidate, "index");
      }
      if (info.isFile()) {
        const text = await readFile(candidate, "utf8");
        const match = text.match(/^gitdir:\s*(.+)$/m);
        if (match) {
          return join(resolve(dir, match[1].trim()), "index");
        }
        return null;
      }
    } catch (error) {
      if (!isMissingPathError(error)) {
        return null;
      }
    }
    const parent = dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

/** Reads lightweight metadata (`mtimeMs`, `size`) for `.git/index` freshness checks. */
export async function statGitIndex(indexPath: string): Promise<GitIndexStamp> {
  try {
    const info = await stat(indexPath);
    return {
      exists: true,
      mtimeMs: info.mtimeMs,
      size: info.size,
    };
  } catch (error) {
    if (isMissingPathError(error)) {
      return { exists: false };
    }
    throw error;
  }
}

function sameGitIndexStamp(
  a: GitIndexStamp | null,
  b: GitIndexStamp | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (!a.exists && !b.exists) return true;
  if (a.exists && b.exists) {
    return a.mtimeMs === b.mtimeMs && a.size === b.size;
  }
  return false;
}

export class FilePathsCache {
  private readonly cache = new Map<string, CacheEntry>();
  private readonly inFlight = new Map<
    string,
    { coverage: symbol | undefined; promise: Promise<readonly string[]> }
  >();
  private readonly coverage: FilePathsCacheOptions["coverage"];
  private readonly ttlMs: number;
  private readonly maxEntries: number;
  private readonly load: FilePathsLoader;
  private readonly statIndex: GitIndexStatFn;
  private readonly now: () => number;

  constructor(options: FilePathsCacheOptions) {
    this.coverage = options.coverage;
    this.ttlMs = Math.min(
      options.ttlMs ?? FILE_PATHS_TTL_MS,
      FILE_PATHS_TTL_MS,
    );
    this.maxEntries = Math.max(
      1,
      options.maxEntries ?? MAX_FILE_PATHS_CACHE_ENTRIES,
    );
    this.load = options.load;
    this.statIndex = options.statIndex ?? statGitIndex;
    this.now = options.now ?? (() => Date.now());
  }

  private prune(now: number): void {
    for (const [key, entry] of this.cache) {
      if (entry.expiresAt <= now) {
        this.cache.delete(key);
      }
    }
    while (this.cache.size >= this.maxEntries) {
      const oldest = this.cache.keys().next().value;
      if (oldest === undefined) break;
      this.cache.delete(oldest);
    }
  }

  async get(root: string, refresh = false): Promise<readonly string[]> {
    const normalized = resolve(root);
    const key = filePathsCacheKey(normalized);
    if (refresh) this.invalidate(root);
    const coverage = this.coverage?.(normalized);
    const now = this.now();
    const cached = this.cache.get(key);
    if (cached) {
      if (cached.coverage !== coverage || cached.expiresAt <= now) {
        this.cache.delete(key);
      } else if (cached.gitIndexPath === null) {
        return cached.paths;
      } else {
        const currentStamp = await this.statIndex(cached.gitIndexPath).catch(
          () => null,
        );
        // A refresh or notification may have replaced this snapshot during stat.
        if (
          this.cache.get(key) !== cached ||
          this.coverage?.(normalized) !== coverage
        )
          return this.get(root);
        if (
          cached.expiresAt > this.now() &&
          currentStamp !== null &&
          sameGitIndexStamp(currentStamp, cached.gitIndexStamp)
        ) {
          return cached.paths;
        }
        this.cache.delete(key);
      }
    }

    const pending = this.inFlight.get(key);
    if (pending && pending.coverage === coverage) {
      return pending.promise;
    }

    const promise = this.load(normalized)
      .then((result) => {
        const frozenPaths = Object.isFrozen(result.paths)
          ? result.paths
          : Object.freeze([...result.paths]);
        if (
          this.inFlight.get(key)?.promise === promise &&
          this.coverage?.(normalized) === coverage
        ) {
          const completedAt = this.now();
          if (!this.cache.has(key) && this.cache.size >= this.maxEntries) {
            this.prune(completedAt);
          }
          this.cache.set(key, {
            paths: frozenPaths,
            coverage,
            expiresAt: completedAt + (coverage ? WATCHED_TTL_MS : this.ttlMs),
            gitIndexPath: result.gitIndexPath,
            gitIndexStamp: result.gitIndexStamp,
          });
        }
        return frozenPaths;
      })
      .finally(() => {
        if (this.inFlight.get(key)?.promise === promise) {
          this.inFlight.delete(key);
        }
      });

    this.inFlight.set(key, { coverage, promise });
    return promise;
  }

  invalidate(root?: string): void {
    if (root === undefined) {
      this.cache.clear();
      this.inFlight.clear();
      return;
    }
    const key = filePathsCacheKey(root);
    // A workspace command may operate on a nested index or its parent.
    const prefix = (path: string) => (path.endsWith(sep) ? path : path + sep);
    for (const map of [this.cache, this.inFlight]) {
      for (const candidate of map.keys()) {
        if (
          candidate === key ||
          candidate.startsWith(prefix(key)) ||
          key.startsWith(prefix(candidate))
        )
          map.delete(candidate);
      }
    }
  }
}

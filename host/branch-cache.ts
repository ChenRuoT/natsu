import { execFile } from "node:child_process";
import { access } from "node:fs/promises";
import { resolve } from "node:path";
import { promisify } from "node:util";
import { HOST_CONCURRENCY, mapWithConcurrency } from "./workspace";

const exec = promisify(execFile);

export const BRANCH_TTL_MS = 5_000;
export const BRANCH_MISSING_TTL_MS = 30_000;
export const MAX_BRANCH_CACHE_ENTRIES = 512;

export type BranchProbeResult = {
  branch: string;
  missing: boolean;
};

export type BranchProbe = (cwd: string) => Promise<BranchProbeResult>;

export type BranchCacheOptions = {
  ttlMs?: number;
  missingTtlMs?: number;
  maxEntries?: number;
  concurrency?: number;
  probe?: BranchProbe;
  now?: () => number;
};

function isMissingPathError(error: unknown): boolean {
  const code = (error as NodeJS.ErrnoException | null | undefined)?.code;
  return code === "ENOENT" || code === "ENOTDIR";
}

/** Normalizes a directory path into a stable cache key across separators and platform casing. */
export function branchCacheKey(cwd: string): string {
  const normalized = resolve(cwd);
  return process.platform === "win32" ? normalized.toLowerCase() : normalized;
}

/** Resolves the current short Git branch name for `cwd`, preserving detached-HEAD/non-repo empty semantics. */
export async function probeGitBranch(cwd: string): Promise<BranchProbeResult> {
  try {
    await access(cwd);
  } catch (error) {
    if (isMissingPathError(error)) {
      return { branch: "", missing: true };
    }
  }
  try {
    const { stdout } = await exec(
      "git",
      ["symbolic-ref", "--quiet", "--short", "HEAD"],
      {
        cwd,
        timeout: 2_000,
      },
    );
    return { branch: stdout.trim(), missing: false };
  } catch (error) {
    return { branch: "", missing: isMissingPathError(error) };
  }
}

export class BranchCache {
  private readonly cache = new Map<
    string,
    { branch: string; expiresAt: number }
  >();
  private readonly inFlight = new Map<string, Promise<string>>();
  private activeProbes = 0;
  private readonly pendingProbes: Array<() => void> = [];
  private readonly ttlMs: number;
  private readonly missingTtlMs: number;
  private readonly maxEntries: number;
  private readonly concurrency: number;
  private readonly probe: BranchProbe;
  private readonly now: () => number;

  constructor(options: BranchCacheOptions = {}) {
    this.ttlMs = options.ttlMs ?? BRANCH_TTL_MS;
    this.missingTtlMs = options.missingTtlMs ?? BRANCH_MISSING_TTL_MS;
    this.maxEntries = Math.max(
      1,
      options.maxEntries ?? MAX_BRANCH_CACHE_ENTRIES,
    );
    this.concurrency = Math.max(1, options.concurrency ?? HOST_CONCURRENCY);
    this.probe = options.probe ?? probeGitBranch;
    this.now = options.now ?? Date.now;
  }

  private runBounded<T>(task: () => Promise<T>): Promise<T> {
    const start = () => {
      this.activeProbes++;
      let result: Promise<T>;
      try {
        result = task();
      } catch (error) {
        result = Promise.reject(error);
      }
      return result.finally(() => {
        this.activeProbes--;
        this.pendingProbes.shift()?.();
      });
    };
    if (this.activeProbes < this.concurrency) return start();
    return new Promise<T>((resolvePromise, rejectPromise) => {
      this.pendingProbes.push(() => {
        start().then(resolvePromise, rejectPromise);
      });
    });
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

  get(cwd: string): Promise<string> {
    const normalized = resolve(cwd);
    const key = branchCacheKey(normalized);
    const now = this.now();
    const cached = this.cache.get(key);
    if (cached) {
      if (cached.expiresAt > now) {
        return Promise.resolve(cached.branch);
      }
      this.cache.delete(key);
    }
    const pending = this.inFlight.get(key);
    if (pending) {
      return pending;
    }
    const promise = this.runBounded(() => this.probe(normalized))
      .then(({ branch, missing }) => {
        if (this.inFlight.get(key) === promise) {
          const completedAt = this.now();
          if (this.cache.size >= this.maxEntries) {
            this.prune(completedAt);
          }
          const ttl = missing ? this.missingTtlMs : this.ttlMs;
          this.cache.set(key, {
            branch,
            expiresAt: completedAt + ttl,
          });
        }
        return branch;
      })
      .finally(() => {
        if (this.inFlight.get(key) === promise) {
          this.inFlight.delete(key);
        }
      });
    this.inFlight.set(key, promise);
    return promise;
  }

  async resolveMany(cwds: readonly string[]): Promise<Map<string, string>> {
    const unique = new Map<string, string>();
    for (const cwd of cwds) {
      const normalized = resolve(cwd);
      const key = branchCacheKey(normalized);
      if (!unique.has(key)) {
        unique.set(key, normalized);
      }
    }
    const entries = await mapWithConcurrency(
      [...unique.entries()],
      this.concurrency,
      async ([key, normalized]) => [key, await this.get(normalized)] as const,
    );
    return new Map(entries);
  }

  invalidate(cwd?: string): void {
    if (cwd === undefined) {
      this.cache.clear();
      this.inFlight.clear();
      return;
    }
    const key = branchCacheKey(cwd);
    this.cache.delete(key);
    this.inFlight.delete(key);
  }
}

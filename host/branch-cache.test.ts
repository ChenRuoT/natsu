import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  BRANCH_MISSING_TTL_MS,
  BRANCH_TTL_MS,
  BranchCache,
  branchCacheKey,
  probeGitBranch,
} from "./branch-cache";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

function createGitRepo(branch = "main"): string {
  const dir = mkdtempSync(join(tmpdir(), "natsu-branch-cache-"));
  cleanups.push(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args: string[]) => execFileSync("git", args, { cwd: dir });
  git("init", "-q");
  git("checkout", "-q", "-b", branch);
  writeFileSync(join(dir, "README.md"), "hello\n");
  git("add", "README.md");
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
  return dir;
}

describe("BranchCache", () => {
  it("normalizes trailing slashes and refreshes entries after TTL expiry", async () => {
    let now = 1_000;
    const probe = vi
      .fn()
      .mockResolvedValueOnce({ branch: "main", missing: false })
      .mockResolvedValueOnce({ branch: "feature", missing: false });
    const cache = new BranchCache({
      ttlMs: BRANCH_TTL_MS,
      probe,
      now: () => now,
    });

    const repo = join(tmpdir(), "natsu-norm-repo");
    expect(await cache.get(repo)).toBe("main");
    expect(await cache.get(`${repo}${sep}`)).toBe("main");
    expect(probe).toHaveBeenCalledTimes(1);

    now += BRANCH_TTL_MS;
    expect(await cache.get(repo)).toBe("feature");
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("applies longer negative TTL for missing directories", async () => {
    let now = 1_000;
    const probe = vi
      .fn()
      .mockResolvedValueOnce({ branch: "", missing: true })
      .mockResolvedValueOnce({ branch: "restored", missing: false });
    const cache = new BranchCache({
      ttlMs: BRANCH_TTL_MS,
      missingTtlMs: BRANCH_MISSING_TTL_MS,
      probe,
      now: () => now,
    });

    const missing = join(tmpdir(), "natsu-missing-dir");
    expect(await cache.get(missing)).toBe("");
    now += BRANCH_TTL_MS + 1;
    expect(await cache.get(missing)).toBe("");
    expect(probe).toHaveBeenCalledTimes(1);

    now += BRANCH_MISSING_TTL_MS;
    expect(await cache.get(missing)).toBe("restored");
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("prunes expired entries first and evicts oldest entries when maxEntries is exceeded", async () => {
    let now = 1_000;
    const probe = vi.fn(async (cwd: string) => ({
      branch: `b-${cwd.split(sep).at(-1)}`,
      missing: false,
    }));
    const cache = new BranchCache({
      ttlMs: 1_000,
      maxEntries: 2,
      probe,
      now: () => now,
    });

    const a = join(tmpdir(), "evict-a");
    const b = join(tmpdir(), "evict-b");
    const c = join(tmpdir(), "evict-c");

    await cache.get(a);
    now += 500;
    await cache.get(b);
    now += 600; // `a` is now expired (expiresAt=2000 <= 2100), `b` is still valid (expiresAt=2500)
    await cache.get(c);

    // `b` and `c` should still be cached; `a` was pruned.
    expect(probe).toHaveBeenCalledTimes(3);
    await cache.get(b);
    await cache.get(c);
    expect(probe).toHaveBeenCalledTimes(3);

    // Adding `a` again when both `b` and `c` are valid evicts the oldest (`b`).
    await cache.get(a);
    expect(probe).toHaveBeenCalledTimes(4);
    await cache.get(c);
    expect(probe).toHaveBeenCalledTimes(4);
    await cache.get(b);
    expect(probe).toHaveBeenCalledTimes(5);
  });

  it("does not cache stale result if invalidated while a probe is in flight", async () => {
    let releaseFirst!: () => void;
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    const probe = vi
      .fn()
      .mockImplementationOnce(async () => {
        await firstGate;
        return { branch: "old-branch", missing: false };
      })
      .mockResolvedValueOnce({ branch: "new-branch", missing: false });

    const cache = new BranchCache({ probe });
    const cwd = join(tmpdir(), "inflight-invalidate");
    const first = cache.get(cwd);
    cache.invalidate(cwd);
    const second = cache.get(cwd);
    expect(await second).toBe("new-branch");
    releaseFirst();
    expect(await first).toBe("old-branch");
    // Cache retains the newer branch rather than being overwritten by the stale first probe.
    expect(await cache.get(cwd)).toBe("new-branch");
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("handles real repositories, detached HEAD, and missing directories via probeGitBranch", async () => {
    const repo = createGitRepo("feature/test");
    expect(await probeGitBranch(repo)).toEqual({
      branch: "feature/test",
      missing: false,
    });

    execFileSync("git", ["checkout", "-q", "--detach", "HEAD"], { cwd: repo });
    expect(await probeGitBranch(repo)).toEqual({
      branch: "",
      missing: false,
    });

    const missing = join(repo, "does-not-exist");
    expect(await probeGitBranch(missing)).toEqual({
      branch: "",
      missing: true,
    });

    expect(branchCacheKey(`${repo}${sep}`)).toBe(branchCacheKey(repo));
  });
});

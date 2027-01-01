import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  FILE_PATHS_TTL_MS,
  FilePathsCache,
  filePathsCacheKey,
  type GitIndexStamp,
  resolveGitIndexPath,
  statGitIndex,
} from "./file-paths-cache";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

function createGitRepo(): string {
  const dir = mkdtempSync(join(tmpdir(), "natsu-file-cache-"));
  cleanups.push(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args: string[]) => execFileSync("git", args, { cwd: dir });
  git("init", "-q");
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

describe("FilePathsCache", () => {
  it("uses ten seconds only during continuous coverage and drops to two on loss", async () => {
    let now = 0;
    let token: symbol | undefined = Symbol();
    const load = vi.fn(async () => ({
      paths: [String(now)],
      gitIndexPath: null,
      gitIndexStamp: null,
    }));
    const cache = new FilePathsCache({
      load,
      coverage: () => token,
      now: () => now,
    });
    expect(await cache.get(".")).toEqual(["0"]);
    now = 9999;
    expect(await cache.get(".")).toEqual(["0"]);
    now++;
    expect(await cache.get(".")).toEqual(["10000"]);
    token = undefined;
    now++;
    expect(await cache.get(".")).toEqual(["10001"]);
    now += 1999;
    expect(await cache.get(".")).toEqual(["10001"]);
    now++;
    expect(await cache.get(".")).toEqual(["12001"]);
    token = Symbol();
    now++;
    expect(await cache.get(".")).toEqual(["12002"]);
    token = Symbol();
    now++;
    expect(await cache.get(".")).toEqual(["12003"]);
  });

  it("does not reuse an enumeration across a dropped watch", async () => {
    let token: symbol | undefined = Symbol();
    const load = vi.fn(async () => ({
      paths: [token ? "old" : "new"],
      gitIndexPath: null,
      gitIndexStamp: null,
    }));
    const cache = new FilePathsCache({ load, coverage: () => token });
    const first = cache.get(".");
    token = undefined;
    expect(await cache.get(".")).toEqual(["new"]);
    await first;
    expect(await cache.get(".")).toEqual(["new"]);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("normalizes trailing slashes, freezes cached snapshots, and refreshes after TTL expiry", async () => {
    let now = 1_000;
    const load = vi
      .fn()
      .mockResolvedValueOnce({
        paths: ["a.ts", "b.ts"],
        gitIndexPath: null,
        gitIndexStamp: null,
      })
      .mockResolvedValueOnce({
        paths: ["a.ts", "b.ts", "c.ts"],
        gitIndexPath: null,
        gitIndexStamp: null,
      });

    const cache = new FilePathsCache({
      ttlMs: FILE_PATHS_TTL_MS,
      load,
      now: () => now,
    });

    const repo = join(tmpdir(), "natsu-file-norm-repo");
    const first = await cache.get(repo);
    const second = await cache.get(`${repo}${sep}`);
    expect(first).toEqual(["a.ts", "b.ts"]);
    expect(second).toBe(first);
    expect(Object.isFrozen(first)).toBe(true);
    expect(load).toHaveBeenCalledTimes(1);

    now += FILE_PATHS_TTL_MS;
    const third = await cache.get(repo);
    expect(third).toEqual(["a.ts", "b.ts", "c.ts"]);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("deduplicates concurrent in-flight loads for the same workspace", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const load = vi.fn(async () => {
      await gate;
      return {
        paths: ["src/index.ts"],
        gitIndexPath: null,
        gitIndexStamp: null,
      };
    });

    const cache = new FilePathsCache({ load });
    const repo = join(tmpdir(), "natsu-file-inflight");

    const p1 = cache.get(repo);
    const p2 = cache.get(`${repo}${sep}`);
    const p3 = cache.get(repo);
    release();

    const [r1, r2, r3] = await Promise.all([p1, p2, p3]);
    expect(r1).toEqual(["src/index.ts"]);
    expect(r2).toBe(r1);
    expect(r3).toBe(r1);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it.each([true, false])(
    "blocks late fills during refresh or invalidation (refresh=%s)",
    async (refresh) => {
      let releaseFirst!: () => void;
      const firstGate = new Promise<void>((resolve) => {
        releaseFirst = resolve;
      });
      const load = vi
        .fn()
        .mockImplementationOnce(async () => {
          await firstGate;
          return {
            paths: ["old.ts"],
            gitIndexPath: null,
            gitIndexStamp: null,
          };
        })
        .mockResolvedValueOnce({
          paths: ["new.ts"],
          gitIndexPath: null,
          gitIndexStamp: null,
        });

      const cache = new FilePathsCache({ load });
      const repo = join(tmpdir(), "natsu-file-inflight-invalidate");

      const first = cache.get(repo);
      if (!refresh) cache.invalidate(repo);
      const second = cache.get(repo, refresh);
      expect(await second).toEqual(["new.ts"]);

      releaseFirst();
      expect(await first).toEqual(["old.ts"]);
      expect(await cache.get(repo)).toEqual(["new.ts"]);
      expect(load).toHaveBeenCalledTimes(2);
    },
  );

  it("does not cache errors and allows subsequent retries to succeed", async () => {
    const load = vi
      .fn()
      .mockRejectedValueOnce(new Error("broken index"))
      .mockResolvedValueOnce({
        paths: ["recovered.ts"],
        gitIndexPath: null,
        gitIndexStamp: null,
      });

    const cache = new FilePathsCache({ load });
    const repo = join(tmpdir(), "natsu-file-error-retry");

    await expect(cache.get(repo)).rejects.toThrow("broken index");
    expect(await cache.get(repo)).toEqual(["recovered.ts"]);
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("prunes expired entries first and evicts oldest entries when maxEntries is exceeded", async () => {
    let now = 1_000;
    const load = vi.fn(async (root: string) => ({
      paths: [`${root.split(sep).at(-1)}.ts`],
      gitIndexPath: null,
      gitIndexStamp: null,
    }));

    const cache = new FilePathsCache({
      ttlMs: 1_000,
      maxEntries: 2,
      load,
      now: () => now,
    });

    const a = join(tmpdir(), "file-evict-a");
    const b = join(tmpdir(), "file-evict-b");
    const c = join(tmpdir(), "file-evict-c");

    await cache.get(a);
    now += 500;
    await cache.get(b);
    now += 600; // `a` expired (2000 <= 2100), `b` valid (2500)
    await cache.get(c);

    expect(load).toHaveBeenCalledTimes(3);
    await cache.get(b);
    await cache.get(c);
    expect(load).toHaveBeenCalledTimes(3);

    // Adding `a` again when both `b` and `c` are valid evicts the oldest (`b`).
    await cache.get(a);
    expect(load).toHaveBeenCalledTimes(4);
    await cache.get(c);
    expect(load).toHaveBeenCalledTimes(4);
    await cache.get(b);
    expect(load).toHaveBeenCalledTimes(5);
  });

  it("revalidates cached Git repositories when .git/index mtimeMs or size changes", async () => {
    let stamp: GitIndexStamp = { exists: true, mtimeMs: 100, size: 512 };
    const statIndex = vi.fn(async () => stamp);
    const load = vi
      .fn()
      .mockResolvedValueOnce({
        paths: ["a.ts"],
        gitIndexPath: "/repo/.git/index",
        gitIndexStamp: { exists: true, mtimeMs: 100, size: 512 },
      })
      .mockResolvedValueOnce({
        paths: ["a.ts", "b.ts"],
        gitIndexPath: "/repo/.git/index",
        gitIndexStamp: { exists: true, mtimeMs: 200, size: 512 },
      })
      .mockResolvedValueOnce({
        paths: ["a.ts", "b.ts", "c.ts"],
        gitIndexPath: "/repo/.git/index",
        gitIndexStamp: { exists: true, mtimeMs: 200, size: 640 },
      });

    const cache = new FilePathsCache({
      ttlMs: 10_000,
      load,
      statIndex,
    });

    const repo = join(tmpdir(), "natsu-git-index-check");
    expect(await cache.get(repo)).toEqual(["a.ts"]);
    // Same stamp -> cache hit.
    expect(await cache.get(repo)).toEqual(["a.ts"]);
    expect(load).toHaveBeenCalledTimes(1);

    // mtimeMs changed -> immediate refresh.
    stamp = { exists: true, mtimeMs: 200, size: 512 };
    expect(await cache.get(repo)).toEqual(["a.ts", "b.ts"]);
    expect(load).toHaveBeenCalledTimes(2);

    // size changed -> immediate refresh.
    stamp = { exists: true, mtimeMs: 200, size: 640 };
    expect(await cache.get(repo)).toEqual(["a.ts", "b.ts", "c.ts"]);
    expect(load).toHaveBeenCalledTimes(3);
  });

  it("resolves .git/index for standard repos, subdirectories, and worktree .git file pointers", async () => {
    const repo = createGitRepo();
    const nested = join(repo, "src", "nested");
    mkdirSync(nested, { recursive: true });

    const expectedIndex = join(repo, ".git", "index");
    expect(await resolveGitIndexPath(repo)).toBe(expectedIndex);
    expect(await resolveGitIndexPath(nested)).toBe(expectedIndex);
    const stamp = await statGitIndex(expectedIndex);
    expect(stamp.exists).toBe(true);

    // Real git worktree where `.git` is a `gitdir: ...` file pointer.
    const worktreeParent = mkdtempSync(join(tmpdir(), "natsu-wt-parent-"));
    cleanups.push(() =>
      rmSync(worktreeParent, { recursive: true, force: true }),
    );
    const worktreeDir = join(worktreeParent, "wt-branch");
    execFileSync(
      "git",
      ["worktree", "add", "-q", "-b", "wt-test", worktreeDir],
      {
        cwd: repo,
      },
    );
    const worktreeIndex = await resolveGitIndexPath(worktreeDir);
    expect(worktreeIndex).not.toBeNull();
    expect(worktreeIndex).toContain("worktrees");
    expect((await statGitIndex(worktreeIndex!)).exists).toBe(true);

    // Non-Git directory resolves to null.
    const plain = mkdtempSync(join(tmpdir(), "natsu-plain-dir-"));
    cleanups.push(() => rmSync(plain, { recursive: true, force: true }));
    expect(await resolveGitIndexPath(plain)).toBeNull();
    expect(filePathsCacheKey(`${repo}${sep}`)).toBe(filePathsCacheKey(repo));
  });
});

import { describe, expect, it, vi } from "vitest";
import { classifyPrError, type HostPrStatus, PrStatusCache } from "./pr-status";

describe("classifyPrError", () => {
  it("classifies no_pr, missing, auth, rate_limit, timeout, network, and other errors", () => {
    expect(
      classifyPrError({
        stderr: 'no pull requests found for branch "feat/test"',
      }),
    ).toBe("no_pr");
    expect(
      classifyPrError({
        stderr: "GraphQL: Could not resolve to a PullRequest",
      }),
    ).toBe("no_pr");
    expect(
      classifyPrError({ code: "ENOENT", message: "spawn gh ENOENT" }),
    ).toBe("missing");
    expect(
      classifyPrError({
        stderr: "To get started with GitHub CLI, please run: gh auth login",
      }),
    ).toBe("auth");
    expect(
      classifyPrError({
        stderr: "HTTP 401: Bad credentials",
      }),
    ).toBe("auth");
    expect(
      classifyPrError({
        stderr: "HTTP 403: API rate limit exceeded for user",
      }),
    ).toBe("rate_limit");
    expect(
      classifyPrError({
        killed: true,
        signal: "SIGTERM",
        message: "Command timed out",
      }),
    ).toBe("timeout");
    expect(
      classifyPrError({
        code: "ECONNREFUSED",
        message: "connect ECONNREFUSED",
      }),
    ).toBe("network");
    expect(classifyPrError(new Error("unexpected exit 1"))).toBe("other");
  });
});

describe("PrStatusCache", () => {
  it("caches PR status within TTL and shares entries across get and getOpenPr", async () => {
    let clock = 1_000;
    const pr: HostPrStatus = {
      number: 42,
      title: "Optimize polling",
      url: "https://github.com/example/repo/pull/42",
      state: "open",
    };
    const probe = vi.fn(async () => pr);
    const cache = new PrStatusCache({
      ttlMs: 60_000,
      probe,
      now: () => clock,
    });
    const ctx = {
      branch: "feat/cache",
      remote: "origin",
      defaultBranch: "main",
    };

    expect(await cache.get("/repo", ctx)).toEqual(pr);
    expect(await cache.getOpenPr("/repo", ctx)).toEqual({
      number: 42,
      url: pr.url,
    });
    expect(await cache.get("/repo", ctx)).toEqual(pr);
    expect(probe).toHaveBeenCalledTimes(1);

    clock += 60_001;
    expect(await cache.get("/repo", ctx)).toEqual(pr);
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("returns null from getOpenPr for closed/merged PRs while preserving full get() result", async () => {
    const merged: HostPrStatus = {
      number: 7,
      title: "Merged PR",
      url: "https://github.com/example/repo/pull/7",
      state: "merged",
    };
    const probe = vi.fn(async () => merged);
    const cache = new PrStatusCache({ probe });
    const ctx = {
      branch: "feat/merged",
      remote: "origin",
      defaultBranch: "main",
    };

    expect(await cache.get("/repo", ctx)).toEqual(merged);
    expect(await cache.getOpenPr("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(1);
  });

  it("deduplicates concurrent in-flight requests for the same repo and branch", async () => {
    let finish!: (value: HostPrStatus | null) => void;
    const probe = vi.fn(
      () =>
        new Promise<HostPrStatus | null>((resolve) => {
          finish = resolve;
        }),
    );
    const cache = new PrStatusCache({ probe });
    const ctx = {
      branch: "feat/concurrent",
      remote: "origin",
      defaultBranch: "main",
    };

    const p1 = cache.get("/repo", ctx);
    const p2 = cache.getOpenPr("/repo", ctx);
    const p3 = cache.get("/repo", ctx);
    expect(probe).toHaveBeenCalledTimes(1);

    const pr: HostPrStatus = {
      number: 11,
      title: "Concurrent",
      url: "https://github.com/example/repo/pull/11",
      state: "open",
    };
    finish(pr);

    expect(await p1).toEqual(pr);
    expect(await p2).toEqual({ number: 11, url: pr.url });
    expect(await p3).toEqual(pr);
    expect(probe).toHaveBeenCalledTimes(1);
  });

  it("short-circuits locally without calling probe when no remote, detached HEAD, or on default branch", async () => {
    const probe = vi.fn(async () => ({
      number: 1,
      title: "Should not run",
      url: "https://github.com/example/repo/pull/1",
      state: "open",
    }));
    const cache = new PrStatusCache({ probe });

    // No remote
    expect(
      await cache.get("/repo", {
        branch: "feat/x",
        remote: null,
        defaultBranch: "main",
      }),
    ).toBeNull();
    // Detached HEAD
    expect(
      await cache.get("/repo", {
        branch: null,
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();
    expect(
      await cache.getOpenPr("/repo", {
        branch: "",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();
    // On default branch
    expect(
      await cache.get("/repo", {
        branch: "main",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();
    expect(
      await cache.getOpenPr("/repo", {
        branch: "main",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();

    expect(probe).not.toHaveBeenCalled();
  });

  it("isolates cache entries by repository path and branch name", async () => {
    let counter = 0;
    const probe = vi.fn(async () => ({
      number: ++counter,
      title: `PR ${counter}`,
      url: `https://github.com/example/repo/pull/${counter}`,
      state: "open",
    }));
    const cache = new PrStatusCache({ probe });

    const a1 = await cache.get("/repo-a", {
      branch: "feat/1",
      remote: "origin",
      defaultBranch: "main",
    });
    const a2 = await cache.get("/repo-a", {
      branch: "feat/2",
      remote: "origin",
      defaultBranch: "main",
    });
    const b1 = await cache.get("/repo-b", {
      branch: "feat/1",
      remote: "origin",
      defaultBranch: "main",
    });

    expect(a1?.number).toBe(1);
    expect(a2?.number).toBe(2);
    expect(b1?.number).toBe(3);
    expect(probe).toHaveBeenCalledTimes(3);
  });

  it("applies exponential backoff (60s -> 120s -> 240s -> 300s cap) on global failures and resets on invalidate", async () => {
    let clock = 10_000;
    const probe = vi.fn(async () => {
      throw Object.assign(new Error("Command timed out"), {
        killed: true,
        signal: "SIGTERM",
      });
    });
    const cache = new PrStatusCache({
      backoffBaseMs: 60_000,
      backoffMaxMs: 300_000,
      probe,
      now: () => clock,
    });
    const ctx = {
      branch: "feat/backoff",
      remote: "origin",
      defaultBranch: "main",
    };

    // Failure #1 -> 60s backoff
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(1);

    clock += 59_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(1);

    // Failure #2 -> 120s backoff
    clock += 2_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(2);

    clock += 119_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(2);

    // Failure #3 -> 240s backoff
    clock += 2_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(3);

    clock += 239_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(3);

    // Failure #4 -> capped at 300s
    clock += 2_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(4);

    clock += 299_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(4);

    clock += 2_000;
    expect(await cache.get("/repo", ctx)).toBeNull();
    expect(probe).toHaveBeenCalledTimes(5);

    // Invalidation clears backoff immediately
    cache.invalidate("/repo");
    probe.mockResolvedValueOnce({
      number: 99,
      title: "Recovered",
      url: "https://github.com/example/repo/pull/99",
      state: "open",
    });
    expect(await cache.get("/repo", ctx)).toMatchObject({ number: 99 });
    expect(probe).toHaveBeenCalledTimes(6);
  });

  it("caches 'no pull requests found' as null without triggering global backoff for other repos", async () => {
    const clock = 1_000;
    const probe = vi
      .fn<() => Promise<HostPrStatus | null>>()
      .mockRejectedValueOnce({
        stderr: 'no pull requests found for branch "feat/none"',
      })
      .mockResolvedValueOnce({
        number: 5,
        title: "Other repo PR",
        url: "https://github.com/example/other/pull/5",
        state: "open",
      });
    const cache = new PrStatusCache({
      ttlMs: 60_000,
      probe,
      now: () => clock,
    });

    expect(
      await cache.get("/repo-1", {
        branch: "feat/none",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();
    // Cached within TTL
    expect(
      await cache.get("/repo-1", {
        branch: "feat/none",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toBeNull();
    expect(probe).toHaveBeenCalledTimes(1);

    // Other repo is NOT backed off
    expect(
      await cache.get("/repo-2", {
        branch: "feat/active",
        remote: "origin",
        defaultBranch: "main",
      }),
    ).toMatchObject({ number: 5 });
    expect(probe).toHaveBeenCalledTimes(2);
  });

  it("drops stale in-flight results if invalidated mid-flight and enforces maxEntries", async () => {
    const clock = 1_000;
    let resolveFirst!: (value: HostPrStatus | null) => void;
    const probe = vi
      .fn<() => Promise<HostPrStatus | null>>()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValue({
        number: 2,
        title: "Fresh",
        url: "https://github.com/example/repo/pull/2",
        state: "open",
      });
    const cache = new PrStatusCache({
      maxEntries: 2,
      probe,
      now: () => clock,
    });
    const ctx = {
      branch: "feat/stale",
      remote: "origin",
      defaultBranch: "main",
    };

    const inFlight = cache.get("/repo", ctx);
    cache.invalidate("/repo");
    resolveFirst({
      number: 1,
      title: "Stale",
      url: "https://github.com/example/repo/pull/1",
      state: "open",
    });
    await inFlight;

    // Next call must re-probe rather than returning stale cached entry
    expect(await cache.get("/repo", ctx)).toMatchObject({ number: 2 });
    expect(probe).toHaveBeenCalledTimes(2);

    // Bounded capacity: adding 3rd entry evicts oldest
    await cache.get("/repo-2", ctx);
    await cache.get("/repo-3", ctx);
    await cache.get("/repo", ctx);
    expect(probe).toHaveBeenCalledTimes(5);
  });
});

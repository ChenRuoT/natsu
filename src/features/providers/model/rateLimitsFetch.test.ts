// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

const child = vi.hoisted(() => ({
  live: 0,
  maxLive: 0,
  spawned: [] as string[],
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../../platform/tauri/fs", () => ({
  homeDir: async () => "/home/test",
}));
vi.mock("../../../integrations/harness/core/child", () => ({
  execChild: vi.fn(),
  resolveClaudeBinary: async () => ({ path: "/bin/claude" }),
  resolveCodexBinary: async () => ({ path: "/bin/codex" }),
  inspectHarnessBinary: async () => ({
    path: "/bin/devin",
    version: "devin 3000.6.7 (260a97c8)",
  }),
  spawnChild: async (
    _id: string,
    _path: string,
    _args: string[],
    _cwd: string,
    account: { id: string },
  ) => {
    child.live += 1;
    child.maxLive = Math.max(child.maxLive, child.live);
    child.spawned.push(account.id);
  },
  watchChild: () => undefined,
  unwatchChild: () => {
    child.live = Math.max(0, child.live - 1);
  },
  killChild: async () => undefined,
}));
vi.mock("../../../integrations/harness/core/jsonRpc", () => ({
  JsonRpcClient: class {
    close() {}
    pushLine() {}
    respond() {
      return Promise.resolve();
    }
    notify() {
      return Promise.resolve();
    }
    async request(method: string) {
      if (method !== "account/rateLimits/read") return {};
      await new Promise((resolve) => setTimeout(resolve, 5));
      return {
        rateLimits: {
          primary: { usedPercent: 10, windowDurationMins: 300 },
        },
      };
    }
  },
}));

import { execChild } from "../../../integrations/harness/core/child";
import { claudeUsageWindows } from "../../../integrations/harness/providers/claude/claudeProtocol";
import { clearCachedRateLimits, getCachedRateLimits, loadRateLimits } from "./rateLimitsCache";
import { invoke } from "@tauri-apps/api/core";
import {
  cachedDevinIdentity,
  fetchAntigravityRateLimits,
  fetchCodexRateLimits,
  fetchDevinRateLimits,
} from "./rateLimitsFetch";

describe("fetchDevinRateLimits", () => {
  const signedIn = {
    status: "ok",
    httpStatus: 200,
    usage: { name: "Ada", email: "ada@example.com", plan: "Pro", weeklyRemainingPercent: 42 },
  };

  it("sends the installed CLI's version and keeps the identity it returns", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(signedIn);
    const limits = await fetchDevinRateLimits();
    expect(invoke).toHaveBeenLastCalledWith("fetch_devin_usage", { cliVersion: "3000.6.7" });
    expect(limits.weekly?.usedPercent).toBe(58);
    expect(cachedDevinIdentity()).toEqual({ name: "Ada", email: "ada@example.com", plan: "Pro" });
  });

  it("forgets the identity when the key is rejected, not on a network failure", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(signedIn);
    await fetchDevinRateLimits();
    vi.mocked(invoke).mockResolvedValueOnce({
      status: "error",
      error: "Devin usage request failed: timeout",
    });
    await fetchDevinRateLimits();
    expect(cachedDevinIdentity()?.email).toBe("ada@example.com");
    vi.mocked(invoke).mockResolvedValueOnce({
      status: "error",
      httpStatus: 401,
      error: "Devin sign-in expired",
    });
    const limits = await fetchDevinRateLimits();
    expect(limits.status).toBe("error");
    expect(cachedDevinIdentity()).toBeNull();
  });
});

describe("fetchAntigravityRateLimits", () => {
  it("maps the CLI quota report onto rate-limit windows", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      status: "ok",
      groups: [
        {
          name: "Gemini",
          buckets: [
            { id: "w", name: "Weekly", window: "weekly", remainingFraction: 0.6, resetTime: null },
          ],
        },
      ],
    });
    const limits = await fetchAntigravityRateLimits();
    expect(invoke).toHaveBeenLastCalledWith("fetch_antigravity_usage");
    expect(limits.status).toBe("ok");
    expect(limits.weekly?.usedPercent).toBe(40);
  });

  it("separates a missing CLI or sign-in from a transient failure", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ status: "cliUnavailable" });
    expect((await fetchAntigravityRateLimits()).status).toBe("unavailable");
    vi.mocked(invoke).mockResolvedValueOnce({ status: "signInRequired" });
    expect((await fetchAntigravityRateLimits()).status).toBe("unavailable");
    vi.mocked(invoke).mockResolvedValueOnce({ status: "timedOut" });
    expect((await fetchAntigravityRateLimits()).status).toBe("error");
    vi.mocked(invoke).mockRejectedValueOnce(new Error("boom"));
    expect(await fetchAntigravityRateLimits()).toMatchObject({ status: "error", error: "boom" });
  });
});

describe("fetchCodexRateLimits", () => {
  beforeEach(() => {
    child.live = 0;
    child.maxLive = 0;
    child.spawned = [];
  });

  it("runs usage probes for different accounts one at a time", async () => {
    const results = await Promise.all([
      fetchCodexRateLimits("default"),
      fetchCodexRateLimits("account-work"),
      fetchCodexRateLimits("account-personal"),
    ]);

    expect(child.maxLive).toBe(1);
    expect(child.spawned).toEqual(["default", "account-work", "account-personal"]);
    expect(results.map((result) => result.session?.usedPercent)).toEqual([10, 10, 10]);
  });
});

describe("Claude CLI credentials and streamed usage", () => {
  beforeEach(() => {
    clearCachedRateLimits();
    vi.mocked(invoke).mockReset();
    vi.mocked(execChild).mockReset();
  });

  function report(info: Record<string, unknown>) {
    const windows = claudeUsageWindows({ rate_limit_info: info });
    window.dispatchEvent(new CustomEvent("natsu:claude-usage-windows", { detail: windows }));
  }

  it("keeps both live windows across partial events and a concurrent refresh", async () => {
    const token = JSON.stringify({ loggedIn: true, authMethod: "oauth_token" });
    vi.mocked(execChild).mockResolvedValue(token);
    expect(await loadRateLimits("claude")).toMatchObject({
      status: "ok",
      claudeAuthMethod: "oauth_token",
      session: null,
    });
    const refresh = loadRateLimits("claude", "default", true);
    const reset = Math.floor(Date.now() / 1000) + 3600;
    report({
      unifiedWindows: {
        five_hour: { utilization: 0, resetsAt: reset },
        seven_day: { utilization: 0.08 },
      },
    });
    expect(await refresh).toMatchObject({
      session: { usedPercent: 0, resetsAt: reset * 1000 },
      weekly: { usedPercent: 8 },
    });
    report({ rateLimitType: "five_hour", utilization: 0.25 });
    report({ rateLimitType: "seven_day", utilization: 8 });
    expect(getCachedRateLimits("claude")).toMatchObject({
      session: { usedPercent: 25 },
      weekly: { usedPercent: 8 },
    });
    expect(getCachedRateLimits("claude", "work").session).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(execChild).mockResolvedValue('{"loggedIn":true,"authMethod":"api_key"}');
    expect(await loadRateLimits("claude", "default", true)).toMatchObject({
      claudeAuthMethod: "api_key",
      weekly: null,
    });
    vi.mocked(execChild).mockResolvedValue(token);
    expect((await loadRateLimits("claude", "default", true)).session).toBeNull();
  });

  it("distinguishes a failed probe from logged out and leaves named profiles isolated", async () => {
    vi.mocked(invoke).mockResolvedValue({ status: "unavailable" });
    vi.mocked(execChild).mockResolvedValue("unsupported");
    expect((await loadRateLimits("claude")).status).toBe("error");
    vi.mocked(execChild).mockResolvedValue('{"loggedIn":false,"authMethod":"none"}');
    expect((await loadRateLimits("claude", "default", true)).status).toBe("unavailable");
    await loadRateLimits("claude", "work");
    expect(execChild).toHaveBeenCalledTimes(2);
    expect(invoke).toHaveBeenLastCalledWith("fetch_claude_usage", { accountId: "work" });
  });
});

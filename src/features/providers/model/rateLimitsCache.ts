import { useSyncExternalStore } from "react";
import {
  CLAUDE_USAGE_WINDOWS_EVENT,
  errorRateLimits,
  fetchingRateLimits,
  idleRateLimits,
  type ProviderRateLimits,
  type RateLimitProvider,
} from "./rateLimits";
import {
  fetchAntigravityRateLimits,
  fetchClaudeRateLimits,
  fetchCodexRateLimits,
  fetchDevinRateLimits,
  fetchOpencodeGoRateLimits,
} from "./rateLimitsFetch";

import type { ClaudeUsageWindows } from "../../../integrations/harness/providers/claude/claudeProtocol";

const snapshots = new Map<string, ProviderRateLimits>();
const pending = new Map<string, Promise<ProviderRateLimits>>();
const queuedRefreshes = new Map<string, Promise<ProviderRateLimits>>();
const listeners = new Set<() => void>();
let allSnapshots: Record<string, ProviderRateLimits> = {};

function keyFor(provider: RateLimitProvider, accountId: string): string {
  return `${provider}:${accountId}`;
}

function publish(key: string, value: ProviderRateLimits): void {
  snapshots.set(key, value);
  allSnapshots = { ...allSnapshots, [key]: value };
  for (const listener of listeners) listener();
}

// Only the default token login uses CLI windows. Keep events that arrive
// during the auth probe, then reconcile against its effective credential.
let tokenWindows: ClaudeUsageWindows = {};
let tokenUpdatedAt = 0;
if (typeof window !== "undefined") {
  window.addEventListener(CLAUDE_USAGE_WINDOWS_EVENT, (event) => {
    const current = getCachedRateLimits("claude");
    if (
      current.status !== "idle" &&
      current.status !== "fetching" &&
      current.claudeAuthMethod !== "oauth_token"
    )
      return;
    tokenWindows = { ...tokenWindows, ...(event as CustomEvent<ClaudeUsageWindows>).detail };
    tokenUpdatedAt = Date.now();
    if (current.claudeAuthMethod === "oauth_token") {
      publish("claude:default", withTokenWindows(current));
    }
  });
}

function withTokenWindows(result: ProviderRateLimits): ProviderRateLimits {
  for (const key of ["session", "weekly"] as const) {
    const reset = tokenWindows[key]?.resetsAt;
    if (reset != null && reset <= Date.now()) delete tokenWindows[key];
  }
  return {
    ...result,
    session: null,
    weekly: null,
    ...tokenWindows,
    updatedAt: tokenUpdatedAt || result.updatedAt,
  };
}

export function subscribeRateLimits(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getAllRateLimits(): Record<string, ProviderRateLimits> {
  return allSnapshots;
}

export function getCachedRateLimits(
  provider: RateLimitProvider,
  accountId = "default",
): ProviderRateLimits {
  return snapshots.get(keyFor(provider, accountId)) ?? idle[provider];
}

const idle: Record<RateLimitProvider, ProviderRateLimits> = {
  claude: idleRateLimits("claude"),
  codex: idleRateLimits("codex"),
  opencode: idleRateLimits("opencode"),
  devin: idleRateLimits("devin"),
  antigravity: idleRateLimits("antigravity"),
};

export function useCachedRateLimits(
  provider: RateLimitProvider,
  accountId = "default",
): ProviderRateLimits {
  return useSyncExternalStore(
    subscribeRateLimits,
    () => getCachedRateLimits(provider, accountId),
    () => getCachedRateLimits(provider, accountId),
  );
}

export function setCachedRateLimits(
  provider: RateLimitProvider,
  accountId: string,
  value: ProviderRateLimits,
): void {
  publish(keyFor(provider, accountId), value);
}

/** Fetch an account once per window lifetime, or again on explicit refresh. */
export function loadRateLimits(
  provider: RateLimitProvider,
  accountId = "default",
  force = false,
): Promise<ProviderRateLimits> {
  const key = keyFor(provider, accountId);
  const running = pending.get(key);
  if (running) {
    if (!force) return running;
    const queued = queuedRefreshes.get(key);
    if (queued) return queued;
    const next = running.then(() => loadRateLimits(provider, accountId, true));
    queuedRefreshes.set(key, next);
    void next.finally(() => {
      if (queuedRefreshes.get(key) === next) queuedRefreshes.delete(key);
    });
    return next;
  }
  const cached = snapshots.get(key);
  if (cached && !force) return Promise.resolve(cached);

  publish(key, fetchingRateLimits(provider, cached));
  const run = (async () => {
    try {
      let result =
        provider === "claude"
          ? await fetchClaudeRateLimits(accountId)
          : provider === "codex"
            ? await fetchCodexRateLimits(accountId)
            : provider === "devin"
              ? await fetchDevinRateLimits()
              : provider === "antigravity"
                ? await fetchAntigravityRateLimits()
                : await fetchOpencodeGoRateLimits();
      if (key === "claude:default") {
        if (result.claudeAuthMethod === "oauth_token") result = withTokenWindows(result);
        else {
          tokenWindows = {};
          tokenUpdatedAt = 0;
        }
      }
      publish(key, result);
      return result;
    } catch (error) {
      const result = errorRateLimits(
        provider,
        error instanceof Error ? error.message : String(error),
        getCachedRateLimits(provider, accountId),
      );
      publish(key, result);
      return result;
    } finally {
      pending.delete(key);
    }
  })();
  pending.set(key, run);
  return run;
}

/** Also used when an account is removed and by tests that need a clean cache. */
export function clearCachedRateLimits(provider?: RateLimitProvider, accountId?: string): void {
  if (!provider || !accountId || (provider === "claude" && accountId === "default")) {
    tokenWindows = {};
    tokenUpdatedAt = 0;
  }
  if (provider && accountId) {
    const key = keyFor(provider, accountId);
    snapshots.delete(key);
    const { [key]: _removed, ...rest } = allSnapshots;
    allSnapshots = rest;
  } else {
    snapshots.clear();
    allSnapshots = {};
  }
  for (const listener of listeners) listener();
}

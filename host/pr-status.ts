import { execFile } from "node:child_process";
import { resolve } from "node:path";
import { promisify } from "node:util";
import { hostGitBranch, hostGitRemoteDefaultBranchFast } from "./workspace";

const exec = promisify(execFile);

export const PR_STATUS_TTL_MS = 60_000;
export const PR_BACKOFF_BASE_MS = 60_000;
export const PR_BACKOFF_MAX_MS = 300_000;
export const MAX_PR_CACHE_ENTRIES = 256;
export const PR_QUERY_TIMEOUT_MS = 8_000;

export type HostPrStatus = {
  number: number;
  title: string;
  url: string;
  state: string;
};

export type HostOpenPr = {
  number: number;
  url: string;
};

export type PrLocalContext = {
  branch: string | null;
  remote: string | null;
  defaultBranch: string | null;
};

export type PrFailureKind =
  "no_pr" | "missing" | "auth" | "rate_limit" | "timeout" | "network" | "other";

export type PrProbe = (root: string) => Promise<HostPrStatus | null>;

export type PrContextResolver = (root: string) => Promise<PrLocalContext>;

export type PrStatusCacheOptions = {
  ttlMs?: number;
  backoffBaseMs?: number;
  backoffMaxMs?: number;
  maxEntries?: number;
  probe?: PrProbe;
  resolveContext?: PrContextResolver;
  now?: () => number;
};

type CacheEntry = {
  value: HostPrStatus | null;
  expiresAt: number;
};

type BackoffState = {
  failures: number;
  until: number;
  kind: Exclude<PrFailureKind, "no_pr">;
};

export function prRepoKey(root: string): string {
  const normalized = resolve(root);
  return process.platform === "win32" ? normalized.toLowerCase() : normalized;
}

function prCacheKey(repoKey: string, branch: string): string {
  return `${repoKey}\0${branch}`;
}

function extractErrorDetails(error: unknown): {
  code?: string;
  killed?: boolean;
  signal?: string | null;
  text: string;
} {
  if (!error || typeof error !== "object") {
    return { text: String(error ?? "") };
  }
  const err = error as {
    code?: unknown;
    killed?: unknown;
    signal?: unknown;
    stderr?: unknown;
    stdout?: unknown;
    message?: unknown;
  };
  const parts = [
    typeof err.message === "string" ? err.message : "",
    typeof err.stderr === "string" ? err.stderr : "",
    typeof err.stdout === "string" ? err.stdout : "",
  ].filter(Boolean);
  return {
    code: typeof err.code === "string" ? err.code : undefined,
    killed: err.killed === true,
    signal: typeof err.signal === "string" ? err.signal : null,
    text: parts.join("\n"),
  };
}

/** Classifies a `gh pr view` error for caching vs. categorized backoff. */
export function classifyPrError(error: unknown): PrFailureKind {
  const { code, killed, signal, text } = extractErrorDetails(error);
  const lower = text.toLowerCase();

  if (
    lower.includes("no pull requests found for branch") ||
    lower.includes("could not resolve to a pullrequest")
  ) {
    return "no_pr";
  }

  if (
    code === "ENOENT" ||
    lower.includes("enoent") ||
    lower.includes("not recognized as an internal or external command") ||
    lower.includes("command not found")
  ) {
    return "missing";
  }

  if (
    lower.includes("not logged into") ||
    lower.includes("gh auth login") ||
    lower.includes("authentication failed") ||
    lower.includes("bad credentials") ||
    lower.includes("no oauth token") ||
    lower.includes("http 401") ||
    /\b401\b/.test(lower)
  ) {
    return "auth";
  }

  if (
    lower.includes("rate limit") ||
    lower.includes("secondary rate limit") ||
    lower.includes("too many requests") ||
    lower.includes("abuse detection") ||
    lower.includes("http 429") ||
    /\b429\b/.test(lower)
  ) {
    return "rate_limit";
  }

  if (
    killed ||
    signal === "SIGTERM" ||
    code === "ETIMEDOUT" ||
    lower.includes("timed out") ||
    lower.includes("timeout")
  ) {
    return "timeout";
  }

  if (
    code === "ECONNREFUSED" ||
    code === "ECONNRESET" ||
    code === "ENOTFOUND" ||
    code === "EAI_AGAIN" ||
    lower.includes("econnrefused") ||
    lower.includes("econnreset") ||
    lower.includes("enotfound") ||
    lower.includes("eai_again") ||
    lower.includes("dial tcp") ||
    lower.includes("tls handshake") ||
    lower.includes("network is unreachable") ||
    lower.includes("error connecting to")
  ) {
    return "network";
  }

  return "other";
}

function isGlobalFailureKind(kind: Exclude<PrFailureKind, "no_pr">): boolean {
  return (
    kind === "missing" ||
    kind === "auth" ||
    kind === "rate_limit" ||
    kind === "timeout" ||
    kind === "network"
  );
}

/** Queries GitHub CLI for the current branch's PR metadata. */
export async function probeGhPrStatus(
  root: string,
): Promise<HostPrStatus | null> {
  const { stdout } = await exec(
    "gh",
    ["pr", "view", "--json", "number,title,url,state"],
    {
      cwd: root,
      timeout: PR_QUERY_TIMEOUT_MS,
      maxBuffer: 1024 * 1024,
      encoding: "utf8",
      windowsHide: true,
      env: {
        ...process.env,
        GH_PROMPT_DISABLED: "1",
        GIT_TERMINAL_PROMPT: "0",
      },
    },
  );
  const trimmed = stdout.trim();
  if (!trimmed) return null;
  const parsed = JSON.parse(trimmed) as Partial<HostPrStatus>;
  if (
    typeof parsed.number !== "number" ||
    typeof parsed.url !== "string" ||
    typeof parsed.state !== "string"
  ) {
    return null;
  }
  return {
    number: parsed.number,
    title: typeof parsed.title === "string" ? parsed.title : "",
    url: parsed.url,
    state: parsed.state.toLowerCase(),
  };
}

async function defaultResolveContext(root: string): Promise<PrLocalContext> {
  const [branch, { remote, defaultBranch }] = await Promise.all([
    hostGitBranch(root),
    hostGitRemoteDefaultBranchFast(root),
  ]);
  return { branch, remote, defaultBranch };
}

export class PrStatusCache {
  private readonly cache = new Map<string, CacheEntry>();
  private readonly inFlight = new Map<string, Promise<HostPrStatus | null>>();
  private readonly repoBackoff = new Map<string, BackoffState>();
  private globalBackoff: BackoffState | null = null;
  private readonly ttlMs: number;
  private readonly backoffBaseMs: number;
  private readonly backoffMaxMs: number;
  private readonly maxEntries: number;
  private readonly probe: PrProbe;
  private readonly resolveContext: PrContextResolver;
  private readonly now: () => number;

  constructor(options: PrStatusCacheOptions = {}) {
    this.ttlMs = options.ttlMs ?? PR_STATUS_TTL_MS;
    this.backoffBaseMs = options.backoffBaseMs ?? PR_BACKOFF_BASE_MS;
    this.backoffMaxMs = options.backoffMaxMs ?? PR_BACKOFF_MAX_MS;
    this.maxEntries = Math.max(1, options.maxEntries ?? MAX_PR_CACHE_ENTRIES);
    this.probe = options.probe ?? probeGhPrStatus;
    this.resolveContext = options.resolveContext ?? defaultResolveContext;
    this.now = options.now ?? Date.now;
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
    for (const [repoKey, state] of this.repoBackoff) {
      if (state.until <= now) {
        this.repoBackoff.delete(repoKey);
      }
    }
  }

  private isBackedOff(repoKey: string, now: number): boolean {
    if (this.globalBackoff && this.globalBackoff.until > now) {
      return true;
    }
    const local = this.repoBackoff.get(repoKey);
    if (local) {
      if (local.until > now) return true;
    }
    return false;
  }

  private recordFailure(
    repoKey: string,
    kind: Exclude<PrFailureKind, "no_pr">,
    now: number,
  ): void {
    if (isGlobalFailureKind(kind)) {
      const failures = (this.globalBackoff?.failures ?? 0) + 1;
      const delay = Math.min(
        this.backoffMaxMs,
        this.backoffBaseMs * 2 ** (failures - 1),
      );
      this.globalBackoff = { failures, until: now + delay, kind };
      return;
    }
    const failures = (this.repoBackoff.get(repoKey)?.failures ?? 0) + 1;
    const delay = Math.min(
      this.backoffMaxMs,
      this.backoffBaseMs * 2 ** (failures - 1),
    );
    this.repoBackoff.set(repoKey, { failures, until: now + delay, kind });
  }

  private clearFailure(repoKey: string): void {
    this.globalBackoff = null;
    this.repoBackoff.delete(repoKey);
  }

  async get(
    root: string,
    context?: PrLocalContext,
  ): Promise<HostPrStatus | null> {
    const normalizedRoot = resolve(root);
    const local = context ?? (await this.resolveContext(normalizedRoot));
    const branch = local.branch?.trim() || null;
    const remote = local.remote?.trim() || null;
    const defaultBranch = local.defaultBranch?.trim() || null;

    // Local short-circuit: no remote, detached HEAD, or on the repository's default branch.
    if (!remote || !branch || (defaultBranch && branch === defaultBranch)) {
      return null;
    }

    const repoKey = prRepoKey(normalizedRoot);
    const key = prCacheKey(repoKey, branch);
    const now = this.now();

    const cached = this.cache.get(key);
    if (cached) {
      if (cached.expiresAt > now) {
        return cached.value;
      }
      this.cache.delete(key);
    }

    if (this.isBackedOff(repoKey, now)) {
      return null;
    }

    const pending = this.inFlight.get(key);
    if (pending) {
      return pending;
    }

    let probeResult: Promise<HostPrStatus | null>;
    try {
      probeResult = this.probe(normalizedRoot);
    } catch (error) {
      probeResult = Promise.reject(error);
    }

    let promise!: Promise<HostPrStatus | null>;
    promise = probeResult
      .then(
        (result) => {
          if (this.inFlight.get(key) === promise) {
            const completedAt = this.now();
            this.clearFailure(repoKey);
            if (this.cache.size >= this.maxEntries) {
              this.prune(completedAt);
            }
            this.cache.set(key, {
              value: result,
              expiresAt: completedAt + this.ttlMs,
            });
          }
          return result;
        },
        (error) => {
          if (this.inFlight.get(key) === promise) {
            const completedAt = this.now();
            const kind = classifyPrError(error);
            if (kind === "no_pr") {
              this.clearFailure(repoKey);
              if (this.cache.size >= this.maxEntries) {
                this.prune(completedAt);
              }
              this.cache.set(key, {
                value: null,
                expiresAt: completedAt + this.ttlMs,
              });
            } else {
              this.recordFailure(repoKey, kind, completedAt);
            }
          }
          return null;
        },
      )
      .finally(() => {
        if (this.inFlight.get(key) === promise) {
          this.inFlight.delete(key);
        }
      });

    this.inFlight.set(key, promise);
    return promise;
  }

  async getOpenPr(
    root: string,
    context?: PrLocalContext,
  ): Promise<HostOpenPr | null> {
    const pr = await this.get(root, context);
    if (!pr || pr.state !== "open") return null;
    return { number: pr.number, url: pr.url };
  }

  invalidate(root?: string): void {
    if (root === undefined) {
      this.cache.clear();
      this.inFlight.clear();
      this.repoBackoff.clear();
      this.globalBackoff = null;
      return;
    }
    const repoKey = prRepoKey(root);
    const prefix = `${repoKey}\0`;
    for (const key of this.cache.keys()) {
      if (key.startsWith(prefix)) {
        this.cache.delete(key);
      }
    }
    for (const key of this.inFlight.keys()) {
      if (key.startsWith(prefix)) {
        this.inFlight.delete(key);
      }
    }
    this.repoBackoff.delete(repoKey);
    // Explicit user actions (commit/sync/pr/pr_create) reset global backoff so fresh status is fetched immediately.
    this.globalBackoff = null;
  }
}

export const hostPrStatusCache = new PrStatusCache();

export function hostPrStatus(
  root: string,
  context?: PrLocalContext,
): Promise<HostPrStatus | null> {
  return hostPrStatusCache.get(root, context);
}

export function hostOpenPr(
  root: string,
  context?: PrLocalContext,
): Promise<HostOpenPr | null> {
  return hostPrStatusCache.getOpenPr(root, context);
}

export function invalidateHostPrCache(root?: string): void {
  hostPrStatusCache.invalidate(root);
}

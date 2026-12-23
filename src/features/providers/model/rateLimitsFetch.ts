import { invoke } from "@tauri-apps/api/core";
import { homeDir } from "../../../platform/tauri/fs";
import { t as tNow } from "../../../shared/i18n/i18n";
import {
  errorRateLimits,
  idleRateLimits,
  parseAntigravityUsage,
  parseClaudeOAuthUsage,
  parseCodexRateLimits,
  parseDevinUsage,
  parseOpencodeGoUsage,
  unavailableRateLimits,
  type AntigravityQuota,
  type DevinUsage,
  type ProviderRateLimits,
} from "./rateLimits";
import type { ProviderAccountIdentity } from "./providerAccountIdentity";
import {
  execChild,
  resolveClaudeBinary,
  inspectHarnessBinary,
  killChild,
  resolveCodexBinary,
  spawnChild,
  unwatchChild,
  watchChild,
} from "../../../integrations/harness/core/child";
import { asRecord } from "../../../integrations/harness/providers/codex/codexProtocol";
import { JsonRpcClient } from "../../../integrations/harness/core/jsonRpc";

const USAGE_CHILD_ID = "natsu-codex-usage";
const DISCOVERY_TIMEOUT_MS = 15_000;
const REQUEST_TIMEOUT_MS = 12_000;

type OpencodeGoUsageFetch = {
  status: "ok" | "error" | "unavailable" | string;
  httpStatus?: number | null;
  body?: string | null;
  error?: string | null;
};

/**
 * Fetch OpenCode Go 5h / weekly / monthly usage via the official API.
 * Runs through a Tauri command so the webview CORS policy does not apply.
 */
export async function fetchOpencodeGoRateLimits(): Promise<ProviderRateLimits> {
  let result: OpencodeGoUsageFetch;
  try {
    result = await invoke<OpencodeGoUsageFetch>("fetch_opencode_go_usage");
  } catch (error) {
    return errorRateLimits(
      "opencode",
      error instanceof Error
        ? error.message
        : tNow("providers.rateLimitsFetch.opencodeUsageUnavailable"),
    );
  }
  if (result.status === "ok" && result.body) {
    try {
      const parsed = parseOpencodeGoUsage(JSON.parse(result.body));
      if (parsed.session || parsed.weekly || parsed.monthly) return parsed;
    } catch {
      return errorRateLimits("opencode", tNow("providers.rateLimitsFetch.opencodeNotJson"));
    }
    // A 200 with no usable windows is malformed: report an error so the
    // footer retries instead of sticking in "unavailable" forever.
    return errorRateLimits("opencode", tNow("providers.rateLimitsFetch.opencodeUnexpected"));
  }
  if (result.status === "unavailable") {
    return unavailableRateLimits(
      "opencode",
      result.error?.trim() || tNow("providers.rateLimitsFetch.opencodeNotConnected"),
    );
  }
  return errorRateLimits(
    "opencode",
    result.error?.trim() || tNow("providers.rateLimitsFetch.opencodeUsageUnavailable"),
  );
}

type DevinUsageFetch = {
  status: "ok" | "error" | "unavailable" | string;
  httpStatus?: number | null;
  usage?: DevinUsage | null;
  error?: string | null;
};

let devinIdentity: ProviderAccountIdentity | null = null;

/** Identity from the latest Devin usage read; Devin caches none on disk. */
export function cachedDevinIdentity(): ProviderAccountIdentity | null {
  return devinIdentity;
}

/**
 * Devin's API server reports the plan's daily and weekly quota. The request
 * names the installed CLI's version, read from the binary rather than pinned.
 */
export async function fetchDevinRateLimits(): Promise<ProviderRateLimits> {
  let cliVersion: string | undefined;
  try {
    const inspected = await inspectHarnessBinary("devin");
    cliVersion = /\d+(?:\.\d+)+/.exec(inspected.version ?? "")?.[0];
  } catch {
    return unavailableRateLimits("devin", tNow("providers.rateLimitsFetch.devinCliNotFound"));
  }
  if (!cliVersion)
    return errorRateLimits("devin", tNow("providers.rateLimitsFetch.devinCliVersionUnknown"));
  let result: DevinUsageFetch;
  try {
    result = await invoke<DevinUsageFetch>("fetch_devin_usage", { cliVersion });
  } catch (error) {
    return errorRateLimits(
      "devin",
      error instanceof Error
        ? error.message
        : tNow("providers.rateLimitsFetch.devinUsageUnavailable"),
    );
  }
  if (result.status === "ok" && result.usage) {
    devinIdentity = {
      name: result.usage.name ?? null,
      email: result.usage.email ?? null,
      plan: result.usage.plan ?? null,
    };
    return parseDevinUsage(result.usage);
  }
  if (result.status === "unavailable") {
    devinIdentity = null;
    return unavailableRateLimits(
      "devin",
      result.error?.trim() || tNow("providers.rateLimitsFetch.devinNotSignedIn"),
    );
  }
  // A rejected key means that account is no longer signed in; a network
  // failure keeps the identity beside the last usage snapshot.
  if (result.httpStatus === 401 || result.httpStatus === 403) devinIdentity = null;
  return errorRateLimits(
    "devin",
    result.error?.trim() || tNow("providers.rateLimitsFetch.devinUsageUnavailable"),
  );
}

type AntigravityUsageFetch =
  | ({ status: "ok" } & AntigravityQuota)
  | { status: "cliUnavailable" | "signInRequired" | "timedOut" | "unavailable" | "error" };

/**
 * Antigravity's quota comes from the official CLI (`agy -p /usage`), so one
 * machine login covers it and there are no per-account probes.
 */
export async function fetchAntigravityRateLimits(): Promise<ProviderRateLimits> {
  let result: AntigravityUsageFetch;
  try {
    result = await invoke<AntigravityUsageFetch>("fetch_antigravity_usage");
  } catch (error) {
    return errorRateLimits(
      "antigravity",
      error instanceof Error ? error.message : tNow("providers.rateLimitsFetch.antigravityError"),
    );
  }
  switch (result.status) {
    case "ok":
      return parseAntigravityUsage(result);
    case "cliUnavailable":
    case "signInRequired":
      return unavailableRateLimits(
        "antigravity",
        tNow(
          result.status === "cliUnavailable"
            ? "providers.rateLimitsFetch.antigravityCliUnavailable"
            : "providers.rateLimitsFetch.antigravitySignInRequired",
        ),
      );
    case "timedOut":
      return errorRateLimits("antigravity", tNow("providers.rateLimitsFetch.antigravityTimedOut"));
    case "unavailable":
      return errorRateLimits(
        "antigravity",
        tNow("providers.rateLimitsFetch.antigravityUnavailable"),
      );
    default:
      return errorRateLimits("antigravity", tNow("providers.rateLimitsFetch.antigravityError"));
  }
}

export type CodexRateLimitResetOutcome =
  "reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed";

type ClaudeUsageFetch = {
  status: "ok" | "error" | "unavailable" | string;
  httpStatus?: number | null;
  body?: string | null;
  error?: string | null;
};

async function defaultClaudeAuthMethod(): Promise<
  "none" | "claude.ai" | NonNullable<ProviderRateLimits["claudeAuthMethod"]> | null
> {
  try {
    const { path } = await resolveClaudeBinary();
    const stdout = await execChild(path, ["auth", "status"], undefined, "claude");
    const status = asRecord(JSON.parse(stdout));
    if (status?.loggedIn === false) return "none";
    if (status?.loggedIn !== true) return null;
    switch (status.authMethod) {
      case "claude.ai":
      case "oauth_token":
      case "api_key":
      case "api_key_helper":
      case "third_party":
        return status.authMethod;
      default:
        return "external";
    }
  } catch {
    // Older CLIs may still have readable browser-login credentials.
    return null;
  }
}

export async function fetchClaudeRateLimits(accountId = "default"): Promise<ProviderRateLimits> {
  try {
    const method = accountId === "default" ? await defaultClaudeAuthMethod() : null;
    if (method === "none")
      return unavailableRateLimits("claude", tNow("providers.rateLimitsFetch.claudeNotSignedIn"));
    if (method && method !== "claude.ai") {
      return {
        ...idleRateLimits("claude"),
        status: "ok",
        updatedAt: Date.now(),
        claudeAuthMethod: method,
      };
    }
    const result = await invoke<ClaudeUsageFetch>("fetch_claude_usage", {
      accountId,
    });
    if (result.status === "ok" && result.body) {
      const parsed = parseClaudeOAuthUsage(result.body);
      if (parsed.session || parsed.weekly) return parsed;
      return {
        ...parsed,
        status: parsed.status === "ok" ? "ok" : parsed.status,
      };
    }
    if (result.status === "unavailable") {
      if (accountId === "default") {
        return errorRateLimits(
          "claude",
          method
            ? tNow("providers.rateLimitsFetch.claudeUsageUnavailable")
            : tNow("providers.claudeAuth.unknown"),
        );
      }
      return unavailableRateLimits(
        "claude",
        result.error?.trim() || tNow("providers.rateLimitsFetch.claudeNotSignedIn"),
      );
    }
    return errorRateLimits(
      "claude",
      result.error?.trim() || tNow("providers.rateLimitsFetch.claudeUsageUnavailable"),
    );
  } catch (error) {
    return errorRateLimits(
      "claude",
      error instanceof Error
        ? error.message
        : tNow("providers.rateLimitsFetch.claudeUsageUnavailable"),
    );
  }
}

export async function fetchCodexRateLimits(accountId = "default"): Promise<ProviderRateLimits> {
  let path: string;
  try {
    path = (await resolveCodexBinary()).path;
  } catch {
    return unavailableRateLimits("codex", tNow("providers.rateLimitsFetch.codexCliNotFound"));
  }

  const cwd = await homeDir();
  try {
    const result = await requestCodexAccount<unknown>(
      path,
      cwd,
      "account/rateLimits/read",
      {},
      accountId,
    );
    const parsed = parseCodexRateLimits(result);
    if (parsed.session || parsed.weekly || parsed.monthly || parsed.resetCredits) {
      return parsed;
    }
    const rec = asRecord(result);
    if (rec && !parsed.session && !parsed.weekly) {
      return unavailableRateLimits("codex", tNow("providers.rateLimitsFetch.codexNoUsageData"));
    }
    return parsed;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    if (/not signed in|chatgpt authentication required|not authenticated/i.test(message)) {
      return unavailableRateLimits("codex", tNow("providers.rateLimitsFetch.codexNotSignedIn"));
    }
    if (/ENOENT|not found|could not run/i.test(message)) {
      return unavailableRateLimits("codex", tNow("providers.rateLimitsFetch.codexCliNotFound"));
    }
    return errorRateLimits("codex", message);
  }
}

export async function consumeCodexRateLimitResetCredit(
  creditId?: string,
  accountId = "default",
): Promise<CodexRateLimitResetOutcome> {
  const path = (await resolveCodexBinary()).path;
  const cwd = await homeDir();
  const result = await requestCodexAccount<unknown>(
    path,
    cwd,
    "account/rateLimitResetCredit/consume",
    {
      idempotencyKey: crypto.randomUUID(),
      ...(creditId ? { creditId } : {}),
    },
    accountId,
  );
  const outcome = asRecord(result)?.outcome;
  if (
    outcome === "reset" ||
    outcome === "nothingToReset" ||
    outcome === "noCredit" ||
    outcome === "alreadyRedeemed"
  ) {
    return outcome;
  }
  throw new Error(tNow("providers.rateLimitsFetch.codexUnknownReset"));
}

// Every probe reuses USAGE_CHILD_ID and kills whatever holds it first, so
// probes for different accounts (footer, Settings, account picker) must not
// overlap or they terminate each other.
let codexUsageQueue: Promise<unknown> = Promise.resolve();

function requestCodexAccount<T>(
  path: string,
  cwd: string,
  method: string,
  params: unknown,
  accountId: string,
): Promise<T> {
  const run = codexUsageQueue.then(() =>
    runCodexAccountRequest<T>(path, cwd, method, params, accountId),
  );
  codexUsageQueue = run.catch(() => undefined);
  return run;
}

async function runCodexAccountRequest<T>(
  path: string,
  cwd: string,
  method: string,
  params: unknown,
  accountId: string,
): Promise<T> {
  const rpc = new JsonRpcClient(
    USAGE_CHILD_ID,
    {
      onRequest: (id) => {
        void rpc.respond(id, {}).catch(() => undefined);
      },
    },
    { includeJsonrpc: false, label: "codex-usage" },
  );

  const stop = async () => {
    rpc.close();
    unwatchChild(USAGE_CHILD_ID);
    await killChild(USAGE_CHILD_ID).catch(() => undefined);
  };

  await killChild(USAGE_CHILD_ID).catch(() => undefined);

  watchChild(
    USAGE_CHILD_ID,
    (line) => rpc.pushLine(line),
    () => rpc.close(new Error(tNow("providers.rateLimitsFetch.codexProbeExited"))),
  );

  try {
    await spawnChild(
      USAGE_CHILD_ID,
      path,
      ["app-server"],
      cwd,
      {
        provider: "codex",
        id: accountId,
      },
      "codex",
    );
    return await withTimeout(
      DISCOVERY_TIMEOUT_MS,
      async () => {
        await rpc.request(
          "initialize",
          {
            clientInfo: {
              name: "natsu",
              title: "Natsu",
              version: "0.1.0",
            },
            capabilities: { experimentalApi: true },
          },
          REQUEST_TIMEOUT_MS,
        );
        await rpc.notify("initialized", undefined);

        return rpc.request<T>(method, params, REQUEST_TIMEOUT_MS);
      },
      () => {
        void stop();
      },
    );
  } finally {
    await stop();
  }
}

async function withTimeout<T>(
  ms: number,
  work: () => Promise<T>,
  onTimeout: () => void,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pending = work();
  try {
    return await Promise.race([
      pending,
      new Promise<T>((_, reject) => {
        timer = setTimeout(() => {
          onTimeout();
          reject(new Error(tNow("providers.rateLimitsFetch.codexProbeTimedOut")));
        }, ms);
      }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
    void pending.catch(() => undefined);
  }
}

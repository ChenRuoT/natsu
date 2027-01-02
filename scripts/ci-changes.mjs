#!/usr/bin/env node
// Classifies changed file paths for GitHub Actions workflows (ci.yml, native.yml)
// so each job only runs when its inputs actually changed.

import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const CI_RULES = {
  host: [
    /^host\//,
    // The host's bootstrap tests read these scripts.
    /^crates\/natsu-core\/src\/remote\/remote_bootstrap\.(sh|ps1)$/,
    // host/tsconfig.json extends it.
    /^tsconfig\.json$/,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  host_lint: [
    /^host\//,
    /^tests\/mobile\//,
    /^lefthook\.yml$/,
    /^biome\.json$/,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  mobile: [
    /^mobile\//,
    /^tests\/mobile\//,
    // tests/mobile/watchFrames.test.ts imports the watch protocol from here.
    /^host\/shared\//,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  links: [
    /^crates\/mobile-link\//,
    /^crates\/natsu-host-link\//,
    /^vendor\/pulldown-cmark\//,
    /^Cargo\.(toml|lock)$/,
    /^\.config\/nextest\.toml$/,
    /^rust-toolchain\.toml$/,
    /^\.github\/actions\/setup-rust\//,
    /^\.github\/workflows\/ci\.yml$/,
  ],
};

const NATIVE_RULES = {
  scripts: [
    /^scripts\/[^/]*native[^/]*$/,
    /^scripts\/[^/]+\.mjs$/,
    /^scripts\/native-editor\//,
    /^scripts\/native-settings\//,
    /^scripts\/prepare-hooks\.mjs$/,
    /^biome\.json$/,
    /^tsconfig\.json$/,
    /^package(-lock)?\.json$/,
    /^crates\/natsu-gpui\/dependency_guard\.rs$/,
    /^vendor\/gpui-pre\/build\.rs$/,
    /^rust-toolchain\.toml$/,
    /^\.github\/actions\/setup-rust\//,
    /^\.github\/workflows\/native(-release)?\.yml$/,
  ],
  core: [
    /^crates\/natsu-core\//,
    /^vendor\/keyring\//,
    /^vendor\/pulldown-cmark\//,
    /^crates\/mobile-link\//,
    /^crates\/natsu-gpui\/Cargo\.(toml|lock)$/,
    /^\.config\/nextest\.toml$/,
    /^rust-toolchain\.toml$/,
    /^\.github\/actions\/setup-rust\//,
    /^\.github\/workflows\/native\.yml$/,
  ],
  gpui: [
    /^crates\/natsu-gpui\//,
    /^crates\/natsu-core\//,
    /^vendor\/keyring\//,
    /^vendor\/pulldown-cmark\//,
    /^crates\/mobile-link\//,
    /^vendor\/gpui-pre[^/]*\//,
    /^scripts\/normalize-vendor-mtime\.mjs$/,
    // The Windows icon and the macOS menu-bar image are compiled in.
    /^assets\/desktop\//,
    /^\.config\/nextest\.toml$/,
    /^rust-toolchain\.toml$/,
    /^\.github\/actions\/setup-rust\//,
    /^\.github\/workflows\/native\.yml$/,
  ],
  macos_icon: [
    /^assets\/desktop\/AppIcon\.icon\//,
    /^scripts\/compile-macos-icon\.sh$/,
  ],
  windows_release_cache: [
    /^crates\/natsu-gpui\/Cargo\.(toml|lock)$/,
    /^crates\/natsu-core\/Cargo\.toml$/,
    /^crates\/mobile-link\/Cargo\.toml$/,
    /^vendor\/gpui-pre[^/]*\//,
    /^vendor\/pulldown-cmark\//,
    /^scripts\/normalize-vendor-mtime\.mjs$/,
    // A toolchain bump changes the cache key.
    /^rust-toolchain\.toml$/,
    /^\.github\/actions\/setup-rust\//,
    /^\.github\/workflows\/native(-release)?\.yml$/,
  ],
};

function matchesAny(files, patterns) {
  return files.some((file) => patterns.some((re) => re.test(file)));
}

export function allEnabled(mode) {
  const keys = Object.keys(mode === "native" ? NATIVE_RULES : CI_RULES);
  return Object.fromEntries(keys.map((k) => [k, true]));
}

export function classifyChanges(mode, files, { event = "pull_request" } = {}) {
  if (mode !== "ci" && mode !== "native") {
    throw new Error(`Unknown mode: ${mode}`);
  }
  if (event === "workflow_dispatch") {
    return allEnabled(mode);
  }
  const rules = mode === "native" ? NATIVE_RULES : CI_RULES;
  const result = {};
  for (const [key, patterns] of Object.entries(rules)) {
    result[key] = matchesAny(files, patterns);
  }
  return result;
}

const API_TIMEOUT_MS = 15_000;
const MAX_LOGGED_FILES = 100;

function isZeroSha(sha) {
  return !sha || /^0+$/.test(sha);
}

function commitExists(sha, cwd) {
  if (isZeroSha(sha)) return false;
  try {
    execFileSync("git", ["cat-file", "-e", `${sha}^{commit}`], {
      cwd,
      stdio: "ignore",
    });
    return true;
  } catch {
    return false;
  }
}

function isAncestor(ancestor, descendant, cwd) {
  if (isZeroSha(ancestor) || isZeroSha(descendant)) return false;
  try {
    execFileSync("git", ["merge-base", "--is-ancestor", ancestor, descendant], {
      cwd,
      stdio: "ignore",
    });
    return true;
  } catch {
    return false;
  }
}

function mergeBase(first, second, cwd) {
  try {
    const out = execFileSync("git", ["merge-base", first, second], {
      cwd,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
    return out || null;
  } catch {
    return null;
  }
}

export async function fetchLastSuccessfulPushSha({
  repo,
  workflowFile,
  branch = "main",
  token,
  currentRunId,
  apiUrl = "https://api.github.com",
  fetchImpl = globalThis.fetch,
}) {
  if (typeof fetchImpl !== "function") {
    throw new Error("fetch is unavailable");
  }
  const baseUrl = apiUrl.replace(/\/+$/, "");
  const encodedWorkflow = encodeURIComponent(workflowFile);
  const query = new URLSearchParams({
    branch,
    event: "push",
    status: "completed",
    per_page: "50",
  });
  const url = `${baseUrl}/repos/${repo}/actions/workflows/${encodedWorkflow}/runs?${query.toString()}`;
  const response = await fetchImpl(url, {
    headers: {
      Accept: "application/vnd.github+json",
      Authorization: `Bearer ${token}`,
      "X-GitHub-Api-Version": "2022-11-28",
      "User-Agent": "natsu-ci-changes",
    },
    signal: AbortSignal.timeout(API_TIMEOUT_MS),
  });
  if (!response.ok) {
    throw new Error(`GitHub Actions API returned HTTP ${response.status}`);
  }
  const payload = await response.json();
  if (!payload || !Array.isArray(payload.workflow_runs)) {
    throw new Error("GitHub Actions API response missing workflow_runs array");
  }
  const excludedRunId = currentRunId ? String(currentRunId) : "";
  const match = payload.workflow_runs.find(
    (run) =>
      run &&
      run.status === "completed" &&
      run.conclusion === "success" &&
      String(run.id) !== excludedRunId &&
      typeof run.head_sha === "string" &&
      run.head_sha.length > 0,
  );
  return match ? match.head_sha : null;
}

async function resolvePushBase(env, head, { cwd, fetchImpl } = {}) {
  const pushBefore = env.PUSH_BEFORE || "";
  const hasWorkflowContext = Boolean(
    env.GH_TOKEN || env.GH_REPO || env.WORKFLOW_FILE,
  );

  if (!hasWorkflowContext) {
    if (!commitExists(pushBefore, cwd)) {
      return {
        fallbackReason: `base commit unavailable (${pushBefore || "empty"})`,
      };
    }
    return { base: pushBefore, widenedFrom: null };
  }

  if (!env.GH_TOKEN || !env.GH_REPO || !env.WORKFLOW_FILE) {
    return {
      fallbackReason:
        "incomplete workflow query context (requires GH_TOKEN, GH_REPO, WORKFLOW_FILE)",
    };
  }

  const branch = env.PUSH_BRANCH || env.GITHUB_REF_NAME || "main";
  let lastSuccessSha;
  try {
    lastSuccessSha = await fetchLastSuccessfulPushSha({
      repo: env.GH_REPO,
      workflowFile: env.WORKFLOW_FILE,
      branch,
      token: env.GH_TOKEN,
      currentRunId: env.CURRENT_RUN_ID,
      apiUrl: env.GITHUB_API_URL || "https://api.github.com",
      fetchImpl,
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return {
      fallbackReason: `failed to query last successful push run: ${message}`,
    };
  }

  if (!lastSuccessSha) {
    return {
      fallbackReason: `no prior successful push run found for ${env.WORKFLOW_FILE} on ${branch}`,
    };
  }

  if (!commitExists(lastSuccessSha, cwd)) {
    return {
      fallbackReason: `last successful run commit ${lastSuccessSha} not found locally`,
    };
  }

  if (!isAncestor(lastSuccessSha, head, cwd)) {
    return {
      fallbackReason: `last successful run commit ${lastSuccessSha} is not an ancestor of ${head}`,
    };
  }

  if (isZeroSha(pushBefore)) {
    return { base: lastSuccessSha, widenedFrom: null };
  }

  if (!commitExists(pushBefore, cwd) || !isAncestor(pushBefore, head, cwd)) {
    return {
      fallbackReason: `PUSH_BEFORE commit ${pushBefore} is not a valid ancestor of ${head}`,
    };
  }

  if (isAncestor(lastSuccessSha, pushBefore, cwd)) {
    return {
      base: lastSuccessSha,
      widenedFrom: lastSuccessSha === pushBefore ? null : pushBefore,
    };
  }

  if (isAncestor(pushBefore, lastSuccessSha, cwd)) {
    return { base: pushBefore, widenedFrom: null };
  }

  const commonBase = mergeBase(lastSuccessSha, pushBefore, cwd);
  if (!commonBase || !isAncestor(commonBase, head, cwd)) {
    return {
      fallbackReason: `could not determine common ancestor for ${lastSuccessSha} and ${pushBefore}`,
    };
  }
  return { base: commonBase, widenedFrom: pushBefore };
}

export async function detectFromGit(mode, env = process.env, options = {}) {
  const { cwd, fetchImpl } = options;
  const event = env.EVENT || "pull_request";
  if (event === "workflow_dispatch") {
    return { outputs: allEnabled(mode), reason: "workflow_dispatch" };
  }
  const head = env.HEAD || "HEAD";
  let base;
  let widenedFrom = null;

  if (event === "pull_request") {
    base = env.PR_BASE;
    if (!commitExists(base, cwd)) {
      return {
        outputs: allEnabled(mode),
        reason: `base commit unavailable (${base || "empty"})`,
      };
    }
  } else if (event === "push") {
    const resolved = await resolvePushBase(env, head, { cwd, fetchImpl });
    if (resolved.fallbackReason) {
      return {
        outputs: allEnabled(mode),
        reason: resolved.fallbackReason,
      };
    }
    base = resolved.base;
    widenedFrom = resolved.widenedFrom;
  } else {
    base = env.PUSH_BEFORE;
    if (!commitExists(base, cwd)) {
      return {
        outputs: allEnabled(mode),
        reason: `base commit unavailable (${base || "empty"})`,
      };
    }
  }

  const raw = execFileSync(
    "git",
    ["diff", "--name-only", "--no-renames", base, head],
    {
      cwd,
      encoding: "utf8",
    },
  );
  const files = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  return {
    outputs: classifyChanges(mode, files, { event }),
    files,
    base,
    head,
    widenedFrom,
  };
}

async function main() {
  const mode = process.argv[2];
  if (mode !== "ci" && mode !== "native") {
    console.error("Usage: node scripts/ci-changes.mjs <ci|native>");
    process.exit(2);
  }
  const { outputs, files, reason, base, head, widenedFrom } =
    await detectFromGit(mode, process.env);
  if (reason) {
    console.log(`Enabling all ${mode} checks: ${reason}`);
  } else {
    const widenedNote = widenedFrom ? ` (widened from ${widenedFrom})` : "";
    console.log(
      `Classified ${files.length} changed file(s) for ${mode} using baseline ${base}..${head}${widenedNote}:`,
    );
    for (const file of files.slice(0, MAX_LOGGED_FILES)) {
      console.log(`  file: ${file}`);
    }
    if (files.length > MAX_LOGGED_FILES) {
      console.log(`  ... and ${files.length - MAX_LOGGED_FILES} more file(s)`);
    }
  }
  const lines = Object.entries(outputs).map(([k, v]) => `${k}=${v}`);
  for (const line of lines) {
    console.log(`  ${line}`);
  }
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, `${lines.join("\n")}\n`, "utf8");
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}

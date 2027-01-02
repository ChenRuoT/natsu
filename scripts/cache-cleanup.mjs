#!/usr/bin/env node
// Plans and executes GitHub Actions cache cleanup for refs/heads/main,
// refs/pull/*/merge, refs/tags/*, and refs/heads/refs/tags/*. Keeps only active
// main cache families that are accessed within the idle TTL, pruning retired
// families, stale entries, superseded generations, closed PR caches, release
// tag caches, and residual setup-zig-tarball-* caches on non-main refs.

import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const MAIN_REF = "refs/heads/main";
export const PR_REF_RE = /^refs\/pull\/(\d+)\/merge$/;
// Only a re-run of the same tag could restore these (including workflow_dispatch
// runs on tags, which GitHub Actions scopes under refs/heads/refs/tags/*).
export const TAG_REF_RE = /^refs\/(?:heads\/refs\/)?tags\/.+$/;
// Leaked caches from retired tooling that should be pruned on any non-main ref.
export const RETIRED_NON_MAIN_KEY_PATTERNS = [/^setup-zig-tarball-.+$/];
export const MIN_AGE_MS = 30 * 60 * 1000;
export const SUPERSEDED_MIN_AGE_MS = 5 * 60 * 1000;
export const DEFAULT_MAX_IDLE_DAYS = 5;
export const MS_PER_DAY = 24 * 60 * 60 * 1000;
const MAX_BUFFER = 10 * 1024 * 1024;

export const PLATFORM_TOKEN_RE =
  /(?:^|[-_:])(linux|macos|windows|darwin|win32|ubuntu-[\d.]+|(?:x86_64|aarch64)-[a-z0-9-]+)(?:$|[-_:])/i;

// Active logical cache families saved on refs/heads/main by:
// - .github/workflows/ci.yml
// - .github/workflows/native.yml
// - .github/workflows/bench.yml
// - .github/workflows/host-packages.yml
// When adding a new cache key prefix on main, add its family pattern here in
// the same pull request so scheduled cleanup retains it.
export const ACTIVE_MAIN_FAMILY_PATTERNS = [
  /^v0-rust-links-.+$/,
  /^v0-rust-native-dev-v1-.+$/,
  /^v0-rust-native-bench-linux-v1(?:$|-.+)$/,
  /^v0-rust-native-release-x86_64-pc-windows-msvc(?:$|-.+)$/,
  /^v0-rust-host-link-.+$/,
  /^npm-(?:Linux|macOS|Windows)$/,
  /^npm-mobile-(?:Linux|macOS|Windows)$/,
  /^npm-scripts-(?:Linux|macOS|Windows)$/,
  /^host-runtime-v1-(?:Linux|macOS|Windows)-[A-Za-z0-9]+-(?:native|all)$/,
];

export function cacheFamily(key) {
  if (typeof key !== "string") return "";

  if (key.startsWith("v0-rust-")) {
    const twoHashes = key.match(/^(v0-rust-.+)-([0-9a-f]{8})-([0-9a-f]{8})$/);
    if (twoHashes) {
      const [, base, envHash] = twoHashes;
      return PLATFORM_TOKEN_RE.test(base) ? base : `${base}-${envHash}`;
    }
    const oneHash = key.match(/^(v0-rust-.+)-[0-9a-f]{8,}$/);
    if (oneHash) {
      return oneHash[1];
    }
    return key;
  }

  // Hash-suffixed caches: npm-<os>-<hash>, npm-mobile-<os>-<hash>,
  // host-runtime-v1-<os>-<arch>-<mode>-<hash>.
  const hashSuffixed = key.match(/^((?:npm|host-runtime)-.+)-[0-9a-f]{32,}$/i);
  if (hashSuffixed) {
    return hashSuffixed[1];
  }

  return key;
}

export function isActiveMainFamily(family) {
  return ACTIVE_MAIN_FAMILY_PATTERNS.some((pattern) => pattern.test(family));
}

export function isRetiredNonMainKey(key) {
  return (
    typeof key === "string" &&
    RETIRED_NON_MAIN_KEY_PATTERNS.some((pattern) => pattern.test(key))
  );
}

export function parseMaxIdleDays(raw) {
  if (raw === undefined || raw === null || String(raw).trim() === "") {
    return DEFAULT_MAX_IDLE_DAYS;
  }
  const value = Number(raw);
  if (!Number.isFinite(value) || value <= 0) {
    throw new Error(`Invalid MAX_IDLE_DAYS value: ${raw}`);
  }
  return value;
}

export function parseSupersededMinAgeMs(raw) {
  if (raw === undefined || raw === null || String(raw).trim() === "") {
    return SUPERSEDED_MIN_AGE_MS;
  }
  const value = Number(raw);
  if (!Number.isFinite(value) || value < 0) {
    throw new Error(`Invalid SUPERSEDED_MIN_AGE_MS value: ${raw}`);
  }
  return value;
}

function formatDuration(ms) {
  if (ms % 60_000 === 0) {
    const minutes = ms / 60_000;
    return `${minutes} minute${minutes === 1 ? "" : "s"}`;
  }
  if (ms % 1000 === 0) {
    return `${ms / 1000}s`;
  }
  return `${ms}ms`;
}

function sortCachesNewestFirst(a, b) {
  const timeDiff = Date.parse(b.created_at) - Date.parse(a.created_at);
  if (!Number.isNaN(timeDiff) && timeDiff !== 0) return timeDiff;
  return Number(b.id) - Number(a.id);
}

function lastActivityMs(entry) {
  const accessedMs = Date.parse(entry.last_accessed_at);
  if (!Number.isNaN(accessedMs)) return accessedMs;
  const createdMs = Date.parse(entry.created_at);
  if (!Number.isNaN(createdMs)) return createdMs;
  return Number.NaN;
}

export function planCacheCleanup(
  allCaches,
  openPrNumbers,
  {
    now = Date.now(),
    maxIdleDays = DEFAULT_MAX_IDLE_DAYS,
    minAgeMs = MIN_AGE_MS,
    supersededMinAgeMs = SUPERSEDED_MIN_AGE_MS,
  } = {},
) {
  const maxIdleMs = maxIdleDays * MS_PER_DAY;
  const mainCaches = [];
  const prCaches = [];
  const tagCaches = [];
  const otherRefRetiredCaches = [];
  let otherRefCaches = 0;

  for (const cache of allCaches) {
    const cacheRef = typeof cache.ref === "string" ? cache.ref : "";
    if (cacheRef === MAIN_REF) {
      mainCaches.push(cache);
      continue;
    }
    const prMatch = cacheRef.match(PR_REF_RE);
    if (prMatch) {
      prCaches.push({ prNumber: Number(prMatch[1]), cache });
      continue;
    }
    if (TAG_REF_RE.test(cacheRef)) {
      tagCaches.push(cache);
      continue;
    }
    otherRefCaches += 1;
    if (isRetiredNonMainKey(cache.key)) {
      otherRefRetiredCaches.push(cache);
    }
  }

  const groups = new Map();
  for (const cache of mainCaches) {
    const family = cacheFamily(cache.key);
    if (!groups.has(family)) {
      groups.set(family, []);
    }
    groups.get(family).push(cache);
  }

  const events = [];
  const toDelete = [];
  let retiredCandidates = 0;
  let staleCandidates = 0;
  let supersededCandidates = 0;
  let closedPrCandidates = 0;
  let tagCandidates = 0;
  let openPrKept = 0;
  let skippedRecent = 0;

  for (const [family, entries] of [...groups.entries()].sort(([a], [b]) =>
    a.localeCompare(b),
  )) {
    entries.sort(sortCachesNewestFirst);
    const scope = `family=${family}`;

    if (!isActiveMainFamily(family)) {
      for (const entry of entries) {
        const createdMs = Date.parse(entry.created_at);
        if (Number.isNaN(createdMs) || now - createdMs < minAgeMs) {
          skippedRecent += 1;
          events.push({
            action: "skip",
            scope,
            reason:
              "retired family, created within last 30 minutes or invalid created_at",
            entry,
          });
          continue;
        }
        retiredCandidates += 1;
        toDelete.push({ scope, reason: "retired", entry });
      }
      continue;
    }

    const [newest, ...older] = entries;
    const newestCreatedMs = Date.parse(newest.created_at);
    const newestActivityMs = lastActivityMs(newest);

    if (Number.isNaN(newestActivityMs)) {
      events.push({
        action: "keep",
        scope,
        reason: "active family, missing/invalid timestamps",
        entry: newest,
      });
    } else if (now - newestActivityMs > maxIdleMs) {
      if (
        now - newestActivityMs < minAgeMs ||
        (!Number.isNaN(newestCreatedMs) && now - newestCreatedMs < minAgeMs)
      ) {
        skippedRecent += 1;
        events.push({
          action: "skip",
          scope,
          reason: "stale family, created within last 30 minutes",
          entry: newest,
        });
      } else {
        staleCandidates += 1;
        toDelete.push({ scope, reason: "stale", entry: newest });
      }
    } else {
      events.push({
        action: "keep",
        scope,
        reason: "active family",
        entry: newest,
      });
    }

    for (const entry of older) {
      const createdMs = Date.parse(entry.created_at);
      if (Number.isNaN(createdMs) || now - createdMs < supersededMinAgeMs) {
        skippedRecent += 1;
        events.push({
          action: "skip",
          scope,
          reason: `superseded, created within last ${formatDuration(supersededMinAgeMs)} or invalid created_at`,
          entry,
        });
        continue;
      }
      supersededCandidates += 1;
      toDelete.push({ scope, reason: "superseded", entry });
    }
  }

  prCaches.sort((a, b) => {
    if (a.prNumber !== b.prNumber) return a.prNumber - b.prNumber;
    return sortCachesNewestFirst(a.cache, b.cache);
  });

  for (const { prNumber, cache } of prCaches) {
    const scope = `ref=${cache.ref}`;
    if (openPrNumbers.has(prNumber)) {
      if (isRetiredNonMainKey(cache.key)) {
        const createdMs = Date.parse(cache.created_at);
        if (Number.isNaN(createdMs) || now - createdMs < minAgeMs) {
          skippedRecent += 1;
          events.push({
            action: "skip",
            scope,
            reason:
              "retired cache key on open PR, created within last 30 minutes or invalid created_at",
            entry: cache,
          });
          continue;
        }
        retiredCandidates += 1;
        toDelete.push({ scope, reason: "retired", entry: cache });
        continue;
      }
      openPrKept += 1;
      events.push({
        action: "keep",
        scope,
        reason: `PR #${prNumber} is open`,
        entry: cache,
      });
      continue;
    }
    const createdMs = Date.parse(cache.created_at);
    if (Number.isNaN(createdMs) || now - createdMs < minAgeMs) {
      skippedRecent += 1;
      events.push({
        action: "skip",
        scope,
        reason: `PR #${prNumber} closed, created within last 30 minutes`,
        entry: cache,
      });
      continue;
    }
    closedPrCandidates += 1;
    toDelete.push({ scope, reason: "closed_pr", entry: cache });
  }

  tagCaches.sort(
    (a, b) =>
      String(a.ref).localeCompare(String(b.ref)) || sortCachesNewestFirst(a, b),
  );

  for (const cache of tagCaches) {
    const scope = `ref=${cache.ref}`;
    const createdMs = Date.parse(cache.created_at);
    if (Number.isNaN(createdMs) || now - createdMs < minAgeMs) {
      skippedRecent += 1;
      events.push({
        action: "skip",
        scope,
        reason: "tag cache, created within last 30 minutes",
        entry: cache,
      });
      continue;
    }
    tagCandidates += 1;
    toDelete.push({ scope, reason: "tag", entry: cache });
  }

  otherRefRetiredCaches.sort(
    (a, b) =>
      String(a.ref).localeCompare(String(b.ref)) || sortCachesNewestFirst(a, b),
  );

  for (const cache of otherRefRetiredCaches) {
    const scope = `ref=${cache.ref}`;
    const createdMs = Date.parse(cache.created_at);
    if (Number.isNaN(createdMs) || now - createdMs < minAgeMs) {
      skippedRecent += 1;
      events.push({
        action: "skip",
        scope,
        reason:
          "retired cache key, created within last 30 minutes or invalid created_at",
        entry: cache,
      });
      continue;
    }
    retiredCandidates += 1;
    toDelete.push({ scope, reason: "retired", entry: cache });
  }

  return {
    totalCaches: allCaches.length,
    mainCachesCount: mainCaches.length,
    mainGroupsCount: groups.size,
    prCachesCount: prCaches.length,
    tagCachesCount: tagCaches.length,
    openPrCount: openPrNumbers.size,
    otherRefCaches,
    maxIdleDays,
    events,
    toDelete,
    stats: {
      mainGroups: groups.size,
      retired: retiredCandidates,
      stale: staleCandidates,
      superseded: supersededCandidates,
      closedPr: closedPrCandidates,
      tag: tagCandidates,
      openPrKept,
      skippedRecent,
    },
  };
}

export function executeCleanup(
  plan,
  { dryRun = false, deleteCache, log = console.log } = {},
) {
  log(
    `Found ${plan.totalCaches} total cache(s): ${plan.mainCachesCount} on ${MAIN_REF} across ${plan.mainGroupsCount} logical family group(s), ${plan.prCachesCount} on PR merge refs (${plan.openPrCount} open PR(s)), ${plan.tagCachesCount} on tag refs, ${plan.otherRefCaches} on other refs (dry_run=${dryRun}, max_idle_days=${plan.maxIdleDays}).`,
  );

  for (const { action, scope, reason, entry } of plan.events) {
    const tag = action === "keep" ? "[keep]  " : "[skip]  ";
    log(
      `${tag} ${scope} id=${entry.id} key=${entry.key} created_at=${entry.created_at} last_accessed_at=${entry.last_accessed_at || "n/a"} size=${entry.size_in_bytes} (${reason})`,
    );
  }

  let deleted = 0;
  let skipped404 = 0;
  let reclaimedBytes = 0;
  const deletedByReason = {
    retired: 0,
    stale: 0,
    superseded: 0,
    closed_pr: 0,
    tag: 0,
  };

  for (const { scope, reason, entry } of plan.toDelete) {
    if (dryRun) {
      reclaimedBytes += Number(entry.size_in_bytes || 0);
      log(
        `[dry-run] would delete (${reason}) ${scope} id=${entry.id} key=${entry.key} created_at=${entry.created_at} last_accessed_at=${entry.last_accessed_at || "n/a"} size=${entry.size_in_bytes}`,
      );
      continue;
    }

    const status = deleteCache(entry);
    if (status === "deleted") {
      deleted += 1;
      deletedByReason[reason] += 1;
      reclaimedBytes += Number(entry.size_in_bytes || 0);
      log(
        `[delete] (${reason}) ${scope} id=${entry.id} key=${entry.key} created_at=${entry.created_at} last_accessed_at=${entry.last_accessed_at || "n/a"} size=${entry.size_in_bytes}`,
      );
    } else {
      skipped404 += 1;
      log(
        `[404]    (${reason}) ${scope} id=${entry.id} key=${entry.key} already gone; ignoring.`,
      );
    }
  }

  const mib = (reclaimedBytes / (1024 * 1024)).toFixed(1);
  const summary = `Summary: main_groups=${plan.stats.mainGroups}, retired_candidates=${plan.stats.retired}, stale_candidates=${plan.stats.stale}, superseded_candidates=${plan.stats.superseded}, closed_pr_candidates=${plan.stats.closedPr}, tag_candidates=${plan.stats.tag}, open_pr_kept=${plan.stats.openPrKept}, deleted=${deleted} (retired=${deletedByReason.retired}, stale=${deletedByReason.stale}, superseded=${deletedByReason.superseded}, closed_pr=${deletedByReason.closed_pr}, tag=${deletedByReason.tag}), skipped_recent=${plan.stats.skippedRecent}, ignored_404=${skipped404}, ${dryRun ? "would_reclaim" : "reclaimed"}=${mib} MiB.`;
  log(summary);

  return {
    deleted,
    deletedByReason,
    skipped404,
    reclaimedBytes,
    summary,
  };
}

function listAllCaches(repo) {
  const raw = execFileSync(
    "gh",
    [
      "api",
      "--paginate",
      `repos/${repo}/actions/caches?per_page=100`,
      "--jq",
      ".actions_caches[]",
    ],
    { encoding: "utf8", maxBuffer: MAX_BUFFER },
  );
  return raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

function listOpenPrNumbers(repo) {
  const raw = execFileSync(
    "gh",
    [
      "api",
      "--paginate",
      `repos/${repo}/pulls?state=open&per_page=100`,
      "--jq",
      ".[].number",
    ],
    { encoding: "utf8", maxBuffer: MAX_BUFFER },
  );
  const openPrs = new Set();
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const num = Number(trimmed);
    if (!Number.isInteger(num) || num <= 0) {
      throw new Error(
        `Unexpected pull request number from GitHub API: ${trimmed}`,
      );
    }
    openPrs.add(num);
  }
  return openPrs;
}

function deleteCacheViaGh(repo, cache) {
  try {
    execFileSync(
      "gh",
      ["api", "-X", "DELETE", `repos/${repo}/actions/caches/${cache.id}`],
      { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
    return "deleted";
  } catch (err) {
    const output = `${err.stdout || ""}\n${err.stderr || ""}\n${err.message || ""}`;
    if (/\b404\b/.test(output)) {
      return "not_found";
    }
    throw err;
  }
}

export function runCli(env = process.env) {
  const repo = env.GH_REPO;
  if (!repo) {
    throw new Error("GH_REPO environment variable is required");
  }
  const dryRun = String(env.DRY_RUN).toLowerCase() === "true";
  const maxIdleDays = parseMaxIdleDays(env.MAX_IDLE_DAYS);
  const supersededMinAgeMs = parseSupersededMinAgeMs(env.SUPERSEDED_MIN_AGE_MS);

  const allCaches = listAllCaches(repo);
  // Fetch open PRs before any deletion so API failures fail closed and never
  // delete open PR caches.
  const openPrNumbers = listOpenPrNumbers(repo);
  const plan = planCacheCleanup(allCaches, openPrNumbers, {
    now: Date.now(),
    maxIdleDays,
    supersededMinAgeMs,
  });

  return executeCleanup(plan, {
    dryRun,
    deleteCache: (cache) => deleteCacheViaGh(repo, cache),
  });
}

if (
  process.argv[1] &&
  resolve(fileURLToPath(import.meta.url)) === resolve(process.argv[1])
) {
  runCli();
}

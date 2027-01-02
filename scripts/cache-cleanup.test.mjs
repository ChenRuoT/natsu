import assert from "node:assert/strict";
import { test } from "node:test";
import {
  cacheFamily,
  DEFAULT_MAX_IDLE_DAYS,
  executeCleanup,
  isActiveMainFamily,
  MAIN_REF,
  MIN_AGE_MS,
  MS_PER_DAY,
  parseMaxIdleDays,
  parseSupersededMinAgeMs,
  planCacheCleanup,
  SUPERSEDED_MIN_AGE_MS,
} from "./cache-cleanup.mjs";

const NOW = Date.parse("2026-12-25T12:00:00Z");
const HASH64 = "a".repeat(64);
const HASH64_B = "b".repeat(64);

function isoAgo(ms) {
  return new Date(NOW - ms).toISOString();
}

function makeCache(overrides) {
  return {
    id: 1,
    ref: MAIN_REF,
    key: `npm-Linux-${HASH64}`,
    created_at: isoAgo(2 * MS_PER_DAY),
    last_accessed_at: isoAgo(1 * MS_PER_DAY),
    size_in_bytes: 100 * 1024 * 1024,
    ...overrides,
  };
}

test("cacheFamily groups active Rust, npm, and host-runtime keys and drops retired Playwright/container rules", () => {
  assert.equal(
    cacheFamily("v0-rust-links-a1b2c3d4-e5f6a7b8"),
    "v0-rust-links-a1b2c3d4",
  );
  assert.equal(
    cacheFamily("v0-rust-native-dev-v1-11223344-55667788"),
    "v0-rust-native-dev-v1-11223344",
  );
  // Distinct platform envHash stays in a separate logical family.
  assert.equal(
    cacheFamily("v0-rust-native-dev-v1-99887766-55667788"),
    "v0-rust-native-dev-v1-99887766",
  );
  assert.equal(
    cacheFamily("v0-rust-native-bench-linux-v1-bench-11223344-55667788"),
    "v0-rust-native-bench-linux-v1-bench",
  );
  assert.equal(
    cacheFamily("v0-rust-native-bench-linux-v1-bench-99887766-55667788"),
    "v0-rust-native-bench-linux-v1-bench",
  );
  assert.equal(
    cacheFamily("v0-rust-native-bench-linux-v1-11223344-55667788"),
    "v0-rust-native-bench-linux-v1",
  );
  assert.equal(
    cacheFamily(
      "v0-rust-native-release-x86_64-pc-windows-msvc-11223344-55667788",
    ),
    "v0-rust-native-release-x86_64-pc-windows-msvc",
  );
  // Changing the 8-char envHash (e.g. via VENDOR_GPUI_HASH) keeps the same family.
  assert.equal(
    cacheFamily(
      "v0-rust-native-release-x86_64-pc-windows-msvc-99887766-55667788",
    ),
    "v0-rust-native-release-x86_64-pc-windows-msvc",
  );
  assert.equal(
    cacheFamily(
      "v0-rust-host-link-x86_64-unknown-linux-musl-11223344-55667788",
    ),
    "v0-rust-host-link-x86_64-unknown-linux-musl",
  );
  assert.equal(cacheFamily(`npm-Linux-${HASH64}`), "npm-Linux");
  assert.equal(cacheFamily(`npm-mobile-Linux-${HASH64}`), "npm-mobile-Linux");
  assert.equal(cacheFamily(`npm-scripts-Linux-${HASH64}`), "npm-scripts-Linux");
  assert.equal(
    cacheFamily(`host-runtime-v1-Linux-X64-native-${HASH64}`),
    "host-runtime-v1-Linux-X64-native",
  );
  assert.equal(
    cacheFamily(`host-runtime-v1-Linux-X64-all-${HASH64}`),
    "host-runtime-v1-Linux-X64-all",
  );

  // Retired Playwright keys are no longer grouped by a dedicated branch.
  assert.equal(
    cacheFamily("playwright-Linux-chromium-1.63.0"),
    "playwright-Linux-chromium-1.63.0",
  );
  // Retired container tokens are no longer matched as platform tokens.
  assert.equal(
    cacheFamily("v0-rust-rpm-almalinux:10-11223344-55667788"),
    "v0-rust-rpm-almalinux:10-11223344",
  );
  assert.equal(
    cacheFamily(`npm-fedora:42-Linux-${HASH64}`),
    "npm-fedora:42-Linux",
  );
});

test("isActiveMainFamily allowlists only current workflow cache families", () => {
  for (const active of [
    "v0-rust-links-a1b2c3d4",
    "v0-rust-native-dev-v1-11223344",
    "v0-rust-native-bench-linux-v1-bench",
    "v0-rust-native-bench-linux-v1",
    "v0-rust-native-release-x86_64-pc-windows-msvc",
    "v0-rust-native-release-x86_64-pc-windows-msvc-11223344",
    "v0-rust-host-link-x86_64-unknown-linux-musl",
    "npm-Linux",
    "npm-macOS",
    "npm-Windows",
    "npm-mobile-Linux",
    "npm-scripts-Linux",
    "host-runtime-v1-Linux-X64-native",
    "host-runtime-v1-macOS-ARM64-native",
    "host-runtime-v1-Linux-X64-all",
  ]) {
    assert.equal(isActiveMainFamily(active), true, active);
  }

  for (const retired of [
    "v0-rust-check-a1b2c3d4",
    "v0-rust-tauri-linux-11223344",
    "v0-rust-native-core-v2-11223344",
    "v0-rust-native-desktop-macOS-v2",
    "v0-rust-native-desktop-Windows-v2",
    "v0-rust-native-desktop-linux",
    "playwright-Linux-chromium-1.63.0",
    "npm-fedora:42-Linux",
    "npm-almalinux:10-Linux",
    "node-cache-Linux-npm",
    "host-runtime-v1-Linux-X64-unknown",
  ]) {
    assert.equal(isActiveMainFamily(retired), false, retired);
  }
});

test("retains newest entry of active families and prunes older superseded generations", () => {
  const caches = [
    makeCache({
      id: 10,
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(1 * MS_PER_DAY),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 9,
      key: `npm-Linux-${HASH64_B}`,
      created_at: isoAgo(2 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * MS_PER_DAY),
    }),
    makeCache({
      id: 20,
      key: "v0-rust-native-dev-v1-11223344-aaaaaaaa",
      created_at: isoAgo(1 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 19,
      key: "v0-rust-native-dev-v1-11223344-bbbbbbbb",
      created_at: isoAgo(3 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 25,
      key: "v0-rust-native-bench-linux-v1-bench-99887766-aaaaaaaa",
      created_at: isoAgo(1 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 24,
      key: "v0-rust-native-bench-linux-v1-bench-11223344-bbbbbbbb",
      created_at: isoAgo(3 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 30,
      key: "v0-rust-native-release-x86_64-pc-windows-msvc-99887766-aaaaaaaa",
      created_at: isoAgo(1 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 29,
      key: "v0-rust-native-release-x86_64-pc-windows-msvc-11223344-aaaaaaaa",
      created_at: isoAgo(4 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(3 * 60 * 60 * 1000),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [
      { id: 9, reason: "superseded" },
      { id: 24, reason: "superseded" },
      { id: 19, reason: "superseded" },
      { id: 29, reason: "superseded" },
    ],
  );
  assert.equal(plan.stats.superseded, 4);
  assert.equal(plan.stats.retired, 0);
  assert.equal(plan.stats.stale, 0);
});

test("prunes all entries of retired Tauri, Playwright, container npm, and legacy native core/desktop families past MIN_AGE_MS", () => {
  const caches = [
    makeCache({
      id: 101,
      key: "v0-rust-check-a1b2c3d4-e5f6a7b8",
      created_at: isoAgo(2 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 102,
      key: "playwright-Linux-chromium-1.63.0",
      created_at: isoAgo(3 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 103,
      key: `npm-almalinux:10-Linux-${HASH64}`,
      created_at: isoAgo(4 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 104,
      key: "v0-rust-native-dev-v1-11223344-55667788",
      created_at: isoAgo(1 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 105,
      key: "v0-rust-native-core-v2-11223344-55667788",
      created_at: isoAgo(1 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 106,
      key: "v0-rust-native-desktop-linux-11223344-55667788",
      created_at: isoAgo(1 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [
      { id: 103, reason: "retired" },
      { id: 102, reason: "retired" },
      { id: 101, reason: "retired" },
      { id: 105, reason: "retired" },
      { id: 106, reason: "retired" },
    ],
  );
  assert.equal(plan.stats.retired, 5);
  assert.equal(plan.stats.stale, 0);
  assert.equal(plan.stats.superseded, 0);
});

test("prunes stale newest entries of active families using last_accessed_at with created_at fallback", () => {
  const caches = [
    // Idle for 6 days via last_accessed_at -> stale.
    makeCache({
      id: 201,
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(10 * MS_PER_DAY),
      last_accessed_at: isoAgo(6 * MS_PER_DAY),
    }),
    // Missing last_accessed_at, created 7 days ago -> fallback to created_at -> stale.
    makeCache({
      id: 202,
      key: `npm-macOS-${HASH64}`,
      created_at: isoAgo(7 * MS_PER_DAY),
      last_accessed_at: undefined,
    }),
    // Unparseable last_accessed_at, created 2 days ago -> fallback to created_at -> keep.
    makeCache({
      id: 203,
      key: `npm-Windows-${HASH64}`,
      created_at: isoAgo(2 * MS_PER_DAY),
      last_accessed_at: "not-a-timestamp",
    }),
    // Both timestamps invalid -> fail closed and keep.
    makeCache({
      id: 204,
      key: `npm-mobile-Linux-${HASH64}`,
      created_at: "bad-date",
      last_accessed_at: "",
    }),
    // Accessed 4 days ago (within 5-day default) even though created 20 days ago -> keep.
    makeCache({
      id: 205,
      key: "v0-rust-links-a1b2c3d4-e5f6a7b8",
      created_at: isoAgo(20 * MS_PER_DAY),
      last_accessed_at: isoAgo(4 * MS_PER_DAY),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [
      { id: 201, reason: "stale" },
      { id: 202, reason: "stale" },
    ],
  );
  assert.equal(plan.stats.stale, 2);

  // With maxIdleDays=3, id=205 (4 days idle) also becomes stale.
  const stricterPlan = planCacheCleanup(caches, new Set(), {
    now: NOW,
    maxIdleDays: 3,
  });
  assert.deepEqual(
    stricterPlan.toDelete.map((item) => ({
      id: item.entry.id,
      reason: item.reason,
    })),
    [
      { id: 201, reason: "stale" },
      { id: 202, reason: "stale" },
      { id: 205, reason: "stale" },
    ],
  );
});

test("enforces 30-minute MIN_AGE_MS for retired, stale, closed PR, and tag caches while using shorter SUPERSEDED_MIN_AGE_MS for superseded entries", () => {
  assert.equal(MIN_AGE_MS, 30 * 60 * 1000);
  assert.equal(SUPERSEDED_MIN_AGE_MS, 5 * 60 * 1000);

  const caches = [
    // Brand-new unlisted family from an in-flight workflow run -> skip (30m guard).
    makeCache({
      id: 301,
      key: "v0-rust-new-job-11223344-55667788",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(5 * 60 * 1000),
    }),
    // Active family: newest (1m ago) kept; 3m-old superseded skipped (< 5m);
    // 20m-old superseded pruned (>= 5m, even though < 30m MIN_AGE_MS).
    makeCache({
      id: 302,
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(1 * 60 * 1000),
      last_accessed_at: isoAgo(1 * 60 * 1000),
    }),
    makeCache({
      id: 303,
      key: `npm-Linux-${HASH64_B}`,
      created_at: isoAgo(3 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 1000),
    }),
    makeCache({
      id: 305,
      key: `npm-Linux-${"c".repeat(64)}`,
      created_at: isoAgo(20 * 60 * 1000),
      last_accessed_at: isoAgo(15 * 60 * 1000),
    }),
    // Closed PR cache created 10 minutes ago -> skip (30m guard).
    makeCache({
      id: 304,
      ref: "refs/pull/42/merge",
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
    // Tag cache created 10 minutes ago -> skip (30m guard).
    makeCache({
      id: 306,
      ref: "refs/tags/native-v0.3.0",
      key: "v0-rust-native-release-x86_64-pc-windows-msvc-11223344-55667788",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [{ id: 305, reason: "superseded" }],
  );
  assert.equal(plan.stats.superseded, 1);
  assert.equal(plan.stats.skippedRecent, 4);

  // Custom supersededMinAgeMs=0 prunes both superseded entries while still
  // keeping retired, closed_pr, and tag entries protected by 30m MIN_AGE_MS.
  const immediatePlan = planCacheCleanup(caches, new Set(), {
    now: NOW,
    supersededMinAgeMs: 0,
  });
  assert.deepEqual(
    immediatePlan.toDelete.map((item) => ({
      id: item.entry.id,
      reason: item.reason,
    })),
    [
      { id: 303, reason: "superseded" },
      { id: 305, reason: "superseded" },
    ],
  );
  assert.equal(immediatePlan.stats.skippedRecent, 3);
});

test("fails closed on invalid created_at for superseded entries and keeps stale 30-minute MIN_AGE_MS guard", () => {
  const caches = [
    makeCache({
      id: 312,
      key: `npm-macOS-${HASH64}`,
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
    makeCache({
      id: 311,
      key: `npm-macOS-${HASH64_B}`,
      created_at: "invalid-timestamp",
      last_accessed_at: isoAgo(2 * MS_PER_DAY),
    }),
    // Stale active family (last_accessed_at older than maxIdleDays=1) but
    // created 10m ago -> still skipped by 30m MIN_AGE_MS.
    makeCache({
      id: 313,
      key: `npm-Windows-${HASH64}`,
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(2 * MS_PER_DAY),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });
  assert.equal(plan.toDelete.length, 0);
  assert.equal(plan.stats.skippedRecent, 1);

  const stalePlan = planCacheCleanup(caches, new Set(), {
    now: NOW,
    maxIdleDays: 1,
  });
  assert.equal(stalePlan.toDelete.length, 0);
  assert.equal(stalePlan.stats.skippedRecent, 2);
});

test("preserves open PR caches and prunes closed PR and tag caches past MIN_AGE_MS", () => {
  const caches = [
    makeCache({
      id: 401,
      ref: "refs/pull/10/merge",
      key: "v0-rust-native-desktop-linux-11223344-55667788",
      created_at: isoAgo(10 * MS_PER_DAY),
      last_accessed_at: isoAgo(10 * MS_PER_DAY),
    }),
    makeCache({
      id: 402,
      ref: "refs/pull/11/merge",
      key: "v0-rust-native-desktop-linux-11223344-55667788",
      created_at: isoAgo(2 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    makeCache({
      id: 403,
      ref: "refs/tags/native-v0.1.0",
      key: "v0-rust-native-release-x86_64-unknown-linux-gnu-11223344-55667788",
      created_at: isoAgo(10 * MS_PER_DAY),
      last_accessed_at: isoAgo(10 * MS_PER_DAY),
    }),
    // A release that may still be running -> skip.
    makeCache({
      id: 404,
      ref: "refs/tags/native-v0.2.0",
      key: "v0-rust-native-release-x86_64-pc-windows-msvc-11223344-55667788",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
    // Dispatched release tag cache past MIN_AGE_MS -> prune.
    makeCache({
      id: 406,
      ref: "refs/heads/refs/tags/native-v0.1.0-beta.7",
      key: "setup-zig-tarball-zig-linux-x86_64-0.13.0",
      created_at: isoAgo(2 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    // Dispatched release tag cache within MIN_AGE_MS -> skip.
    makeCache({
      id: 407,
      ref: "refs/heads/refs/tags/native-v0.1.0-beta.8",
      key: "v0-rust-native-release-x86_64-pc-windows-msvc-11223344-55667788",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
    makeCache({
      id: 405,
      ref: "refs/heads/feature",
      key: "v0-rust-native-desktop-linux-11223344-55667788",
      created_at: isoAgo(10 * MS_PER_DAY),
      last_accessed_at: isoAgo(10 * MS_PER_DAY),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set([10]), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [
      { id: 402, reason: "closed_pr" },
      { id: 406, reason: "tag" },
      { id: 403, reason: "tag" },
    ],
  );
  assert.equal(plan.tagCachesCount, 4);
  assert.equal(plan.stats.tag, 2);
  assert.equal(plan.stats.skippedRecent, 2);
  assert.equal(plan.stats.openPrKept, 1);
  assert.equal(plan.stats.closedPr, 1);
  assert.equal(plan.otherRefCaches, 1);
});

test("prunes residual setup-zig-tarball-* caches on non-main refs past MIN_AGE_MS while skipping recent ones", () => {
  const caches = [
    // Normal cache on open PR -> keep.
    makeCache({
      id: 451,
      ref: "refs/pull/349/merge",
      key: "v0-rust-host-link-x86_64-unknown-linux-musl-11223344-55667788",
      created_at: isoAgo(2 * MS_PER_DAY),
      last_accessed_at: isoAgo(2 * MS_PER_DAY),
    }),
    // Residual setup-zig-tarball-* on open PR past MIN_AGE_MS -> prune.
    makeCache({
      id: 452,
      ref: "refs/pull/349/merge",
      key: "setup-zig-tarball-zig-linux-x86_64-0.13.0",
      created_at: isoAgo(2 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    // Residual setup-zig-tarball-* on open PR within MIN_AGE_MS -> skip.
    makeCache({
      id: 453,
      ref: "refs/pull/351/merge",
      key: "setup-zig-tarball-zig-linux-x86_64-0.13.0",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
    // Residual setup-zig-tarball-* on other non-main ref past MIN_AGE_MS -> prune.
    makeCache({
      id: 454,
      ref: "refs/heads/feature",
      key: "setup-zig-tarball-zig-linux-x86_64-0.13.0",
      created_at: isoAgo(2 * 60 * 60 * 1000),
      last_accessed_at: isoAgo(2 * 60 * 60 * 1000),
    }),
    // Residual setup-zig-tarball-* on other non-main ref within MIN_AGE_MS -> skip.
    makeCache({
      id: 455,
      ref: "refs/heads/feature",
      key: "setup-zig-tarball-zig-linux-x86_64-0.13.0",
      created_at: isoAgo(10 * 60 * 1000),
      last_accessed_at: isoAgo(10 * 60 * 1000),
    }),
  ];

  const plan = planCacheCleanup(caches, new Set([349, 351]), { now: NOW });
  assert.deepEqual(
    plan.toDelete.map((item) => ({ id: item.entry.id, reason: item.reason })),
    [
      { id: 452, reason: "retired" },
      { id: 454, reason: "retired" },
    ],
  );
  assert.equal(plan.stats.retired, 2);
  assert.equal(plan.stats.openPrKept, 1);
  assert.equal(plan.stats.skippedRecent, 2);
  assert.equal(plan.otherRefCaches, 2);
});

test("executeCleanup respects dryRun and logs separate category counts in summary", () => {
  const caches = [
    makeCache({
      id: 501,
      key: "playwright-Linux-chromium-1.63.0",
      size_in_bytes: 10 * 1024 * 1024,
    }),
    makeCache({
      id: 502,
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(10 * MS_PER_DAY),
      last_accessed_at: isoAgo(8 * MS_PER_DAY),
      size_in_bytes: 20 * 1024 * 1024,
    }),
    makeCache({
      id: 503,
      key: `npm-macOS-${HASH64}`,
      created_at: isoAgo(1 * MS_PER_DAY),
      last_accessed_at: isoAgo(1 * 60 * 60 * 1000),
      size_in_bytes: 5 * 1024 * 1024,
    }),
    makeCache({
      id: 504,
      key: `npm-macOS-${HASH64_B}`,
      created_at: isoAgo(2 * MS_PER_DAY),
      last_accessed_at: isoAgo(2 * MS_PER_DAY),
      size_in_bytes: 30 * 1024 * 1024,
    }),
    makeCache({
      id: 505,
      ref: "refs/pull/99/merge",
      key: `npm-Linux-${HASH64}`,
      created_at: isoAgo(1 * MS_PER_DAY),
      size_in_bytes: 40 * 1024 * 1024,
    }),
  ];

  const plan = planCacheCleanup(caches, new Set(), { now: NOW });

  // Dry run must not invoke deleteCache.
  const dryRunLogs = [];
  let deleteCalls = 0;
  const dryResult = executeCleanup(plan, {
    dryRun: true,
    deleteCache: () => {
      deleteCalls += 1;
      return "deleted";
    },
    log: (line) => dryRunLogs.push(line),
  });
  assert.equal(deleteCalls, 0);
  assert.equal(dryResult.deleted, 0);
  assert.equal(dryResult.reclaimedBytes, 100 * 1024 * 1024);
  assert.match(dryResult.summary, /retired_candidates=1/);
  assert.match(dryResult.summary, /stale_candidates=1/);
  assert.match(dryResult.summary, /superseded_candidates=1/);
  assert.match(dryResult.summary, /closed_pr_candidates=1/);
  assert.match(dryResult.summary, /would_reclaim=100\.0 MiB/);

  // Live run deletes all four categories and reports per-category deleted counts.
  const deletedIds = [];
  const liveResult = executeCleanup(plan, {
    dryRun: false,
    deleteCache: (entry) => {
      deletedIds.push(entry.id);
      return "deleted";
    },
    log: () => {},
  });
  assert.equal(liveResult.deleted, 4);
  assert.deepEqual(liveResult.deletedByReason, {
    retired: 1,
    stale: 1,
    superseded: 1,
    closed_pr: 1,
    tag: 0,
  });
  assert.deepEqual(
    deletedIds.sort((a, b) => a - b),
    [501, 502, 504, 505],
  );
  assert.match(
    liveResult.summary,
    /deleted=4 \(retired=1, stale=1, superseded=1, closed_pr=1, tag=0\)/,
  );
  assert.match(liveResult.summary, /reclaimed=100\.0 MiB/);
});

test("parseMaxIdleDays defaults to 5 and rejects non-positive or invalid values", () => {
  assert.equal(parseMaxIdleDays(undefined), DEFAULT_MAX_IDLE_DAYS);
  assert.equal(parseMaxIdleDays(""), DEFAULT_MAX_IDLE_DAYS);
  assert.equal(parseMaxIdleDays("7"), 7);
  assert.equal(parseMaxIdleDays(10), 10);
  assert.throws(() => parseMaxIdleDays("0"));
  assert.throws(() => parseMaxIdleDays("-3"));
  assert.throws(() => parseMaxIdleDays("abc"));
});

test("parseSupersededMinAgeMs defaults to 5 minutes, allows 0, and rejects negative or invalid values", () => {
  assert.equal(parseSupersededMinAgeMs(undefined), SUPERSEDED_MIN_AGE_MS);
  assert.equal(parseSupersededMinAgeMs(null), SUPERSEDED_MIN_AGE_MS);
  assert.equal(parseSupersededMinAgeMs(""), SUPERSEDED_MIN_AGE_MS);
  assert.equal(parseSupersededMinAgeMs("   "), SUPERSEDED_MIN_AGE_MS);
  assert.equal(parseSupersededMinAgeMs("0"), 0);
  assert.equal(parseSupersededMinAgeMs(0), 0);
  assert.equal(parseSupersededMinAgeMs("60000"), 60_000);
  assert.equal(parseSupersededMinAgeMs(120_000), 120_000);
  assert.throws(() => parseSupersededMinAgeMs("-1"));
  assert.throws(() => parseSupersededMinAgeMs(-1000));
  assert.throws(() => parseSupersededMinAgeMs("abc"));
  assert.throws(() => parseSupersededMinAgeMs("Infinity"));
});

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  deriveDeterministicTimestamp,
  normalizeVendorMtime,
  parseCliArgs,
  TIMESTAMP_MAX_SECONDS,
  TIMESTAMP_MIN_SECONDS,
} from "./normalize-vendor-mtime.mjs";

const SCRIPT_PATH = resolve(
  fileURLToPath(new URL("./normalize-vendor-mtime.mjs", import.meta.url)),
);

const HASH_A =
  "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const HASH_B =
  "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

function withTempWorkspace(fn) {
  const dir = mkdtempSync(join(tmpdir(), "natsu-vendor-mtime-"));
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function writeFixtureFile(filePath, content, mtimeSeconds) {
  writeFileSync(filePath, content, "utf8");
  if (mtimeSeconds !== undefined) {
    utimesSync(filePath, mtimeSeconds, mtimeSeconds);
  }
}

test("deriveDeterministicTimestamp maps hex hashes into [2020, 2025] integer seconds", () => {
  const tsA = deriveDeterministicTimestamp(HASH_A);
  const tsAUpper = deriveDeterministicTimestamp(HASH_A.toUpperCase());
  const tsB = deriveDeterministicTimestamp(HASH_B);

  assert.equal(Number.isInteger(tsA), true);
  assert.ok(tsA >= TIMESTAMP_MIN_SECONDS && tsA <= TIMESTAMP_MAX_SECONDS);
  assert.equal(tsA, tsAUpper);
  assert.ok(tsB >= TIMESTAMP_MIN_SECONDS && tsB <= TIMESTAMP_MAX_SECONDS);
  assert.notEqual(tsA, tsB);
});

test("deriveDeterministicTimestamp rejects missing, short, or non-hex values", () => {
  for (const invalid of [undefined, null, "", "   ", "abc123", "zzzzzzzz"]) {
    assert.throws(
      () => deriveDeterministicTimestamp(invalid),
      /VENDOR_GPUI_HASH/,
    );
  }
});

test("normalizeVendorMtime updates only vendor/gpui-pre* files and preserves workspace timestamps", () => {
  withTempWorkspace((root) => {
    const gpuiSrc = join(root, "vendor", "gpui-pre", "src");
    const gpuiMac = join(root, "vendor", "gpui-pre-macos", "src");
    const otherVendor = join(root, "vendor", "other-crate", "src");
    const workspaceSrc = join(root, "crates", "natsu-gpui", "src");
    const coreSrc = join(root, "crates", "natsu-core", "src");

    for (const dir of [gpuiSrc, gpuiMac, otherVendor, workspaceSrc, coreSrc]) {
      mkdirSync(dir, { recursive: true });
    }

    const gpuiFile = join(gpuiSrc, "lib.rs");
    const macFile = join(gpuiMac, "platform.rs");
    const otherFile = join(otherVendor, "lib.rs");
    const workspaceFile = join(workspaceSrc, "main.rs");
    const coreFile = join(coreSrc, "lib.rs");

    const untouchedMtime = Math.floor(
      Date.parse("2026-06-15T12:00:00Z") / 1000,
    );
    writeFixtureFile(gpuiFile, "pub fn a() {}\n");
    writeFixtureFile(macFile, "pub fn b() {}\n");
    writeFixtureFile(otherFile, "pub fn c() {}\n", untouchedMtime);
    writeFixtureFile(workspaceFile, "fn main() {}\n", untouchedMtime);
    writeFixtureFile(coreFile, "pub fn d() {}\n", untouchedMtime);

    const first = normalizeVendorMtime({ rootDir: root, hash: HASH_A });
    assert.equal(first.mode, "normalize");
    assert.equal(first.filesUpdated, 2);
    assert.equal(first.directories.length, 2);

    const expectedMs = first.epochSeconds * 1000;
    assert.equal(statSync(gpuiFile).mtimeMs, expectedMs);
    assert.equal(statSync(macFile).mtimeMs, expectedMs);

    // Non-gpui-pre vendor and workspace crates must remain untouched.
    assert.equal(statSync(otherFile).mtimeMs, untouchedMtime * 1000);
    assert.equal(statSync(workspaceFile).mtimeMs, untouchedMtime * 1000);
    assert.equal(statSync(coreFile).mtimeMs, untouchedMtime * 1000);

    // Simulating a fresh checkout resets mtimes; re-running with the same hash
    // restores the exact deterministic timestamp.
    const freshCheckout = Math.floor(Date.parse("2026-12-28T00:00:00Z") / 1000);
    utimesSync(gpuiFile, freshCheckout, freshCheckout);
    utimesSync(macFile, freshCheckout, freshCheckout);

    const repeated = normalizeVendorMtime({ rootDir: root, hash: HASH_A });
    assert.equal(repeated.epochSeconds, first.epochSeconds);
    assert.equal(statSync(gpuiFile).mtimeMs, expectedMs);
    assert.equal(statSync(macFile).mtimeMs, expectedMs);

    // A changed hash produces a different deterministic timestamp.
    const updated = normalizeVendorMtime({ rootDir: root, hash: HASH_B });
    assert.notEqual(updated.epochSeconds, first.epochSeconds);
    assert.equal(statSync(gpuiFile).mtimeMs, updated.epochSeconds * 1000);
    assert.equal(statSync(macFile).mtimeMs, updated.epochSeconds * 1000);
  });
});

test("normalizeVendorMtime skips symlinks without modifying targets outside vendor/gpui-pre*", () => {
  withTempWorkspace((root) => {
    const gpuiDir = join(root, "vendor", "gpui-pre");
    const outsideDir = join(root, "crates", "natsu-gpui");
    mkdirSync(gpuiDir, { recursive: true });
    mkdirSync(outsideDir, { recursive: true });

    const gpuiFile = join(gpuiDir, "Cargo.toml");
    const outsideFile = join(outsideDir, "Cargo.toml");
    const outsideMtime = Math.floor(Date.parse("2026-07-01T00:00:00Z") / 1000);
    writeFixtureFile(gpuiFile, '[package]\nname = "gpui-pre"\n');
    writeFixtureFile(
      outsideFile,
      '[package]\nname = "natsu-gpui"\n',
      outsideMtime,
    );

    let symlinkCreated = false;
    try {
      symlinkSync(outsideFile, join(gpuiDir, "linked.toml"));
      symlinkCreated = true;
    } catch (err) {
      if (err?.code !== "EPERM" && err?.code !== "EACCES") {
        throw err;
      }
    }

    const result = normalizeVendorMtime({ rootDir: root, hash: HASH_A });
    assert.equal(result.filesUpdated, 1);
    if (symlinkCreated) {
      assert.equal(statSync(outsideFile).mtimeMs, outsideMtime * 1000);
    }
  });
});

test("normalizeVendorMtime throws clear errors when vendor paths or files are missing", () => {
  withTempWorkspace((root) => {
    assert.throws(
      () => normalizeVendorMtime({ rootDir: root, hash: HASH_A }),
      /Vendor directory not found/,
    );

    mkdirSync(join(root, "vendor", "other"), { recursive: true });
    assert.throws(
      () => normalizeVendorMtime({ rootDir: root, hash: HASH_A }),
      /No vendor\/gpui-pre\* directories found/,
    );

    mkdirSync(join(root, "vendor", "gpui-pre"), { recursive: true });
    assert.throws(
      () => normalizeVendorMtime({ rootDir: root, hash: HASH_A }),
      /No files found under vendor\/gpui-pre\*/,
    );
  });
});

test("normalizeVendorMtime touch mode sets vendor/gpui-pre* mtimes to current time without touching other files", () => {
  withTempWorkspace((root) => {
    const gpuiSrc = join(root, "vendor", "gpui-pre", "src");
    const otherVendor = join(root, "vendor", "other-crate", "src");
    const workspaceSrc = join(root, "crates", "natsu-gpui", "src");
    for (const dir of [gpuiSrc, otherVendor, workspaceSrc]) {
      mkdirSync(dir, { recursive: true });
    }

    const gpuiFile = join(gpuiSrc, "lib.rs");
    const otherFile = join(otherVendor, "lib.rs");
    const workspaceFile = join(workspaceSrc, "main.rs");

    const historicalMtime = deriveDeterministicTimestamp(HASH_A);
    const untouchedMtime = Math.floor(
      Date.parse("2026-06-15T12:00:00Z") / 1000,
    );
    writeFixtureFile(gpuiFile, "pub fn a() {}\n", historicalMtime);
    writeFixtureFile(otherFile, "pub fn c() {}\n", untouchedMtime);
    writeFixtureFile(workspaceFile, "fn main() {}\n", untouchedMtime);

    // Touch mode does not require a hash and advances mtimes to current time.
    const beforeSec = Math.floor(Date.now() / 1000);
    const result = normalizeVendorMtime({
      rootDir: root,
      hash: undefined,
      mode: "touch",
    });
    const afterSec = Math.ceil(Date.now() / 1000);

    assert.equal(result.mode, "touch");
    assert.equal(result.filesUpdated, 1);
    assert.ok(result.epochSeconds >= beforeSec);
    assert.ok(result.epochSeconds <= afterSec);
    assert.ok(result.epochSeconds > TIMESTAMP_MAX_SECONDS);
    assert.equal(statSync(gpuiFile).mtimeMs, result.epochSeconds * 1000);

    // Non-gpui-pre vendor and workspace crates must remain untouched.
    assert.equal(statSync(otherFile).mtimeMs, untouchedMtime * 1000);
    assert.equal(statSync(workspaceFile).mtimeMs, untouchedMtime * 1000);

    // Explicit nowSeconds works for deterministic cache-miss/fallback verification.
    const fallbackNow = Math.floor(Date.parse("2026-12-28T18:00:00Z") / 1000);
    const staleArtifactMtime = Math.floor(
      Date.parse("2026-12-27T12:00:00Z") / 1000,
    );
    const explicit = normalizeVendorMtime({
      rootDir: root,
      mode: "touch",
      nowSeconds: fallbackNow,
    });
    assert.equal(explicit.epochSeconds, fallbackNow);
    assert.equal(statSync(gpuiFile).mtimeMs, fallbackNow * 1000);
    assert.ok(statSync(gpuiFile).mtimeMs > staleArtifactMtime * 1000);
  });
});

test("normalizeVendorMtime and parseCliArgs reject invalid modes and nowSeconds", () => {
  assert.throws(
    () => normalizeVendorMtime({ mode: "invalid", hash: HASH_A }),
    /Invalid mode/,
  );
  assert.throws(
    () => normalizeVendorMtime({ mode: "touch", nowSeconds: -1 }),
    /Invalid nowSeconds/,
  );
  assert.throws(
    () => normalizeVendorMtime({ mode: "touch", nowSeconds: 1.5 }),
    /Invalid nowSeconds/,
  );

  assert.equal(
    parseCliArgs([], { VENDOR_GPUI_HASH: HASH_A }).mode,
    "normalize",
  );
  assert.equal(
    parseCliArgs(["--mode", "normalize"], { VENDOR_GPUI_HASH: HASH_A }).mode,
    "normalize",
  );
  assert.equal(parseCliArgs(["--mode", "touch"], {}).mode, "touch");
  assert.equal(parseCliArgs(["--mode=touch"], {}).mode, "touch");
  assert.throws(() => parseCliArgs(["--mode"], {}), /Missing value for --mode/);
  assert.throws(
    () => parseCliArgs(["--mode="], {}),
    /Missing value for --mode/,
  );
  assert.throws(() => parseCliArgs(["--mode", "bogus"], {}), /Invalid mode/);
});

test("CLI supports --mode normalize and --mode touch and fails loudly on invalid inputs", () => {
  withTempWorkspace((root) => {
    const gpuiDir = join(root, "vendor", "gpui-pre");
    mkdirSync(gpuiDir, { recursive: true });
    const file = join(gpuiDir, "lib.rs");
    writeFixtureFile(file, "pub fn ok() {}\n");

    const stdout = execFileSync(
      process.execPath,
      [SCRIPT_PATH, "--root", root, "--mode", "normalize"],
      {
        encoding: "utf8",
        env: { ...process.env, VENDOR_GPUI_HASH: HASH_A },
      },
    );
    assert.match(stdout, /Normalized 1 file\(s\) across 1 vendor\/gpui-pre\*/);
    assert.equal(
      statSync(file).mtimeMs,
      deriveDeterministicTimestamp(HASH_A) * 1000,
    );

    // Cache-miss / restore-keys fallback: --mode touch advances mtime to current time
    // even when VENDOR_GPUI_HASH is unset.
    const beforeSec = Math.floor(Date.now() / 1000);
    const touchStdout = execFileSync(
      process.execPath,
      [SCRIPT_PATH, "--root", root, "--mode", "touch"],
      {
        encoding: "utf8",
        env: { ...process.env, VENDOR_GPUI_HASH: "" },
      },
    );
    const afterSec = Math.ceil(Date.now() / 1000);
    assert.match(
      touchStdout,
      /Touched 1 file\(s\) across 1 vendor\/gpui-pre\*.*to current time/,
    );
    assert.ok(statSync(file).mtimeMs >= beforeSec * 1000);
    assert.ok(statSync(file).mtimeMs <= afterSec * 1000);

    assert.throws(
      () =>
        execFileSync(
          process.execPath,
          [SCRIPT_PATH, "--root", root, "--mode", "normalize"],
          {
            encoding: "utf8",
            env: { ...process.env, VENDOR_GPUI_HASH: "" },
            stdio: ["ignore", "pipe", "pipe"],
          },
        ),
      (err) => {
        assert.notEqual(err.status, 0);
        assert.match(String(err.stderr), /Invalid VENDOR_GPUI_HASH/);
        return true;
      },
    );

    assert.throws(
      () =>
        execFileSync(
          process.execPath,
          [SCRIPT_PATH, "--root", root, "--mode", "invalid"],
          {
            encoding: "utf8",
            env: { ...process.env, VENDOR_GPUI_HASH: HASH_A },
            stdio: ["ignore", "pipe", "pipe"],
          },
        ),
      (err) => {
        assert.notEqual(err.status, 0);
        assert.match(String(err.stderr), /Invalid mode/);
        return true;
      },
    );
  });
});

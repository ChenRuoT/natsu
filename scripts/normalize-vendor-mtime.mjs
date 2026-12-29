#!/usr/bin/env node
// Normalizes mtimes of vendored vendor/gpui-pre* files to either:
// - a deterministic historical timestamp derived from VENDOR_GPUI_HASH
//   (mode "normalize", used on an exact rust-cache hit so Cargo reuses warm
//   cached artifacts after actions/checkout), or
// - the current time (mode "touch", used on a rust-cache miss or restore-keys
//   prefix fallback so Cargo is guaranteed to recompile vendor/gpui-pre*).

import { readdirSync, statSync, utimesSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const TIMESTAMP_MIN_SECONDS = Math.floor(
  Date.parse("2020-01-01T00:00:00Z") / 1000,
);
export const TIMESTAMP_MAX_SECONDS = Math.floor(
  Date.parse("2025-12-31T23:59:59Z") / 1000,
);
const TIMESTAMP_SPAN_SECONDS =
  TIMESTAMP_MAX_SECONDS - TIMESTAMP_MIN_SECONDS + 1;

export const VALID_MODES = Object.freeze(["normalize", "touch"]);
const HEX_HASH_RE = /^[0-9a-f]{8,}$/i;
const VENDOR_DIR_PREFIX = "gpui-pre";
const DEFAULT_REPO_ROOT = resolve(
  fileURLToPath(new URL("..", import.meta.url)),
);

/**
 * Maps a hexadecimal content hash (e.g. GitHub Actions hashFiles() SHA-256)
 * into a deterministic integer-second Unix timestamp within
 * [2020-01-01T00:00:00Z, 2025-12-31T23:59:59Z].
 */
export function deriveDeterministicTimestamp(hash) {
  if (typeof hash !== "string") {
    throw new Error(
      "VENDOR_GPUI_HASH must be a hexadecimal string (at least 8 hex characters)",
    );
  }
  const normalized = hash.trim().toLowerCase();
  if (!HEX_HASH_RE.test(normalized)) {
    throw new Error(
      `Invalid VENDOR_GPUI_HASH "${hash}": expected at least 8 hexadecimal characters`,
    );
  }
  const offset = Number(
    BigInt(`0x${normalized}`) % BigInt(TIMESTAMP_SPAN_SECONDS),
  );
  return TIMESTAMP_MIN_SECONDS + offset;
}

function listVendorGpuiDirs(rootDir) {
  const vendorDir = join(rootDir, "vendor");
  let vendorStat;
  try {
    vendorStat = statSync(vendorDir);
  } catch (err) {
    throw new Error(`Vendor directory not found: ${vendorDir}`, { cause: err });
  }
  if (!vendorStat.isDirectory()) {
    throw new Error(`Vendor path is not a directory: ${vendorDir}`);
  }

  const dirs = readdirSync(vendorDir, { withFileTypes: true })
    .filter(
      (entry) =>
        entry.isDirectory() && entry.name.startsWith(VENDOR_DIR_PREFIX),
    )
    .map((entry) => join(vendorDir, entry.name))
    .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

  if (dirs.length === 0) {
    throw new Error(
      `No vendor/${VENDOR_DIR_PREFIX}* directories found under ${vendorDir}`,
    );
  }
  return dirs;
}

function normalizeDirectoryFiles(dirPath, epochSeconds) {
  let updated = 0;
  const entries = readdirSync(dirPath, { withFileTypes: true });
  for (const entry of entries) {
    if (entry.isSymbolicLink()) {
      continue;
    }
    const fullPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      updated += normalizeDirectoryFiles(fullPath, epochSeconds);
    } else if (entry.isFile()) {
      utimesSync(fullPath, epochSeconds, epochSeconds);
      updated += 1;
    }
  }
  return updated;
}

function validateMode(mode) {
  if (!VALID_MODES.includes(mode)) {
    throw new Error(
      `Invalid mode "${mode}": expected one of ${VALID_MODES.join(", ")}`,
    );
  }
  return mode;
}

/**
 * Sets atime and mtime of every regular file under vendor/gpui-pre*:
 * - mode "normalize" (default): deterministic historical integer-second
 *   timestamp derived from `hash`.
 * - mode "touch": current integer-second timestamp (or `nowSeconds` if
 *   provided), forcing Cargo to recompile vendored crates against any
 *   restored fallback cache.
 */
export function normalizeVendorMtime({
  rootDir = DEFAULT_REPO_ROOT,
  hash = process.env.VENDOR_GPUI_HASH,
  mode = "normalize",
  nowSeconds,
} = {}) {
  const resolvedMode = validateMode(mode);
  let epochSeconds;
  if (resolvedMode === "normalize") {
    epochSeconds = deriveDeterministicTimestamp(hash);
  } else {
    epochSeconds =
      nowSeconds !== undefined ? nowSeconds : Math.floor(Date.now() / 1000);
    if (!Number.isSafeInteger(epochSeconds) || epochSeconds < 0) {
      throw new Error(
        `Invalid nowSeconds "${nowSeconds}": expected a non-negative safe integer`,
      );
    }
  }
  const resolvedRoot = resolve(rootDir);
  const directories = listVendorGpuiDirs(resolvedRoot);

  let filesUpdated = 0;
  for (const dir of directories) {
    filesUpdated += normalizeDirectoryFiles(dir, epochSeconds);
  }

  if (filesUpdated === 0) {
    throw new Error(
      `No files found under vendor/${VENDOR_DIR_PREFIX}* in ${resolvedRoot}`,
    );
  }

  return {
    mode: resolvedMode,
    epochSeconds,
    isoTimestamp: new Date(epochSeconds * 1000).toISOString(),
    directories,
    filesUpdated,
  };
}

export function parseCliArgs(argv, env = process.env) {
  let rootDir = DEFAULT_REPO_ROOT;
  let hash = env.VENDOR_GPUI_HASH;
  let mode = "normalize";

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      rootDir = argv[++i] ?? "";
      if (!rootDir) {
        throw new Error("Missing value for --root");
      }
    } else if (arg.startsWith("--root=")) {
      rootDir = arg.slice("--root=".length);
      if (!rootDir) {
        throw new Error("Missing value for --root");
      }
    } else if (arg === "--hash") {
      hash = argv[++i] ?? "";
      if (!hash) {
        throw new Error("Missing value for --hash");
      }
    } else if (arg.startsWith("--hash=")) {
      hash = arg.slice("--hash=".length);
      if (!hash) {
        throw new Error("Missing value for --hash");
      }
    } else if (arg === "--mode") {
      mode = argv[++i] ?? "";
      if (!mode) {
        throw new Error("Missing value for --mode");
      }
    } else if (arg.startsWith("--mode=")) {
      mode = arg.slice("--mode=".length);
      if (!mode) {
        throw new Error("Missing value for --mode");
      }
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }

  validateMode(mode);
  return { rootDir, hash, mode };
}

export function runCli(
  argv = process.argv.slice(2),
  env = process.env,
  log = console.log,
) {
  const { rootDir, hash, mode } = parseCliArgs(argv, env);
  const result = normalizeVendorMtime({ rootDir, hash, mode });
  if (result.mode === "touch") {
    log(
      `Touched ${result.filesUpdated} file(s) across ${result.directories.length} vendor/gpui-pre* director(ies) to current time ${result.isoTimestamp} (${result.epochSeconds})`,
    );
  } else {
    log(
      `Normalized ${result.filesUpdated} file(s) across ${result.directories.length} vendor/gpui-pre* director(ies) to ${result.isoTimestamp} (${result.epochSeconds})`,
    );
  }
  return result;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  try {
    runCli();
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}

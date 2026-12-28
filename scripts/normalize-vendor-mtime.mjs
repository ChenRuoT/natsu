#!/usr/bin/env node
// Normalizes mtimes of vendored vendor/gpui-pre* files to a deterministic
// historical timestamp derived from VENDOR_GPUI_HASH so Cargo's mtime-based
// freshness checks reuse warm rust-cache artifacts after actions/checkout.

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

/**
 * Sets atime and mtime of every regular file under vendor/gpui-pre* to a
 * deterministic historical integer-second timestamp derived from `hash`.
 */
export function normalizeVendorMtime({
  rootDir = DEFAULT_REPO_ROOT,
  hash = process.env.VENDOR_GPUI_HASH,
} = {}) {
  const epochSeconds = deriveDeterministicTimestamp(hash);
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
    epochSeconds,
    isoTimestamp: new Date(epochSeconds * 1000).toISOString(),
    directories,
    filesUpdated,
  };
}

export function parseCliArgs(argv, env = process.env) {
  let rootDir = DEFAULT_REPO_ROOT;
  let hash = env.VENDOR_GPUI_HASH;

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
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }

  return { rootDir, hash };
}

export function runCli(
  argv = process.argv.slice(2),
  env = process.env,
  log = console.log,
) {
  const { rootDir, hash } = parseCliArgs(argv, env);
  const result = normalizeVendorMtime({ rootDir, hash });
  log(
    `Normalized ${result.filesUpdated} file(s) across ${result.directories.length} vendor/gpui-pre* director(ies) to ${result.isoTimestamp} (${result.epochSeconds})`,
  );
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

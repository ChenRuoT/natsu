#!/usr/bin/env node
// Cross-platform npm `prepare` hook installer.
// Skips Lefthook installation in CI/container environments so `npm ci` never
// invokes `git` (avoiding dubious-ownership or missing-.git failures).

import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

function isTruthy(value) {
  if (!value) return false;
  const normalized = String(value).trim().toLowerCase();
  return normalized !== "" && normalized !== "0" && normalized !== "false";
}

if (isTruthy(process.env.CI) && !isTruthy(process.env.LEFTHOOK)) {
  process.exit(0);
}

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const lefthookBin = path.join(
  repoRoot,
  "node_modules",
  "lefthook",
  "bin",
  "index.js",
);

if (!existsSync(lefthookBin)) {
  process.exit(0);
}

execFileSync(process.execPath, [lefthookBin, "install"], {
  cwd: repoRoot,
  stdio: "inherit",
});

#!/usr/bin/env node
// Installs Lefthook Git hooks during local `npm install` / `prepare`, while
// skipping hook installation in CI (matching Lefthook's own postinstall policy)
// so container jobs without Git safe.directory or writable .git/hooks do not fail.

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";

const isEnabled = (value) => Boolean(value && value !== "0" && value !== "false");

if (isEnabled(process.env.CI) && !isEnabled(process.env.LEFTHOOK)) {
  process.exit(0);
}

const lefthookBin = resolve("node_modules/lefthook/bin/index.js");
if (!existsSync(lefthookBin)) {
  process.exit(0);
}

const result = spawnSync(process.execPath, [lefthookBin, "install"], {
  stdio: "inherit",
});

process.exit(result.status ?? 1);

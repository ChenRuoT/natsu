#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const version = process.argv[2];
// X.Y.Z, optionally with a prerelease suffix such as -alpha.1. The release
// workflow treats a tag with a suffix as a prerelease and requires the tag to
// match these files exactly.
if (
  !version ||
  !/^\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/.test(version)
) {
  console.error("usage: npm run set-version -- 0.1.1 (or 0.1.1-alpha.1)");
  process.exit(1);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

function replaceFirst(path, pattern, replacement) {
  const text = readFileSync(path, "utf8");
  // Windows checkouts may use CRLF, so the multi-line patterns below accept
  // either line ending. Re-running with the same version is not an error.
  if (!pattern.test(text)) {
    console.error(`failed to update ${path}`);
    process.exit(1);
  }
  writeFileSync(path, text.replace(pattern, replacement));
}

replaceFirst(
  join(root, "package.json"),
  /("version": ")[^"]+(")/,
  `$1${version}$2`,
);
// The lockfile carries the version twice: once at the top and once on the
// root package. Missing them left npm's lockfile claiming 0.1.0 sixteen
// releases later. The second pattern is anchored on `packages` because the
// top-level object repeats the same name/version pair.
replaceFirst(
  join(root, "package-lock.json"),
  /^(\{\r?\n\s*"name": "natsu-desktop",\r?\n\s*"version": ")[^"]+(")/,
  `$1${version}$2`,
);
replaceFirst(
  join(root, "package-lock.json"),
  /("packages": \{\r?\n\s*"": \{\r?\n\s*"name": "natsu-desktop",\r?\n\s*"version": ")[^"]+(")/,
  `$1${version}$2`,
);
replaceFirst(
  join(root, "Cargo.toml"),
  /^(version = ")[^"]+(")/m,
  `$1${version}$2`,
);
replaceFirst(
  join(root, "src-tauri/tauri.conf.json"),
  /("version": ")[^"]+(")/,
  `$1${version}$2`,
);
replaceFirst(
  join(root, "Cargo.lock"),
  /(name = "natsu"\r?\nversion = ")[^"]+(")/,
  `$1${version}$2`,
);

console.log(`version ${version}`);

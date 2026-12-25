#!/usr/bin/env node
// Classifies changed file paths for GitHub Actions workflows (ci.yml, native.yml)
// so each job only runs when its inputs actually changed.

import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const PACKAGING_SHARED =
  /^(package\.json|package-lock\.json|Cargo\.toml|Cargo\.lock|src-tauri\/tauri\.conf\.json|src-tauri\/tauri\.linux\.conf\.json|src-tauri\/Cargo\.toml|\.github\/workflows\/(ci|release)\.yml)$/;

const CI_RULES = {
  release_channel: [
    /^scripts\/release-channel(\.test)?\.cjs$/,
    /^\.github\/workflows\/(ci|release)\.yml$/,
  ],
  web: [
    /^src\//,
    /^public\//,
    /^vitest\.config\.ts$/,
    /^vite\.config\.ts$/,
    /^tsconfig(\.(node|test))?\.json$/,
    /^package(-lock)?\.json$/,
    // src/features/connections/model/setupMessages.test.ts reads these Rust files.
    /^src-tauri\/src\/remote(_ssh)?\.rs$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  typecheck: [
    /^src\//,
    /^vite\.config\.ts$/,
    /^tsconfig(\.(node|test))?\.json$/,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  browser: [
    /^tests\/browser\//,
    /^playwright\.config\.ts$/,
    /^src\//,
    /^public\//,
    /^(index|mono-chat|quick-composer)\.html$/,
    /^vite\.config\.ts$/,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  host: [
    /^host\//,
    // The host's bootstrap tests read these scripts.
    /^crates\/natsu-core\/src\/remote\/remote_bootstrap\.(sh|ps1)$/,
    // host/ imports protocol, session, mobile, and harness catalog modules from src/.
    /^src\/integrations\/harness\//,
    /^src\/features\/(connections|mobile|sessions)\/model\//,
    /^src\/vite-env\.d\.ts$/,
    /^tsconfig\.json$/,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  mobile: [
    /^mobile\//,
    /^tests\/mobile\//,
    // tests/mobile/watchFrames.test.ts imports src/features/mobile/model/*.
    /^src\/features\/mobile\//,
    /^package(-lock)?\.json$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  rust: [
    /^src-tauri\//,
    /^crates\/mobile-link\//,
    /^crates\/natsu-host-link\//,
    /^vendor\/portable-pty\//,
    // src-tauri/src/codex_mono_store.rs includes this file via #[path].
    /^crates\/natsu-core\/src\/mono\/windows_auth\.rs$/,
    /^Cargo\.(toml|lock)$/,
    /^\.config\/nextest\.toml$/,
    // The macOS `check` job compiles the app icon (see macos_icon).
    /^assets\/desktop\/AppIcon\.icon\//,
    /^scripts\/compile-macos-icon\.sh$/,
    /^scripts\/install-linux-deps-debian\.sh$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  macos_icon: [
    /^assets\/desktop\/AppIcon\.icon\//,
    /^scripts\/compile-macos-icon\.sh$/,
  ],
  appimage: [
    /^scripts\/(repack-appimage|assert-appimage-host-libs|install-linux-deps-debian)\.sh$/,
    PACKAGING_SHARED,
  ],
  rpm: [
    /^scripts\/install-linux-deps-fedora\.sh$/,
    PACKAGING_SHARED,
  ],
};

// On push to main, build the RPM when Tauri app/packaging inputs change
// (skipping docs-only, mobile-only, host-only, and GPUI-only merges).
const RPM_MAIN_EXTRA = [
  /^src-tauri\//,
  /^src\//,
  /^public\//,
  /^(index|mono-chat|quick-composer)\.html$/,
  /^vite\.config\.ts$/,
];

const NATIVE_RULES = {
  scripts: [
    /^scripts\/[^/]*native[^/]*$/,
    /^scripts\/native-editor\//,
    /^scripts\/native-settings\//,
    /^crates\/natsu-gpui\/dependency_guard\.rs$/,
    /^\.github\/workflows\/native(-release)?\.yml$/,
  ],
  core: [
    /^crates\/natsu-core\//,
    /^crates\/mobile-link\//,
    /^crates\/natsu-gpui\/Cargo\.(toml|lock)$/,
    /^\.config\/nextest\.toml$/,
    /^\.github\/workflows\/native\.yml$/,
  ],
  gpui: [
    /^crates\/natsu-gpui\//,
    /^crates\/natsu-core\//,
    /^crates\/mobile-link\//,
    /^vendor\/gpui-pre[^/]*\//,
    // The Windows icon and the macOS menu-bar image are compiled in.
    /^assets\/desktop\//,
    /^\.config\/nextest\.toml$/,
    /^\.github\/workflows\/native\.yml$/,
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
  if (mode === "ci" && event !== "pull_request" && !result.rpm) {
    result.rpm = matchesAny(files, RPM_MAIN_EXTRA);
  }
  return result;
}

function commitExists(sha) {
  if (!sha || /^0+$/.test(sha)) return false;
  try {
    execFileSync("git", ["cat-file", "-e", `${sha}^{commit}`], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

export function detectFromGit(mode, env = process.env) {
  const event = env.EVENT || "pull_request";
  if (event === "workflow_dispatch") {
    return { outputs: allEnabled(mode), reason: "workflow_dispatch" };
  }
  const base = event === "pull_request" ? env.PR_BASE : env.PUSH_BEFORE;
  const head = env.HEAD || "HEAD";
  if (!commitExists(base)) {
    return { outputs: allEnabled(mode), reason: `base commit unavailable (${base || "empty"})` };
  }
  const raw = execFileSync("git", ["diff", "--name-only", "--no-renames", base, head], {
    encoding: "utf8",
  });
  const files = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  return { outputs: classifyChanges(mode, files, { event }), files };
}

function main() {
  const mode = process.argv[2];
  if (mode !== "ci" && mode !== "native") {
    console.error("Usage: node scripts/ci-changes.mjs <ci|native>");
    process.exit(2);
  }
  const { outputs, files, reason } = detectFromGit(mode, process.env);
  if (reason) {
    console.log(`Enabling all ${mode} checks: ${reason}`);
  } else {
    console.log(`Classified ${files.length} changed file(s) for ${mode}:`);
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
  main();
}

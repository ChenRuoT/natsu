import assert from "node:assert/strict";
import { test } from "node:test";
import { allEnabled, classifyChanges } from "./ci-changes.mjs";

test("docs-only changes skip all CI jobs", () => {
  const out = classifyChanges("ci", [
    "README.md",
    "docs/brand.md",
    "CHANGELOG.md",
    "AGENTS.md",
    ".github/pull_request_template.md",
  ]);
  assert.equal(Object.values(out).some(Boolean), false);
});

test("docs-only push to main also skips all CI jobs", () => {
  const out = classifyChanges("ci", ["README.md", "docs/swarm.md"], { event: "push" });
  assert.equal(Object.values(out).some(Boolean), false);
});

const only = (...names) => ({
  host: names.includes("host"),
  links: names.includes("links"),
  mobile: names.includes("mobile"),
});

test("GPUI-only changes skip all ci.yml jobs on PR and push", () => {
  const files = [
    "crates/natsu-gpui/src/history.rs",
    "crates/natsu-core/src/scm.rs",
  ];
  assert.deepEqual(classifyChanges("ci", files), only());
  assert.deepEqual(classifyChanges("ci", files, { event: "push" }), only());
});

test("host-only change runs only host checks", () => {
  assert.deepEqual(classifyChanges("ci", ["host/server.ts"]), only("host"));
});

test("the watch protocol in host/shared triggers host and mobile", () => {
  const out = classifyChanges("ci", ["host/shared/features/mobile/model/mobileWatch.ts"]);
  assert.deepEqual(out, only("host", "mobile"));
});

test("files outside host/ that its checks read trigger host", () => {
  for (const file of [
    "crates/natsu-core/src/remote/remote_bootstrap.sh",
    "crates/natsu-core/src/remote/remote_bootstrap.ps1",
    "tsconfig.json",
  ]) {
    assert.deepEqual(classifyChanges("ci", [file]), only("host"), file);
  }
});

test("mobile-only change runs only mobile checks", () => {
  assert.deepEqual(classifyChanges("ci", ["mobile/src/app/index.tsx"]), only("mobile"));
});

test("the phone link crates and their lockfile run the links job", () => {
  for (const file of ["crates/mobile-link/src/lib.rs", "crates/natsu-host-link/src/main.rs", "Cargo.lock"]) {
    assert.deepEqual(classifyChanges("ci", [file]), only("links"), file);
  }
});

test("native: only icon sources and their script compile the macOS icon", () => {
  for (const [file, expected] of [
    ["assets/desktop/AppIcon.icon/icon.json", true],
    ["scripts/compile-macos-icon.sh", true],
    ["assets/desktop/icon.ico", false],
  ]) {
    assert.equal(classifyChanges("native", [file]).macos_icon, expected, file);
  }
});

test("native: GPUI-only change skips core and scripts jobs", () => {
  const out = classifyChanges("native", ["crates/natsu-gpui/src/history.rs"]);
  assert.equal(out.gpui, true);
  assert.equal(out.core, false);
  assert.equal(out.scripts, false);
});

test("native: desktop asset change runs only gpui", () => {
  const out = classifyChanges("native", ["assets/desktop/icon.ico"]);
  assert.equal(out.gpui, true);
  assert.equal(out.core, false);
  assert.equal(out.scripts, false);
});

test("native: core change runs both core and gpui, skips scripts", () => {
  const out = classifyChanges("native", ["crates/natsu-core/src/scm.rs"]);
  assert.equal(out.core, true);
  assert.equal(out.gpui, true);
  assert.equal(out.scripts, false);
});

test("native: script-only change runs only scripts job", () => {
  const out = classifyChanges("native", ["scripts/dev-native.mjs"]);
  assert.equal(out.scripts, true);
  assert.equal(out.core, false);
  assert.equal(out.gpui, false);
});

test("native: workflow_dispatch enables all native jobs", () => {
  assert.deepEqual(
    classifyChanges("native", [], { event: "workflow_dispatch" }),
    allEnabled("native"),
  );
});

test("native: windows_release_cache triggers on dependency or native workflow changes only", () => {
  for (const file of [
    "crates/natsu-gpui/Cargo.lock",
    "crates/natsu-gpui/Cargo.toml",
    "crates/natsu-core/Cargo.toml",
    "crates/mobile-link/Cargo.toml",
    "vendor/gpui-pre/src/lib.rs",
    ".github/workflows/native.yml",
    ".github/workflows/native-release.yml",
  ]) {
    assert.equal(classifyChanges("native", [file]).windows_release_cache, true, file);
  }
  for (const file of [
    "crates/natsu-gpui/src/history.rs",
    "crates/natsu-core/src/scm.rs",
    "scripts/dev-native.mjs",
    "assets/desktop/icon.ico",
  ]) {
    assert.equal(classifyChanges("native", [file]).windows_release_cache, false, file);
  }
});

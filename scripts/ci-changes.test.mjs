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
  const out = classifyChanges("ci", ["README.md", "docs/swarm.md"], {
    event: "push",
  });
  assert.equal(Object.values(out).some(Boolean), false);
});

const only = (...names) => ({
  host: names.includes("host"),
  host_lint: names.includes("host_lint"),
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

test("host-only change runs host and host_lint checks", () => {
  assert.deepEqual(
    classifyChanges("ci", ["host/server.ts"]),
    only("host", "host_lint"),
  );
});

test("the watch protocol in host/shared triggers host, host_lint, and mobile", () => {
  const out = classifyChanges("ci", [
    "host/shared/features/mobile/model/mobileWatch.ts",
  ]);
  assert.deepEqual(out, only("host", "host_lint", "mobile"));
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

test("tests/mobile/** triggers mobile and host_lint without host", () => {
  assert.deepEqual(
    classifyChanges("ci", ["tests/mobile/watchFrames.test.ts"]),
    only("mobile", "host_lint"),
  );
});

test("lefthook.yml and biome.json trigger host_lint only", () => {
  for (const file of ["lefthook.yml", "biome.json"]) {
    assert.deepEqual(classifyChanges("ci", [file]), only("host_lint"), file);
  }
});

test("mobile-only change runs only mobile checks", () => {
  assert.deepEqual(
    classifyChanges("ci", ["mobile/src/app/index.tsx"]),
    only("mobile"),
  );
});

test("the phone link crates and their lockfile run the links job", () => {
  for (const file of [
    "crates/mobile-link/src/lib.rs",
    "crates/natsu-host-link/src/main.rs",
    "Cargo.lock",
  ]) {
    assert.deepEqual(classifyChanges("ci", [file]), only("links"), file);
  }
});

test("native: only icon sources and their script compile the macOS icon", () => {
  for (const [file, expected] of [
    ["assets/desktop/AppIcon.icon/icon.json", true],
    ["scripts/compile-macos-icon.sh", true],
    ["assets/desktop/icon.ico", false],
  ]) {
    const out = classifyChanges("native", [file]);
    assert.equal(out.macos_icon, expected, file);
    if (file === "scripts/compile-macos-icon.sh") {
      assert.equal(out.scripts, false, file);
    }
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
  for (const file of [
    "scripts/dev-native.mjs",
    "scripts/release-checksums.mjs",
    "scripts/release-checksums.test.mjs",
    "scripts/backfill-usage-models.mjs",
    "scripts/backfill-usage-models.test.mjs",
    "scripts/prepare-hooks.mjs",
    "scripts/native-editor/tsconfig.json",
    "scripts/native-settings/arcade/tsconfig.json",
    "biome.json",
    "tsconfig.json",
    "package.json",
    "package-lock.json",
  ]) {
    const out = classifyChanges("native", [file]);
    assert.equal(out.scripts, true, file);
    assert.equal(out.core, false, file);
    assert.equal(out.gpui, false, file);
    assert.equal(out.macos_icon, false, file);
  }
});

test("native: dependency and screen-capture guard files trigger scripts and gpui", () => {
  for (const file of [
    "vendor/gpui-pre/build.rs",
    "crates/natsu-gpui/dependency_guard.rs",
  ]) {
    const out = classifyChanges("native", [file]);
    assert.equal(out.scripts, true, file);
    assert.equal(out.gpui, true, file);
    assert.equal(out.core, false, file);
    assert.equal(out.macos_icon, false, file);
  }

  const vendorLib = classifyChanges("native", ["vendor/gpui-pre/src/lib.rs"]);
  assert.equal(vendorLib.scripts, false);
  assert.equal(vendorLib.gpui, true);
  assert.equal(vendorLib.core, false);
  assert.equal(vendorLib.macos_icon, false);
  assert.equal(vendorLib.windows_release_cache, true);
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
    "scripts/normalize-vendor-mtime.mjs",
    "rust-toolchain.toml",
    ".github/workflows/native.yml",
    ".github/workflows/native-release.yml",
  ]) {
    assert.equal(
      classifyChanges("native", [file]).windows_release_cache,
      true,
      file,
    );
  }
  for (const file of [
    "crates/natsu-gpui/src/history.rs",
    "crates/natsu-core/src/scm.rs",
    "scripts/dev-native.mjs",
    "assets/desktop/icon.ico",
  ]) {
    assert.equal(
      classifyChanges("native", [file]).windows_release_cache,
      false,
      file,
    );
  }
});

test("rust-toolchain.toml and setup-rust action trigger Rust jobs only", () => {
  for (const file of [
    "rust-toolchain.toml",
    ".github/actions/setup-rust/action.yml",
  ]) {
    assert.deepEqual(
      classifyChanges("ci", [file]),
      only("links"),
      `ci: ${file}`,
    );
    assert.deepEqual(
      classifyChanges("native", [file]),
      {
        scripts: true,
        core: true,
        gpui: true,
        macos_icon: false,
        windows_release_cache: true,
      },
      `native: ${file}`,
    );
  }
});

test("keyring patch runs both native test suites", () => {
  const changes = classifyChanges("native", ["vendor/keyring/src/lib.rs"]);
  assert.equal(changes.core, true);
  assert.equal(changes.gpui, true);
});

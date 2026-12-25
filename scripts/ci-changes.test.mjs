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

test("docs-only push to main also skips all CI jobs including rpm", () => {
  const out = classifyChanges("ci", ["README.md", "docs/swarm.md"], { event: "push" });
  assert.equal(Object.values(out).some(Boolean), false);
});

test("GPUI-only changes skip all ci.yml jobs on PR and push", () => {
  const files = [
    "crates/natsu-gpui/src/history.rs",
    "crates/natsu-core/src/scm.rs",
  ];
  assert.equal(Object.values(classifyChanges("ci", files)).some(Boolean), false);
  assert.equal(Object.values(classifyChanges("ci", files, { event: "push" })).some(Boolean), false);
});

test("shared windows_auth.rs triggers Tauri Rust check", () => {
  const out = classifyChanges("ci", ["crates/natsu-core/src/mono/windows_auth.rs"]);
  assert.equal(out.rust, true);
  assert.equal(out.web, false);
  assert.equal(out.host, false);
  assert.equal(out.mobile, false);
});

test("src-tauri remote.rs triggers both Rust check and web tests (setupMessages.test.ts)", () => {
  const out = classifyChanges("ci", ["src-tauri/src/remote.rs"]);
  assert.equal(out.rust, true);
  assert.equal(out.web, true);
  assert.equal(out.browser, false);
  assert.equal(out.host, false);
  assert.equal(out.mobile, false);
});

test("UI-only src change skips rust, host, mobile, and packaging", () => {
  const out = classifyChanges("ci", ["src/features/settings/ui/AppearanceTab.tsx"]);
  assert.equal(out.web, true);
  assert.equal(out.typecheck, true);
  assert.equal(out.browser, true);
  assert.equal(out.rust, false);
  assert.equal(out.host, false);
  assert.equal(out.mobile, false);
  assert.equal(out.appimage, false);
  assert.equal(out.rpm, false);
});

test("src/features/mobile/ no longer triggers host or mobile", () => {
  const out = classifyChanges("ci", ["src/features/mobile/model/mobileWatch.ts"]);
  assert.equal(out.web, true);
  assert.equal(out.typecheck, true);
  assert.equal(out.browser, true);
  assert.equal(out.host, false);
  assert.equal(out.mobile, false);
  assert.equal(out.rust, false);
});

test("the watch protocol in host/shared triggers host and mobile", () => {
  const out = classifyChanges("ci", ["host/shared/features/mobile/model/mobileWatch.ts"]);
  assert.equal(out.host, true);
  assert.equal(out.mobile, true);
  assert.equal(out.web, false);
});

test("the bootstrap scripts the host tests read trigger host", () => {
  const out = classifyChanges("ci", ["crates/natsu-core/src/remote/remote_bootstrap.sh"]);
  assert.equal(out.host, true);
  assert.equal(out.rust, false);
});

test("host-only change runs only host checks", () => {
  const out = classifyChanges("ci", ["host/server.ts"]);
  assert.equal(out.host, true);
  assert.equal(out.web, false);
  assert.equal(out.typecheck, false);
  assert.equal(out.browser, false);
  assert.equal(out.mobile, false);
  assert.equal(out.rust, false);
});

test("mobile-only change runs only mobile checks", () => {
  const out = classifyChanges("ci", ["mobile/src/app/index.tsx"]);
  assert.equal(out.mobile, true);
  assert.equal(out.web, false);
  assert.equal(out.browser, false);
  assert.equal(out.host, false);
  assert.equal(out.rust, false);
});

test("browser test change runs only browser checks", () => {
  const out = classifyChanges("ci", ["tests/browser/transcript-scroll.spec.ts"]);
  assert.equal(out.browser, true);
  assert.equal(out.web, false);
  assert.equal(out.typecheck, false);
  assert.equal(out.rust, false);
});

test("macOS AppIcon change triggers both rust check and macos_icon compilation", () => {
  const out = classifyChanges("ci", ["assets/desktop/AppIcon.icon/icon.json"]);
  assert.equal(out.rust, true);
  assert.equal(out.macos_icon, true);
});

test("regular Rust change skips macos_icon compilation", () => {
  const out = classifyChanges("ci", ["src-tauri/src/pty.rs"]);
  assert.equal(out.rust, true);
  assert.equal(out.macos_icon, false);
});

test("push to main with Tauri src changes triggers rpm build", () => {
  const out = classifyChanges("ci", ["src-tauri/src/pty.rs"], { event: "push" });
  assert.equal(out.rust, true);
  assert.equal(out.rpm, true);
  assert.equal(out.appimage, false);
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

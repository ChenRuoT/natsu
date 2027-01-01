import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { allEnabled, classifyChanges, detectFromGit } from "./ci-changes.mjs";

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

function createTempGitRepo() {
  const dir = mkdtempSync(path.join(tmpdir(), "natsu-ci-changes-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Test User");
  git("config", "user.email", "test@example.com");

  const commit = (files, message) => {
    for (const [relPath, content] of Object.entries(files)) {
      const fullPath = path.join(dir, relPath);
      mkdirSync(path.dirname(fullPath), { recursive: true });
      writeFileSync(fullPath, content, "utf8");
    }
    git("add", "-A");
    git("commit", "-m", message);
    return git("rev-parse", "HEAD");
  };

  return {
    dir,
    git,
    commit,
    cleanup: () => rmSync(dir, { recursive: true, force: true }),
  };
}

function mockRunsFetch(runs, { status = 200, onCall } = {}) {
  return async (url, init) => {
    if (onCall) onCall(url, init);
    return {
      ok: status >= 200 && status < 300,
      status,
      json: async () => ({ workflow_runs: runs }),
    };
  };
}

test("detectFromGit: single main push uses last successful run equal to PUSH_BEFORE", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "init");
    const c2 = repo.commit({ "README.md": "v2\n" }, "docs update");

    let requestedUrl = "";
    const result = await detectFromGit(
      "ci",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "ci.yml",
        CURRENT_RUN_ID: "200",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch(
          [
            {
              id: 200,
              status: "completed",
              conclusion: "success",
              head_sha: c2,
            },
            {
              id: 199,
              status: "completed",
              conclusion: "success",
              head_sha: c1,
            },
          ],
          {
            onCall: (url) => {
              requestedUrl = url;
            },
          },
        ),
      },
    );

    assert.match(
      requestedUrl,
      /\/repos\/ChenRuoT\/natsu\/actions\/workflows\/ci\.yml\/runs\?/,
    );
    assert.match(requestedUrl, /branch=main/);
    assert.match(requestedUrl, /event=push/);
    assert.match(requestedUrl, /status=completed/);
    assert.equal(result.reason, undefined);
    assert.equal(result.base, c1);
    assert.equal(result.widenedFrom, null);
    assert.deepEqual(result.files, ["README.md"]);
    assert.deepEqual(result.outputs, only());
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: coalesced main burst widens baseline to last successful run and covers skipped commits", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "c1 baseline");
    const c2 = repo.commit(
      { "crates/natsu-core/src/lib.rs": "pub fn a() {}\n" },
      "c2 core",
    );
    const c3 = repo.commit(
      { "crates/natsu-gpui/src/main.rs": "fn main() {}\n" },
      "c3 gpui",
    );
    const c4 = repo.commit({ "README.md": "v2\n" }, "c4 docs");

    const result = await detectFromGit(
      "native",
      {
        EVENT: "push",
        PUSH_BEFORE: c3,
        HEAD: c4,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "native.yml",
        CURRENT_RUN_ID: "599",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch([
          {
            id: 598,
            status: "completed",
            conclusion: "cancelled",
            head_sha: c3,
          },
          { id: 597, status: "completed", conclusion: "failure", head_sha: c2 },
          { id: 590, status: "completed", conclusion: "success", head_sha: c1 },
        ]),
      },
    );

    assert.equal(result.reason, undefined);
    assert.equal(result.base, c1);
    assert.equal(result.widenedFrom, c3);
    assert.deepEqual(
      result.files.sort(),
      [
        "README.md",
        "crates/natsu-core/src/lib.rs",
        "crates/natsu-gpui/src/main.rs",
      ].sort(),
    );
    assert.equal(result.outputs.core, true);
    assert.equal(result.outputs.gpui, true);
    assert.equal(result.outputs.scripts, false);
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: picks PUSH_BEFORE when it is earlier than last successful run", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "c1");
    const c2 = repo.commit({ "host/server.ts": "export const x = 1;\n" }, "c2");
    const c3 = repo.commit({ "README.md": "v2\n" }, "c3");

    const result = await detectFromGit(
      "ci",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c3,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "ci.yml",
        CURRENT_RUN_ID: "305",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch([
          { id: 304, status: "completed", conclusion: "success", head_sha: c2 },
        ]),
      },
    );

    assert.equal(result.reason, undefined);
    assert.equal(result.base, c1);
    assert.equal(result.widenedFrom, null);
    assert.deepEqual(result.outputs, only("host", "host_lint"));
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: falls back to allEnabled on GitHub API failure", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "c1");
    const c2 = repo.commit({ "README.md": "v2\n" }, "c2");

    const httpError = await detectFromGit(
      "native",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "native.yml",
        CURRENT_RUN_ID: "400",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch([], { status: 503 }),
      },
    );
    assert.deepEqual(httpError.outputs, allEnabled("native"));
    assert.match(httpError.reason, /HTTP 503/);

    const networkError = await detectFromGit(
      "ci",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "ci.yml",
        CURRENT_RUN_ID: "401",
      },
      {
        cwd: repo.dir,
        fetchImpl: async () => {
          throw new Error("socket hang up");
        },
      },
    );
    assert.deepEqual(networkError.outputs, allEnabled("ci"));
    assert.match(networkError.reason, /socket hang up/);
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: falls back to allEnabled when no prior successful push run exists", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "c1");
    const c2 = repo.commit({ "README.md": "v2\n" }, "c2");

    const result = await detectFromGit(
      "ci",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "ci.yml",
        CURRENT_RUN_ID: "500",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch([
          { id: 500, status: "completed", conclusion: "success", head_sha: c2 },
          {
            id: 499,
            status: "completed",
            conclusion: "cancelled",
            head_sha: c1,
          },
        ]),
      },
    );

    assert.deepEqual(result.outputs, allEnabled("ci"));
    assert.match(result.reason, /no prior successful push run/);
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: falls back to allEnabled when last successful SHA is not an ancestor of HEAD", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "c1");
    repo.git("checkout", "-b", "side");
    const sideCommit = repo.commit({ "README.md": "side\n" }, "side commit");
    repo.git("checkout", "main");
    const c2 = repo.commit({ "README.md": "v2\n" }, "c2");

    const result = await detectFromGit(
      "native",
      {
        EVENT: "push",
        PUSH_BEFORE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "native.yml",
        CURRENT_RUN_ID: "600",
      },
      {
        cwd: repo.dir,
        fetchImpl: mockRunsFetch([
          {
            id: 599,
            status: "completed",
            conclusion: "success",
            head_sha: sideCommit,
          },
        ]),
      },
    );

    assert.deepEqual(result.outputs, allEnabled("native"));
    assert.match(result.reason, /not an ancestor/);
  } finally {
    repo.cleanup();
  }
});

test("detectFromGit: pull_request does not call Actions API and diffs PR_BASE..HEAD", async () => {
  const repo = createTempGitRepo();
  try {
    const c1 = repo.commit({ "README.md": "v1\n" }, "base");
    const c2 = repo.commit(
      { "mobile/src/app/index.tsx": "export default null;\n" },
      "pr change",
    );

    let fetchCalled = false;
    const result = await detectFromGit(
      "ci",
      {
        EVENT: "pull_request",
        PR_BASE: c1,
        HEAD: c2,
        GH_TOKEN: "test-token",
        GH_REPO: "ChenRuoT/natsu",
        WORKFLOW_FILE: "ci.yml",
        CURRENT_RUN_ID: "700",
      },
      {
        cwd: repo.dir,
        fetchImpl: async () => {
          fetchCalled = true;
          throw new Error("should not be called for pull_request");
        },
      },
    );

    assert.equal(fetchCalled, false);
    assert.equal(result.reason, undefined);
    assert.equal(result.base, c1);
    assert.deepEqual(result.outputs, only("mobile"));
  } finally {
    repo.cleanup();
  }
});

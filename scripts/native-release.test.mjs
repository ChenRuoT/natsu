import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  headingMatchesVersion,
  nativeManifest,
  nativeTargets,
  prepareNativeRelease,
  resolveAndExportReleaseNotes,
  resolveReleaseNotes,
  resolveReleaseNotesFromReleases,
} from "./native-release.mjs";
import {
  dryRunVersion,
  feedSecrets,
  passwordSecret,
  preflight,
  releaseModes,
} from "./native-release-preflight.mjs";
import { releaseVersion } from "./package-native.mjs";

const artifacts = nativeTargets.map((target) => ({
  target,
  filename: `${target} with spaces.bin`,
  signature: "signed-package",
}));
function manifest(changes = {}) {
  return nativeManifest({
    version: "0.16.0-preview.2",
    baseUrl: "https://dl.example.test/",
    artifacts,
    ...changes,
  });
}

test("all native architectures and installation types have isolated versioned URLs", () => {
  const result = manifest();
  assert.equal(result.app_id, "com.chenruot.natsu");
  assert.equal(result.channel, "stable");
  assert.deepEqual(
    Object.keys(result.platforms).sort(),
    [...nativeTargets].sort(),
  );
  for (const artifact of Object.values(result.platforms)) {
    assert.match(
      artifact.url,
      /^https:\/\/dl\.example\.test\/stable\/0\.16\.0-preview\.2\//,
    );
    assert.ok(artifact.url.includes("%20"));
  }
});
test("a missing Intel Mac or Linux package prevents publishing the feed", () => {
  for (const target of nativeTargets) {
    assert.throws(
      () =>
        manifest({ artifacts: artifacts.filter((a) => a.target !== target) }),
      /Missing native package/,
    );
  }
});
test("duplicate targets, unsigned packages and path traversal are refused", () => {
  assert.throws(
    () => manifest({ artifacts: [...artifacts, artifacts[0]] }),
    /Duplicate/,
  );
  assert.throws(
    () =>
      manifest({
        artifacts: artifacts.map((a, i) => (i ? a : { ...a, signature: "" })),
      }),
    /Missing signature/,
  );
  for (const filename of ["../latest.json", "directory\\latest.json"]) {
    assert.throws(
      () =>
        manifest({
          artifacts: artifacts.map((a, i) => (i ? a : { ...a, filename })),
        }),
      /plain filename/,
    );
  }
});
test("final and prerelease versions publish; tags and malformed versions do not", () => {
  for (const version of [
    "0.2.0",
    "0.2.0-alpha.1",
    "0.2.0-beta.3",
    "0.2.0-rc.1",
  ])
    assert.equal(manifest({ version }).version, version);
  for (const version of [
    "v0.16.0",
    "native-v0.16.0-preview.1",
    "0.16.0-nightly.1",
    "0.16.0-beta",
    "0.16.0-preview.1/../latest.json",
    undefined,
  ]) {
    assert.throws(() => manifest({ version }), /Natsu release version/);
  }
  for (const baseUrl of [
    "http://dl.example.test",
    "https://user:secret@dl.example.test",
    "https://dl.example.test?channel=stable",
  ]) {
    assert.throws(() => manifest({ baseUrl }), /HTTPS URL/);
  }
});
test("versions fit Windows version resources and sort below finals in dpkg and rpm", () => {
  assert.equal(releaseVersion("0.16.0-preview.12").windows, "0.16.0.12");
  assert.equal(releaseVersion("0.2.0").windows, "0.2.0.0");
  assert.throws(() => releaseVersion("0.16.0-preview.65536"));
  assert.equal(releaseVersion("0.2.0-alpha.3").debian, "0.2.0~alpha.3");
  assert.equal(releaseVersion("0.2.0").debian, "0.2.0");
  assert.equal(releaseVersion("0.2.0-rc.1").rpmRelease, "0.rc.1");
  assert.equal(releaseVersion("0.2.0").rpmRelease, "1");
  assert.equal(releaseVersion("0.2.0").prerelease, false);
  assert.equal(releaseVersion("0.2.0-beta.2").prerelease, true);
});

const beta = "native-v0.1.0-beta.9";
const releases = (...lines) => ({
  status: 0,
  stdout: lines.map((line) => `${line}\n`).join(""),
  stderr: "",
});
// Runs preflight with the given secrets set and a stand-in for gh.
function runPreflight({ secrets = [], env = {}, gh = releases() } = {}) {
  const has = Object.fromEntries(
    [...feedSecrets, passwordSecret].map((name) => [
      `HAS_${name}`,
      String(secrets.includes(name)),
    ]),
  );
  return preflight(
    {
      GITHUB_REF_TYPE: "tag",
      GITHUB_REF_NAME: beta,
      GITHUB_REPOSITORY: "ChenRuoT/natsu",
      ...has,
      ...env,
    },
    () => gh,
  );
}

test("preflight releases without a feed when no feed secret is set", () => {
  const { version, feed } = runPreflight();
  assert.equal(version, "0.1.0-beta.9");
  assert.equal(feed.enabled, false);
  assert.match(feed.annotation, /^::notice::/);
});

test("preflight turns the feed on only with every feed secret", () => {
  const all = runPreflight({ secrets: feedSecrets });
  assert.deepEqual(all.feed, { enabled: true, annotation: null });
  const withPassword = [...feedSecrets, passwordSecret];
  assert.equal(runPreflight({ secrets: withPassword }).feed.enabled, true);

  for (const missing of feedSecrets) {
    const secrets = withPassword.filter((name) => name !== missing);
    assert.throws(() => runPreflight({ secrets }), {
      message: new RegExp(`Missing: ${missing}\\. `),
    });
  }
  const [only, ...others] = feedSecrets;
  assert.throws(() => runPreflight({ secrets: [only] }), {
    message: new RegExp(`Missing: ${others.join(", ")}\\. `),
  });
});

test("preflight ignores a lone key password, with a warning", () => {
  const { feed } = runPreflight({ secrets: [passwordSecret] });
  assert.equal(feed.enabled, false);
  assert.match(feed.annotation, new RegExp(`^::warning::${passwordSecret} `));
});

test("preflight stops when the workflow does not say whether a secret is set", () => {
  assert.throws(
    () => runPreflight({ env: { HAS_R2_BUCKET_NAME: "" } }),
    /HAS_R2_BUCKET_NAME/,
  );
});

test("preflight accepts a draft or no visible release, not a published one", () => {
  const older = "native-v0.1.0-beta.8\tfalse";
  const state = (...lines) => runPreflight({ gh: releases(...lines) }).state;
  assert.equal(state(older, `${beta}\ttrue`), "draft");
  assert.equal(state(older), "none");
  assert.equal(state(`${beta}0\tfalse`), "none");
  assert.throws(() => state(older, `${beta}\tfalse`), /immutable/);
  assert.throws(() => state(`${beta}\ttrue`, `${beta}\tfalse`), /immutable/);
});

test("preflight stops on GitHub errors, including Not Found", () => {
  for (const gh of [
    { status: 1, stdout: "", stderr: "gh: Bad Gateway (HTTP 502)" },
    { status: 1, stdout: "", stderr: "gh: Not Found (HTTP 404)" },
    { status: null, error: new Error("spawn gh ENOENT") },
  ])
    assert.throws(
      () => runPreflight({ gh }),
      /Could not read the GitHub releases: \S/,
    );
});

test("preflight stops outside a native-v tag and on invalid versions", () => {
  const branch = { GITHUB_REF_TYPE: "branch" };
  assert.throws(
    () => runPreflight({ env: { ...branch, GITHUB_REF_NAME: "main" } }),
    /not from branch 'main'/,
  );
  // A branch may be named like a tag.
  assert.throws(() => runPreflight({ env: branch }), /not from branch/);
  for (const tag of ["v0.1.0", "tauri-final"])
    assert.throws(
      () => runPreflight({ env: { GITHUB_REF_NAME: tag } }),
      /native-v\* tag/,
    );
  for (const tag of ["native-v0.1", "native-v0.1.0-beta", "native-v01.0.0"])
    assert.throws(
      () => runPreflight({ env: { GITHUB_REF_NAME: tag } }),
      /release version/,
    );
});

function extractWorkflowJob(workflow, jobId) {
  const lines = workflow.replace(/\r\n/g, "\n").split("\n");
  const start = lines.findIndex((line) => line === `  ${jobId}:`);
  assert.notEqual(start, -1, `expected job "${jobId}" in native-release.yml`);
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i += 1) {
    if (/^ {2}[A-Za-z0-9_-]+:\s*$/.test(lines[i])) {
      end = i;
      break;
    }
  }
  return lines.slice(start, end).join("\n");
}

test("native-release.yml gates downstream jobs behind preflight and unifies feed_enabled", () => {
  const workflowPath = fileURLToPath(
    new URL("../.github/workflows/native-release.yml", import.meta.url),
  );
  const workflow = readFileSync(workflowPath, "utf8").replace(/\r\n/g, "\n");

  const preflight = extractWorkflowJob(workflow, "preflight");
  assert.match(preflight, /^\s+runs-on:\s*ubuntu-latest$/m);
  assert.match(preflight, /^\s+timeout-minutes:\s*5$/m);
  assert.match(preflight, /^\s+contents:\s*read$/m);
  assert.doesNotMatch(
    preflight,
    /\b(contents|id-token|attestations):\s*write\b/,
  );
  assert.match(
    preflight,
    /^\s+version:\s*\$\{\{\s*steps\.check\.outputs\.version\s*\}\}$/m,
  );
  assert.match(
    preflight,
    /^\s+feed_enabled:\s*\$\{\{\s*steps\.check\.outputs\.feed_enabled\s*\}\}$/m,
  );
  assert.match(
    preflight,
    /^\s+run: node scripts\/native-release-preflight\.mjs$/m,
  );
  // Only whether a secret is set may reach the script.
  for (const secret of [...feedSecrets, passwordSecret])
    assert.ok(
      preflight.includes(
        `          HAS_${secret}: \${{ secrets.${secret} != '' }}\n`,
      ),
      `preflight must check secrets.${secret}`,
    );
  assert.equal(
    preflight.match(/\bsecrets\./g).length,
    feedSecrets.length + 2, // the password and GITHUB_TOKEN
  );
  // Every updater or R2 secret the release uses is one preflight knows.
  for (const [, secret] of workflow.matchAll(
    /secrets\.((?:NATSU_|R2_)[A-Z0-9_]+)/g,
  ))
    assert.ok([...feedSecrets, passwordSecret].includes(secret), secret);

  for (const jobId of ["build", "rpm", "host-packages"]) {
    const job = extractWorkflowJob(workflow, jobId);
    assert.match(
      job,
      /^\s+needs:\s*preflight$/m,
      `${jobId} must need preflight`,
    );
  }

  const build = extractWorkflowJob(workflow, "build");
  const rpm = extractWorkflowJob(workflow, "rpm");
  const publish = extractWorkflowJob(workflow, "publish");

  assert.match(
    publish,
    /^\s+needs:\s*\[preflight,\s*build,\s*rpm,\s*host-packages\]$/m,
  );

  for (const [name, job] of [
    ["build", build],
    ["rpm", rpm],
    ["publish", publish],
  ]) {
    assert.match(
      job,
      /needs\.preflight\.outputs\.version/,
      `${name} must consume needs.preflight.outputs.version`,
    );
    assert.match(
      job,
      /needs\.preflight\.outputs\.feed_enabled/,
      `${name} must consume needs.preflight.outputs.feed_enabled`,
    );
  }

  assert.doesNotMatch(build, /if \[ -n "\$NATSU_UPDATER_PUBKEY" \]/);
  assert.doesNotMatch(rpm, /if \[ -n "\$NATSU_UPDATER_PUBKEY" \]/);
  assert.doesNotMatch(publish, /HAS_FEED_SECRETS/);
  assert.match(
    publish,
    /IS_DRAFT=\$\(gh release view "\$GITHUB_REF_NAME" --json isDraft --jq \.isDraft\)/,
  );
});

test("preflight dry_run allows non-tag branches, skips gh/secrets, and emits a valid preview version", () => {
  let ghCalled = false;
  const result = preflight(
    {
      NATSU_RELEASE_MODE: "dry_run",
      GITHUB_REF_TYPE: "branch",
      GITHUB_REF_NAME: "feat/native-packaging",
      GITHUB_RUN_NUMBER: "128",
      // Intentionally omit HAS_* secrets to verify dry_run never requires them.
    },
    () => {
      ghCalled = true;
      throw new Error("gh should not be called in dry_run");
    },
  );
  assert.equal(ghCalled, false);
  assert.equal(result.mode, "dry_run");
  assert.equal(result.version, "0.0.0-preview.128");
  assert.equal(releaseVersion(result.version).version, "0.0.0-preview.128");
  assert.equal(result.feed.enabled, false);
  assert.match(result.feed.annotation, /^::notice::/);
  assert.equal(result.state, "skipped");

  // High run numbers wrap cleanly inside Windows's 16-bit version field limit.
  assert.equal(dryRunVersion(undefined), "0.0.0-preview.0");
  assert.equal(dryRunVersion("65535"), "0.0.0-preview.65535");
  assert.equal(dryRunVersion("65536"), "0.0.0-preview.1");
  assert.equal(releaseVersion(dryRunVersion("70000")).windows, "0.0.0.4465");
});

test("preflight enforces tag and immutability rules for draft_only and publish, and rejects invalid modes", () => {
  assert.deepEqual(releaseModes, ["dry_run", "draft_only", "publish"]);
  for (const mode of ["draft_only", "publish"]) {
    const ok = runPreflight({
      secrets: feedSecrets,
      env: { NATSU_RELEASE_MODE: mode },
    });
    assert.equal(ok.mode, mode);
    assert.equal(ok.version, "0.1.0-beta.9");
    assert.equal(ok.feed.enabled, true);

    assert.throws(
      () =>
        runPreflight({
          env: {
            NATSU_RELEASE_MODE: mode,
            GITHUB_REF_TYPE: "branch",
            GITHUB_REF_NAME: "main",
          },
        }),
      /not from branch 'main'/,
    );
    assert.throws(
      () =>
        runPreflight({
          env: { NATSU_RELEASE_MODE: mode },
          gh: releases(`${beta}\tfalse`),
        }),
      /immutable/,
    );
  }
  for (const badMode of ["", "preview", "release"]) {
    assert.throws(
      () => runPreflight({ env: { NATSU_RELEASE_MODE: badMode } }),
      /NATSU_RELEASE_MODE/,
    );
  }
});

test("headingMatchesVersion requires an H1 heading containing the exact target version", () => {
  assert.equal(
    headingMatchesVersion(
      "# Natsu 0.1.0-beta.6 · Native desktop (GPUI)\n\nNotes",
      "0.1.0-beta.6",
    ),
    true,
  );
  assert.equal(headingMatchesVersion("# Natsu v0.2.0\n\nNotes", "0.2.0"), true);
  assert.equal(
    headingMatchesVersion("# Natsu native-v0.2.0-rc.1\n", "0.2.0-rc.1"),
    true,
  );
  assert.equal(
    headingMatchesVersion(
      "# Natsu 0.1.0-beta.6 · Native desktop (GPUI)\n",
      "0.1.0-beta.9",
    ),
    false,
  );
  assert.equal(
    headingMatchesVersion("# Natsu 0.1.0-beta.10\n", "0.1.0-beta.1"),
    false,
  );
  assert.equal(headingMatchesVersion("# Natsu 0.2.0-rc.1\n", "0.2.0"), false);
  assert.equal(headingMatchesVersion("## Natsu 0.2.0\n", "0.2.0"), false);
});

test("resolveReleaseNotes prefers draft/explicit notes, supports versioned files, and rejects stale preview notes", async () => {
  const dir = mkdtempSync(join(tmpdir(), "natsu-release-notes-"));
  try {
    mkdirSync(join(dir, "docs/native/releases"), { recursive: true });
    writeFileSync(
      join(dir, "docs/native/preview-release-notes.md"),
      "# Natsu 0.1.0-beta.6 · Native desktop (GPUI)\n\nOld beta.6 notes\n",
      "utf8",
    );

    // Explicit draft body is returned verbatim even when preview notes are stale.
    const draftBody =
      "# Natsu 0.1.0-beta.9\n\n- Draft line 1\n- Draft line 2\n";
    assert.equal(
      await resolveReleaseNotes({
        version: "0.1.0-beta.9",
        notes: draftBody,
        repoRoot: dir,
      }),
      draftBody,
    );

    // Missing draft + stale preview notes fails with target version and remediation guidance.
    await assert.rejects(
      () =>
        resolveReleaseNotes({
          version: "0.1.0-beta.9",
          notes: "   \n  ",
          repoRoot: dir,
        }),
      (error) => {
        assert.match(error.message, /0\.1\.0-beta\.9/);
        assert.match(error.message, /0\.1\.0-beta\.6/);
        assert.match(
          error.message,
          /docs\/native\/releases\/0\.1\.0-beta\.9\.md/,
        );
        assert.match(error.message, /draft GitHub release/);
        return true;
      },
    );

    // Matching preview-release-notes.md heading is accepted.
    assert.match(
      await resolveReleaseNotes({
        version: "0.1.0-beta.6",
        repoRoot: dir,
      }),
      /Old beta\.6 notes/,
    );

    // Versioned docs/native/releases/<version>.md is accepted when draft body is absent.
    const versionedNotes = "# Natsu 0.1.0-beta.9\n\nVersioned file notes\n";
    writeFileSync(
      join(dir, "docs/native/releases/0.1.0-beta.9.md"),
      versionedNotes,
      "utf8",
    );
    assert.equal(
      await resolveReleaseNotes({
        version: "0.1.0-beta.9",
        repoRoot: dir,
      }),
      versionedNotes,
    );

    // Draft body from GitHub releases takes precedence over versioned file.
    assert.equal(
      await resolveReleaseNotesFromReleases({
        version: "0.1.0-beta.9",
        releases: [{ draft: true, body: draftBody }],
        repoRoot: dir,
      }),
      draftBody,
    );

    // Empty draft falls back to versioned file; published release is refused.
    assert.equal(
      await resolveReleaseNotesFromReleases({
        version: "0.1.0-beta.9",
        releases: [{ draft: true, body: "  " }],
        repoRoot: dir,
      }),
      versionedNotes,
    );
    await assert.rejects(
      () =>
        resolveReleaseNotesFromReleases({
          version: "0.1.0-beta.9",
          releases: [{ draft: false, body: draftBody }],
          repoRoot: dir,
        }),
      /immutable/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("resolveAndExportReleaseNotes and prepareNativeRelease enforce validated notes", async () => {
  const dir = mkdtempSync(join(tmpdir(), "natsu-release-export-"));
  try {
    mkdirSync(join(dir, "docs/native"), { recursive: true });
    writeFileSync(
      join(dir, "docs/native/preview-release-notes.md"),
      "# Natsu 0.1.0-beta.6 · Native desktop (GPUI)\n\nStale\n",
      "utf8",
    );
    const draftBody = "# Natsu 0.1.0-beta.9\n\n- Exact draft notes\n";
    const releasesJson = join(dir, "releases.json");
    const outputFile = join(dir, "resolved.md");
    const githubEnv = join(dir, "github.env");
    writeFileSync(
      releasesJson,
      JSON.stringify([{ draft: true, body: draftBody }]),
      "utf8",
    );
    writeFileSync(githubEnv, "", "utf8");

    const resolved = await resolveAndExportReleaseNotes({
      outputPath: outputFile,
      releasesJsonPath: releasesJson,
      env: { NATSU_NATIVE_VERSION: "0.1.0-beta.9", GITHUB_ENV: githubEnv },
      repoRoot: dir,
    });
    assert.equal(resolved, draftBody);
    assert.equal(readFileSync(outputFile, "utf8"), draftBody);
    const envText = readFileSync(githubEnv, "utf8");
    const envMatch =
      /^NATIVE_RELEASE_NOTES<<(NATSU_RELEASE_NOTES_[0-9a-f]+)\n([\s\S]*)\n\1\n$/.exec(
        envText,
      );
    assert.ok(envMatch, `unexpected GITHUB_ENV format:\n${envText}`);
    assert.equal(envMatch[2], draftBody);

    // CLI fails cleanly with ::error:: when no draft and preview-release-notes.md is stale.
    const emptyReleases = join(dir, "empty-releases.json");
    writeFileSync(emptyReleases, "[]", "utf8");
    const scriptPath = fileURLToPath(
      new URL("./native-release.mjs", import.meta.url),
    );
    const cli = spawnSync(
      process.execPath,
      [
        scriptPath,
        "--resolve-notes",
        join(dir, "should-not-write.md"),
        "--releases-json",
        emptyReleases,
      ],
      {
        cwd: dir,
        encoding: "utf8",
        env: { ...process.env, NATSU_NATIVE_VERSION: "0.1.0-beta.9" },
      },
    );
    assert.notEqual(cli.status, 0);
    assert.match(cli.stdout, /^::error::.*0\.1\.0-beta\.9/);

    // prepareNativeRelease rejects missing/stale notes before invoking cargo signer.
    await assert.rejects(
      () =>
        prepareNativeRelease(dir, {
          NATSU_NATIVE_VERSION: "0.1.0-beta.9",
          NATSU_UPDATER_PRIVATE_KEY: "dummy-private-key",
          NATSU_UPDATER_PUBKEY: "dummy-pub-key",
          R2_PUBLIC_BASE_URL: "https://dl.example.test",
        }),
      /Missing release notes for 0\.1\.0-beta\.9/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("native-release.yml wires release_mode, isolates dry_run concurrency, and unifies release notes", () => {
  const workflowPath = fileURLToPath(
    new URL("../.github/workflows/native-release.yml", import.meta.url),
  );
  const workflow = readFileSync(workflowPath, "utf8").replace(/\r\n/g, "\n");

  // Inputs declare release_mode choices and preserve mark_latest.
  assert.match(workflow, /^\s+release_mode:\s*$/m);
  assert.match(workflow, /^\s+type:\s*choice\s*$/m);
  for (const mode of releaseModes) {
    assert.match(workflow, new RegExp(`^\\s+-\\s+${mode}\\s*$`, "m"));
  }
  assert.match(workflow, /^\s+mark_latest:\s*$/m);

  // Concurrency isolates dry_run per-ref from formal releases.
  assert.match(
    workflow,
    /^concurrency:\n\s+group:\s*\$\{\{\s*inputs\.release_mode == 'dry_run'.*github\.ref.*'natsu-native-release'\s*\}\}/m,
  );

  // Preflight passes NATSU_RELEASE_MODE and exports release_mode while keeping minimal permissions.
  const preflightJob = extractWorkflowJob(workflow, "preflight");
  assert.match(
    preflightJob,
    /^\s+release_mode:\s*\$\{\{\s*steps\.check\.outputs\.release_mode\s*\}\}$/m,
  );
  assert.match(
    preflightJob,
    /^\s+NATSU_RELEASE_MODE:\s*\$\{\{\s*inputs\.release_mode\s*\}\}$/m,
  );

  // Build, rpm, and host-packages never elevate permissions.
  for (const jobId of ["build", "rpm", "host-packages"]) {
    const job = extractWorkflowJob(workflow, jobId);
    assert.doesNotMatch(job, /\b(contents|id-token|attestations):\s*write\b/);
  }

  // Publish is skipped on dry_run, resolves notes before signing, never falls back to stale preview-release-notes.md,
  // and gates public release + R2 feed writes behind RELEASE_MODE == publish.
  const publishJob = extractWorkflowJob(workflow, "publish");
  assert.match(
    publishJob,
    /^\s+if:\s*needs\.preflight\.outputs\.release_mode != 'dry_run'\s*$/m,
  );
  assert.match(
    publishJob,
    /^\s+RELEASE_MODE:\s*\$\{\{\s*needs\.preflight\.outputs\.release_mode\s*\}\}$/m,
  );
  const resolveIdx = publishJob.indexOf(
    "node scripts/native-release.mjs --resolve-notes",
  );
  const signIdx = publishJob.indexOf(
    "node scripts/native-release.mjs native-dist",
  );
  assert.notEqual(resolveIdx, -1, "publish must resolve release notes");
  // gh rejects --slurp with --jq. Let jq collect the pages and propagate
  // gh failures even if a partial response is valid JSON.
  const lookup = publishJob.slice(
    publishJob.indexOf("- name: Resolve and validate release notes"),
    resolveIdx,
  );
  assert.match(lookup, /set -euo pipefail/);
  assert.match(
    lookup.replace(/\\\n\s*/g, ""),
    /gh api --paginate "repos\/\$GITHUB_REPOSITORY\/releases\?per_page=100" \| jq -s /,
  );
  assert.notEqual(signIdx, -1, "publish must sign native manifest");
  assert.ok(
    resolveIdx < signIdx,
    "publish must resolve release notes before signing latest.json",
  );
  assert.doesNotMatch(
    publishJob,
    /--notes-file\s+docs\/native\/preview-release-notes\.md/,
  );
  assert.match(
    publishJob,
    /if \[ "\$RELEASE_MODE" = publish \]; then[\s\S]*gh release edit "\$GITHUB_REF_NAME" --draft=false[\s\S]*stable\/latest\.json/,
  );
});

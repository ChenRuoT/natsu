import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { nativeManifest, nativeTargets } from "./native-release.mjs";
import {
  feedSecrets,
  passwordSecret,
  preflight,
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

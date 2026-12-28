import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { nativeManifest, nativeTargets } from "./native-release.mjs";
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

function extractWorkflowJob(workflow, jobId) {
  const lines = workflow.replace(/\r\n/g, "\n").split("\n");
  const start = lines.findIndex((line) => line === `  ${jobId}:`);
  assert.notEqual(start, -1, `expected job "${jobId}" in native-release.yml`);
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i += 1) {
    if (/^  [A-Za-z0-9_-]+:\s*$/.test(lines[i])) {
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
  assert.match(preflight, /GITHUB_REF_TYPE/);
  assert.match(preflight, /native-v\*/);
  assert.match(preflight, /releaseVersion/);
  assert.match(
    preflight,
    /gh release view "\$GITHUB_REF_NAME" --json isDraft --jq \.isDraft/,
  );
  for (const secret of [
    "NATSU_UPDATER_PRIVATE_KEY",
    "NATSU_UPDATER_PUBKEY",
    "R2_PUBLIC_BASE_URL",
    "R2_ACCOUNT_ID",
    "R2_BUCKET_NAME",
    "R2_ACCESS_KEY_ID",
    "R2_SECRET_ACCESS_KEY",
  ]) {
    assert.match(
      preflight,
      new RegExp(`secrets\\.${secret}\\s*!=\\s*''`),
      `preflight must check secrets.${secret}`,
    );
  }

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

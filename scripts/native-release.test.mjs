import assert from "node:assert/strict";
import { test } from "node:test";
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

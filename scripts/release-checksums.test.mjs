import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  generateChecksums,
  sha256File,
  writeChecksumsFile,
} from "./release-checksums.mjs";

const scriptPath = fileURLToPath(
  new URL("./release-checksums.mjs", import.meta.url),
);

test("generateChecksums emits sorted two-space GNU SHA-256 lines using basenames", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "natsu-release-checksums-"));
  t.after(() => rm(dir, { recursive: true, force: true }));

  const macosDir = join(dir, "macos");
  const linuxDir = join(dir, "linux");
  const winDir = join(dir, "windows");
  await mkdir(macosDir);
  await mkdir(linuxDir);
  await mkdir(winDir);

  const fixtures = [
    {
      path: join(winDir, "Natsu_0.2.0_x64-setup.exe"),
      data: "windows-installer",
    },
    {
      path: join(macosDir, "Natsu_0.2.0_aarch64.dmg"),
      data: "macos-arm64-dmg",
    },
    { path: join(linuxDir, "natsu_0.2.0_amd64.deb"), data: "linux-deb" },
  ];
  for (const fixture of fixtures) {
    await writeFile(fixture.path, fixture.data);
  }

  const content = await generateChecksums(fixtures.map((f) => f.path));
  const expected = [
    ["Natsu_0.2.0_aarch64.dmg", "macos-arm64-dmg"],
    ["Natsu_0.2.0_x64-setup.exe", "windows-installer"],
    ["natsu_0.2.0_amd64.deb", "linux-deb"],
  ]
    .map(
      ([name, data]) =>
        `${createHash("sha256").update(data).digest("hex")}  ${name}\n`,
    )
    .join("");

  assert.equal(content, expected);
});

test("generateChecksums rejects empty inputs, duplicate basenames, and directories", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "natsu-release-checksums-err-"));
  t.after(() => rm(dir, { recursive: true, force: true }));

  await assert.rejects(() => generateChecksums([]), /at least one file/);

  const a = join(dir, "a");
  const b = join(dir, "b");
  await mkdir(a);
  await mkdir(b);
  await writeFile(join(a, "Natsu.dmg"), "one");
  await writeFile(join(b, "Natsu.dmg"), "two");

  await assert.rejects(
    () => generateChecksums([join(a, "Natsu.dmg"), join(b, "Natsu.dmg")]),
    /Duplicate artifact filename: Natsu\.dmg/,
  );

  await assert.rejects(() => sha256File(a), /Not a regular file/);
  await assert.rejects(() => sha256File(join(dir, "missing.exe")), /ENOENT/);
});

test("CLI writes SHA256SUMS compatible with sha256sum and shasum", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "natsu-release-checksums-cli-"));
  t.after(() => rm(dir, { recursive: true, force: true }));

  const files = [
    "Natsu_0.2.0_aarch64.dmg",
    "Natsu_0.2.0_x64.dmg",
    "Natsu_0.2.0_amd64.AppImage",
    "natsu_0.2.0_amd64.deb",
    "natsu-0.2.0-1.el10.x86_64.rpm",
    "Natsu_0.2.0_x64-setup.exe",
  ];
  for (const name of files) {
    await writeFile(join(dir, name), `payload:${name}`);
  }

  const outputPath = join(dir, "SHA256SUMS");
  const cli = spawnSync(
    process.execPath,
    [
      scriptPath,
      "--output",
      outputPath,
      ...files.map((name) => join(dir, name)),
    ],
    { encoding: "utf8" },
  );
  assert.equal(cli.status, 0, cli.stderr);

  const manifest = await readFile(outputPath, "utf8");
  const lines = manifest.trimEnd().split("\n");
  assert.equal(lines.length, 6);
  for (const line of lines) {
    assert.match(line, /^[0-9a-f]{64} {2}\S+$/);
  }

  if (process.platform !== "win32") {
    const sha256sum = spawnSync("sha256sum", ["--check", "SHA256SUMS"], {
      cwd: dir,
      encoding: "utf8",
    });
    if (!sha256sum.error) {
      assert.equal(sha256sum.status, 0, sha256sum.stderr);
    }

    const shasum = spawnSync("shasum", ["-a", "256", "-c", "SHA256SUMS"], {
      cwd: dir,
      encoding: "utf8",
    });
    if (!shasum.error) {
      assert.equal(shasum.status, 0, shasum.stderr);
    }
  }
});

test("CLI fails cleanly on missing arguments", () => {
  const missingOutput = spawnSync(process.execPath, [scriptPath], {
    encoding: "utf8",
  });
  assert.notEqual(missingOutput.status, 0);
  assert.match(missingOutput.stderr, /Usage:/);

  const missingFiles = spawnSync(
    process.execPath,
    [scriptPath, "--output", "SHA256SUMS"],
    { encoding: "utf8" },
  );
  assert.notEqual(missingFiles.status, 0);
  assert.match(missingFiles.stderr, /Usage:/);
});

test("writeChecksumsFile requires an output path", async () => {
  await assert.rejects(() => writeChecksumsFile("", []), /output path/);
});

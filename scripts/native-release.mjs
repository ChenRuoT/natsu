import { spawnSync } from "node:child_process";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { appId, releaseVersion } from "./package-native.mjs";

/** The update channel; app_update::CHANNEL in natsu-core must match. */
export const channel = "stable";

export const nativeTargets = [
  "darwin-aarch64-app",
  "darwin-x86_64-app",
  "windows-x86_64-nsis",
  "linux-x86_64-appimage",
  "linux-x86_64-deb",
  "linux-x86_64-rpm",
];
export function nativeManifest({ version, baseUrl, artifacts, notes = "" }) {
  releaseVersion(version);
  const base = new URL(baseUrl);
  if (
    base.protocol !== "https:" ||
    base.username ||
    base.password ||
    base.search ||
    base.hash
  )
    throw new Error(
      "The native download base must be an HTTPS URL without credentials, query or fragment",
    );
  const platforms = {};
  for (const artifact of artifacts) {
    if (
      basename(artifact.filename) !== artifact.filename ||
      artifact.filename.includes("\\")
    )
      throw new Error("An artifact must be a plain filename");
    if (!artifact.target) continue;
    if (!nativeTargets.includes(artifact.target) || platforms[artifact.target])
      throw new Error(
        `Duplicate or unexpected native target: ${artifact.target}`,
      );
    if (!artifact.signature?.trim())
      throw new Error(`Missing signature for ${artifact.target}`);
    platforms[artifact.target] = {
      url: `${base.href.replace(/\/$/, "")}/${channel}/${version}/${encodeURIComponent(artifact.filename)}`,
      signature: artifact.signature.trim(),
    };
  }
  for (const target of nativeTargets)
    if (!platforms[target])
      throw new Error(`Missing native package: ${target}`);
  return {
    app_id: appId,
    channel,
    version,
    notes,
    platforms,
  };
}

export async function prepareNativeRelease(directory, env = process.env) {
  const version = env.NATSU_NATIVE_VERSION;
  releaseVersion(version);
  if (!env.NATSU_UPDATER_PRIVATE_KEY || !env.NATSU_UPDATER_PUBKEY)
    throw new Error("The update signing key and public key are required");
  directory = resolve(directory);
  const records = [];
  const files = [];
  // crates/natsu-core/examples/sign_native_update.rs writes `<file>.sig`.
  const sign = (filenames) => {
    const result = spawnSync(
      "cargo",
      [
        "run",
        "--locked",
        "--manifest-path",
        "crates/natsu-gpui/Cargo.toml",
        "-p",
        "natsu-core",
        "--example",
        "sign_native_update",
        "--profile",
        "native-dev",
        "--",
        ...filenames,
      ],
      { env, stdio: ["ignore", "inherit", "inherit"] },
    );
    if (result.error || result.status !== 0)
      throw new Error("Could not sign the update packages");
  };
  const signatureOf = async (filename) =>
    (await readFile(`${filename}.sig`, "utf8")).trim();
  for (const metadata of (await readdir(directory)).filter((name) =>
    /^artifacts-.*\.json$/.test(name),
  )) {
    for (const record of JSON.parse(
      await readFile(join(directory, metadata), "utf8"),
    )) {
      if (
        basename(record.filename) !== record.filename ||
        record.filename.includes("\\")
      )
        throw new Error("Invalid artifact filename");
      if (files.includes(record.filename))
        throw new Error(`Duplicate native artifact: ${record.filename}`);
      files.push(record.filename);
      if (record.target) files.push(`${record.filename}.sig`);
      records.push(record);
    }
  }
  const packages = records.filter((record) => record.target);
  if (!packages.length) throw new Error("No native update packages to sign");
  sign(packages.map((record) => join(directory, record.filename)));
  for (const record of packages)
    record.signature = await signatureOf(join(directory, record.filename));
  const manifest = nativeManifest({
    version,
    baseUrl: env.R2_PUBLIC_BASE_URL,
    artifacts: records,
    notes:
      env.NATIVE_RELEASE_NOTES ||
      (await readFile("docs/native/preview-release-notes.md", "utf8")),
  });
  const payload = Buffer.from(JSON.stringify(manifest));
  const payloadPath = join(directory, "native-manifest.payload");
  await writeFile(payloadPath, payload);
  sign([payloadPath]);
  const signature = await signatureOf(payloadPath);
  await writeFile(
    join(directory, "latest.json"),
    JSON.stringify({ payload: payload.toString("base64"), signature }),
  );
  await writeFile(join(directory, "release-files.json"), JSON.stringify(files));
  return files;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  await prepareNativeRelease(process.argv[2]);
}

import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { appendFile, readdir, readFile, writeFile } from "node:fs/promises";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { appId, releaseVersion } from "./package-native.mjs";

/** The update channel; app_update::CHANNEL in natsu-core must match. */
export const channel = "stable";

export const defaultPreviewNotesPath = "docs/native/preview-release-notes.md";
export const versionedNotesDir = "docs/native/releases";

export const nativeTargets = [
  "darwin-aarch64-app",
  "darwin-x86_64-app",
  "windows-x86_64-nsis",
  "linux-x86_64-appimage",
  "linux-x86_64-deb",
  "linux-x86_64-rpm",
];

function firstNonEmptyLine(markdown) {
  return markdown
    .replace(/^\uFEFF/, "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line.length > 0);
}

/** Checks that the first Markdown H1 heading explicitly names the exact version. */
export function headingMatchesVersion(markdown, version) {
  if (typeof markdown !== "string") return false;
  const heading = firstNonEmptyLine(markdown);
  if (!heading || !heading.startsWith("# ")) return false;
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const pattern = new RegExp(
    `(?<![0-9A-Za-z.-])(?:(?:native-)?v)?${escaped}(?![0-9A-Za-z.-])`,
  );
  return pattern.test(heading);
}

async function readIfPresent(filePath) {
  try {
    return await readFile(filePath, "utf8");
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

/**
 * Resolves release notes in priority order:
 * 1. Explicit non-empty `notes` (e.g. GitHub draft body / NATIVE_RELEASE_NOTES).
 * 2. Versioned file `docs/native/releases/<version>.md`.
 * 3. `docs/native/preview-release-notes.md` only when its H1 heading matches `version`.
 */
export async function resolveReleaseNotes({
  version,
  notes,
  notesFile = defaultPreviewNotesPath,
  repoRoot = ".",
} = {}) {
  releaseVersion(version);
  if (typeof notes === "string" && notes.trim().length > 0) return notes;

  const versionedRelative = join(versionedNotesDir, `${version}.md`);
  const versionedContent = await readIfPresent(
    resolve(repoRoot, versionedRelative),
  );
  if (versionedContent !== null && versionedContent.trim().length > 0) {
    return versionedContent;
  }

  const previewContent = await readIfPresent(resolve(repoRoot, notesFile));
  if (
    previewContent !== null &&
    previewContent.trim().length > 0 &&
    headingMatchesVersion(previewContent, version)
  ) {
    return previewContent;
  }

  const staleHeading = previewContent
    ? firstNonEmptyLine(previewContent)
    : null;
  const staleDetail = staleHeading
    ? ` Found stale ${notesFile} heading: "${staleHeading}".`
    : "";
  throw new Error(
    `Missing release notes for ${version}.${staleDetail} Create a non-empty draft GitHub release for native-v${version}, add ${versionedNotesDir}/${version}.md, or update ${notesFile} so its heading includes ${version}.`,
  );
}

/**
 * Resolves release notes from the tag's GitHub release list (from `gh api`),
 * enforcing published release immutability and falling back to repo notes.
 */
export async function resolveReleaseNotesFromReleases({
  version,
  releases = [],
  notes,
  notesFile = defaultPreviewNotesPath,
  repoRoot = ".",
} = {}) {
  if (!Array.isArray(releases))
    throw new Error("Expected GitHub releases list to be a JSON array");
  if (releases.some((release) => release?.draft !== true))
    throw new Error("Published releases are immutable. Use a new tag.");
  const draft = releases.find(
    (release) =>
      release?.draft === true &&
      typeof release.body === "string" &&
      release.body.trim().length > 0,
  );
  return resolveReleaseNotes({
    version,
    notes: draft ? draft.body : notes,
    notesFile,
    repoRoot,
  });
}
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
  const notes = await resolveReleaseNotes({
    version,
    notes: env.NATIVE_RELEASE_NOTES,
  });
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
    notes,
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

export async function resolveAndExportReleaseNotes({
  outputPath,
  releasesJsonPath,
  env = process.env,
  repoRoot = ".",
} = {}) {
  const version = env.NATSU_NATIVE_VERSION;
  const releases = releasesJsonPath
    ? JSON.parse(await readFile(releasesJsonPath, "utf8"))
    : [];
  const notes = await resolveReleaseNotesFromReleases({
    version,
    releases,
    notes: env.NATIVE_RELEASE_NOTES,
    repoRoot,
  });
  if (outputPath) await writeFile(outputPath, notes, "utf8");
  if (env.GITHUB_ENV) {
    const delimiter = `NATSU_RELEASE_NOTES_${randomUUID().replace(/-/g, "")}`;
    await appendFile(
      env.GITHUB_ENV,
      `NATIVE_RELEASE_NOTES<<${delimiter}\n${notes}\n${delimiter}\n`,
      "utf8",
    );
  }
  return notes;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  if (process.argv[2] === "--resolve-notes") {
    const outputPath = process.argv[3];
    const releasesFlagIdx = process.argv.indexOf("--releases-json");
    const releasesJsonPath =
      releasesFlagIdx !== -1 ? process.argv[releasesFlagIdx + 1] : undefined;
    try {
      await resolveAndExportReleaseNotes({ outputPath, releasesJsonPath });
    } catch (error) {
      console.log(`::error::${error.message.replace(/\s*\r?\n\s*/g, " ")}`);
      process.exitCode = 1;
    }
  } else {
    await prepareNativeRelease(process.argv[2]);
  }
}

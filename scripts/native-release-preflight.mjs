// Checks a native release before any build starts: the tag, the version, that
// the release is not published yet, and which update secrets are configured.
// Used by the preflight job of .github/workflows/native-release.yml.
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { releaseVersion } from "./package-native.mjs";

/** The signed update feed needs every one of these. */
export const feedSecrets = [
  "NATSU_UPDATER_PRIVATE_KEY",
  "NATSU_UPDATER_PUBKEY",
  "R2_PUBLIC_BASE_URL",
  "R2_ACCOUNT_ID",
  "R2_BUCKET_NAME",
  "R2_ACCESS_KEY_ID",
  "R2_SECRET_ACCESS_KEY",
];
/** Optional: a signing key can be stored without a password. */
export const passwordSecret = "NATSU_UPDATER_PRIVATE_KEY_PASSWORD";

const tagPrefix = "native-v";
export const releaseModes = ["dry_run", "draft_only", "publish"];
const maxWindowsVersionPart = 65535;

export function parseReleaseMode(value) {
  const mode = value === undefined ? "publish" : value;
  if (!releaseModes.includes(mode))
    throw new Error(
      `Expected NATSU_RELEASE_MODE to be one of ${releaseModes.join(", ")}, got '${mode}'`,
    );
  return mode;
}

export function dryRunVersion(runNumber) {
  const raw = String(runNumber ?? "").trim();
  let sequence = 0;
  if (/^\d+$/.test(raw)) {
    const parsed = Number(raw);
    sequence =
      parsed > maxWindowsVersionPart
        ? ((parsed - 1) % maxWindowsVersionPart) + 1
        : parsed;
  }
  return releaseVersion(`0.0.0-preview.${sequence}`).version;
}

// The workflow passes only whether a secret is set (HAS_<name>), never its
// value, so nothing here can print one.
function isConfigured(name, env) {
  const value = env[`HAS_${name}`];
  if (value !== "true" && value !== "false")
    throw new Error(`Expected HAS_${name} to be "true" or "false"`);
  return value === "true";
}

/** All secrets turn the feed on, none turns it off, and a partial set fails. */
export function feedStatus(env) {
  const missing = feedSecrets.filter((name) => !isConfigured(name, env));
  const hasPassword = isConfigured(passwordSecret, env);
  if (!missing.length) return { enabled: true, annotation: null };
  if (missing.length < feedSecrets.length)
    throw new Error(
      `Only some of the update feed secrets are configured. Missing: ${missing.join(", ")}. Add them, or remove the others to release without an update feed.`,
    );
  return {
    enabled: false,
    annotation: hasPassword
      ? `::warning::${passwordSecret} is configured without any of the secrets the update feed needs, so it is ignored; releasing installers without an update feed.`
      : "::notice::No update feed secrets are configured; releasing installers without an update feed.",
  };
}

function runGh(args, env) {
  return spawnSync("gh", args, { encoding: "utf8", env });
}

/** "published", "draft", or "none" when this token sees no release for the tag. */
export function releaseState(tag, env, gh = runGh) {
  // Not `gh release view`: it can report "release not found" when one of its
  // two lookups failed. The list either succeeds or fails.
  const result = gh(
    [
      "api",
      "--paginate",
      `repos/${env.GITHUB_REPOSITORY}/releases?per_page=100`,
      "--jq",
      ".[] | [.tag_name, .draft] | @tsv",
    ],
    env,
  );
  if (result.error || result.status !== 0)
    throw new Error(
      `Could not read the GitHub releases: ${(result.error?.message ?? result.stderr ?? "").trim()}`,
    );
  const states = result.stdout
    .split(/\r?\n/)
    .map((line) => line.split("\t"))
    .filter(([name]) => name === tag)
    .map(([, draft]) => draft);
  if (!states.length) return "none";
  return states.every((draft) => draft === "true") ? "draft" : "published";
}

export function preflight(env, gh = runGh) {
  const mode = parseReleaseMode(env.NATSU_RELEASE_MODE);
  if (mode === "dry_run") {
    const version = dryRunVersion(env.GITHUB_RUN_NUMBER);
    return {
      mode,
      version,
      feed: {
        enabled: false,
        annotation:
          "::notice::Dry-run mode; skipping update feed signing, GitHub release writes, and R2 uploads.",
      },
      state: "skipped",
    };
  }
  const tag = env.GITHUB_REF_NAME ?? "";
  if (env.GITHUB_REF_TYPE !== "tag" || !tag.startsWith(tagPrefix))
    throw new Error(
      `Run the release from a ${tagPrefix}* tag, not from ${env.GITHUB_REF_TYPE} '${tag}'`,
    );
  const { version } = releaseVersion(tag.slice(tagPrefix.length));
  const feed = feedStatus(env);
  const state = releaseState(tag, env, gh);
  if (state === "published")
    throw new Error("Published releases are immutable. Use a new tag.");
  return { mode, version, feed, state };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  try {
    const { mode, version, feed, state } = preflight(process.env);
    if (feed.annotation) console.log(feed.annotation);
    if (mode === "dry_run") {
      console.log(
        `Dry-run packaging for ${version} from ${process.env.GITHUB_REF_TYPE ?? "ref"} '${process.env.GITHUB_REF_NAME ?? ""}'.`,
      );
    } else {
      // The job's read-only token does not see drafts; publish looks again.
      console.log(
        state === "draft"
          ? `The draft release for ${version} will be completed (${mode}).`
          : `No published release for ${version} (${mode}). A draft, if there is one, is not visible to this job.`,
      );
    }
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `version=${version}\nfeed_enabled=${feed.enabled}\nrelease_mode=${mode}\n`,
    );
  } catch (error) {
    // One line, so the whole message is part of the annotation.
    console.log(`::error::${error.message.replace(/\s*\r?\n\s*/g, " ")}`);
    process.exitCode = 1;
  }
}

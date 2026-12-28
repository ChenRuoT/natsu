import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const MAX_TIMEOUT_MINUTES = 90;
const REPO_ROOT = fileURLToPath(new URL("..", import.meta.url));
const WORKFLOWS_DIR = path.join(REPO_ROOT, ".github", "workflows");

function leadingSpaces(line) {
  let count = 0;
  while (count < line.length && line[count] === " ") {
    count += 1;
  }
  return count;
}

function stripInlineComment(value) {
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < value.length; i += 1) {
    const ch = value[i];
    if (ch === "'" && !inDouble) {
      inSingle = !inSingle;
    } else if (ch === '"' && !inSingle) {
      inDouble = !inDouble;
    } else if (
      ch === "#" &&
      !inSingle &&
      !inDouble &&
      (i === 0 || /\s/.test(value[i - 1]))
    ) {
      return value.slice(0, i).trim();
    }
  }
  return value.trim();
}

function startsBlockScalar(rawValue) {
  const cleaned = stripInlineComment(rawValue);
  return /^[|>][+-]?\d*$/.test(cleaned);
}

/**
 * Extracts job definitions under top-level `jobs:` from a GitHub Actions
 * workflow YAML file without third-party dependencies.
 */
function parseWorkflowJobs(yamlText) {
  const lines = yamlText.split(/\r?\n/);
  const jobs = [];

  let inJobs = false;
  let jobIndent = null;
  let currentJob = null;
  let propIndent = null;
  let blockScalarIndent = null;

  for (const line of lines) {
    const trimmed = line.trim();

    if (blockScalarIndent !== null) {
      if (trimmed === "" || leadingSpaces(line) > blockScalarIndent) {
        continue;
      }
      blockScalarIndent = null;
    }

    if (trimmed === "" || trimmed.startsWith("#")) {
      continue;
    }

    const indent = leadingSpaces(line);

    if (!inJobs) {
      if (indent === 0 && /^jobs\s*:/.test(trimmed)) {
        inJobs = true;
      } else {
        const colonIdx = trimmed.indexOf(":");
        if (colonIdx !== -1 && startsBlockScalar(trimmed.slice(colonIdx + 1))) {
          blockScalarIndent = indent;
        }
      }
      continue;
    }

    if (indent === 0) {
      break;
    }

    if (jobIndent === null) {
      jobIndent = indent;
    }

    if (indent === jobIndent) {
      const match = trimmed.match(/^([A-Za-z0-9_-]+)\s*:/);
      if (match) {
        currentJob = {
          id: match[1],
          hasRunsOn: false,
          hasUses: false,
          timeoutRaw: undefined,
        };
        propIndent = null;
        jobs.push(currentJob);
      }
      continue;
    }

    if (!currentJob || indent < jobIndent) {
      continue;
    }

    if (propIndent === null) {
      propIndent = indent;
    }

    if (indent === propIndent) {
      const keyMatch = trimmed.match(/^([A-Za-z0-9_-]+)\s*:(.*)$/);
      if (keyMatch) {
        const [, key, rawRest] = keyMatch;
        const value = stripInlineComment(rawRest);
        if (key === "runs-on") {
          currentJob.hasRunsOn = true;
        } else if (key === "uses") {
          currentJob.hasUses = true;
        } else if (key === "timeout-minutes") {
          currentJob.timeoutRaw = value;
        }
        if (startsBlockScalar(rawRest)) {
          blockScalarIndent = indent;
        }
      }
      continue;
    }

    // Track block scalars inside nested sections (e.g. step `run: |`) so
    // arbitrary script contents are never mistaken for YAML keys.
    const nestedColon = trimmed.indexOf(":");
    if (
      nestedColon !== -1 &&
      startsBlockScalar(trimmed.slice(nestedColon + 1))
    ) {
      blockScalarIndent = indent;
    }
  }

  return jobs;
}

/**
 * Validates that every runner job (`runs-on`) in a workflow defines a positive
 * integer `timeout-minutes` of at most MAX_TIMEOUT_MINUTES, while skipping
 * reusable workflow call jobs (`uses` without `runs-on`).
 */
function validateWorkflowTimeouts(
  workflowName,
  yamlText,
  maxTimeoutMinutes = MAX_TIMEOUT_MINUTES,
) {
  const jobs = parseWorkflowJobs(yamlText);
  const errors = [];
  let runnerJobs = 0;
  let skippedReusableJobs = 0;

  if (jobs.length === 0) {
    errors.push(`${workflowName}: no jobs found under top-level "jobs:"`);
    return { errors, runnerJobs, skippedReusableJobs };
  }

  for (const job of jobs) {
    if (!job.hasRunsOn) {
      if (job.hasUses) {
        skippedReusableJobs += 1;
        if (job.timeoutRaw !== undefined) {
          errors.push(
            `${workflowName} job "${job.id}": reusable workflow call ("uses:") must not set timeout-minutes`,
          );
        }
      }
      continue;
    }

    runnerJobs += 1;
    if (job.timeoutRaw === undefined || job.timeoutRaw === "") {
      errors.push(
        `${workflowName} job "${job.id}": missing required timeout-minutes (must be a positive integer <= ${maxTimeoutMinutes})`,
      );
      continue;
    }

    if (!/^-?\d+$/.test(job.timeoutRaw)) {
      errors.push(
        `${workflowName} job "${job.id}": timeout-minutes must be a positive integer <= ${maxTimeoutMinutes}, got "${job.timeoutRaw}"`,
      );
      continue;
    }

    const minutes = Number(job.timeoutRaw);
    if (!Number.isSafeInteger(minutes) || minutes <= 0) {
      errors.push(
        `${workflowName} job "${job.id}": timeout-minutes must be a positive integer (> 0), got ${job.timeoutRaw}`,
      );
      continue;
    }

    if (minutes > maxTimeoutMinutes) {
      errors.push(
        `${workflowName} job "${job.id}": timeout-minutes ${minutes} exceeds maximum allowed ${maxTimeoutMinutes}`,
      );
    }
  }

  return { errors, runnerJobs, skippedReusableJobs };
}

test("all .github/workflows/*.yml runner jobs declare calibrated timeout-minutes <= 90", () => {
  const workflowFiles = readdirSync(WORKFLOWS_DIR)
    .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
    .sort();

  assert.ok(
    workflowFiles.length > 0,
    "expected at least one workflow file in .github/workflows/",
  );

  const allErrors = [];
  let totalRunnerJobs = 0;
  let totalReusableJobs = 0;

  for (const file of workflowFiles) {
    const content = readFileSync(path.join(WORKFLOWS_DIR, file), "utf8");
    const result = validateWorkflowTimeouts(
      `.github/workflows/${file}`,
      content,
    );
    allErrors.push(...result.errors);
    totalRunnerJobs += result.runnerJobs;
    totalReusableJobs += result.skippedReusableJobs;
  }

  assert.deepEqual(allErrors, [], allErrors.join("\n"));
  assert.ok(
    totalRunnerJobs >= 20,
    `expected >= 20 runner jobs, got ${totalRunnerJobs}`,
  );
  assert.ok(
    totalReusableJobs >= 1,
    `expected reusable workflow call job to be skipped, got ${totalReusableJobs}`,
  );
});

test("fails with a clear error when a runner job omits timeout-minutes", () => {
  const yaml = `
name: Sample
jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
`;
  const result = validateWorkflowTimeouts("sample.yml", yaml);
  assert.equal(result.errors.length, 1);
  assert.match(result.errors[0], /sample\.yml job "build"/);
  assert.match(result.errors[0], /missing required timeout-minutes/);
});

test("fails with a clear error when timeout-minutes is non-positive or non-integer", () => {
  const yaml = `
name: Sample
jobs:
  zero-job:
    runs-on: ubuntu-latest
    timeout-minutes: 0
    steps: []
  negative-job:
    runs-on: ubuntu-latest
    timeout-minutes: -10
    steps: []
  float-job:
    runs-on: ubuntu-latest
    timeout-minutes: 12.5
    steps: []
  expr-job:
    runs-on: ubuntu-latest
    timeout-minutes: abc
    steps: []
`;
  const result = validateWorkflowTimeouts("sample.yml", yaml);
  assert.equal(result.errors.length, 4);
  assert.match(result.errors[0], /job "zero-job".*positive integer/);
  assert.match(result.errors[1], /job "negative-job".*positive integer/);
  assert.match(result.errors[2], /job "float-job".*positive integer/);
  assert.match(result.errors[3], /job "expr-job".*positive integer/);
});

test("fails with a clear error when timeout-minutes exceeds 90 minutes", () => {
  const yaml = `
name: Sample
jobs:
  slow-job:
    runs-on: macos-latest
    timeout-minutes: 91
    steps: []
`;
  const result = validateWorkflowTimeouts("sample.yml", yaml);
  assert.equal(result.errors.length, 1);
  assert.match(result.errors[0], /sample\.yml job "slow-job"/);
  assert.match(result.errors[0], /exceeds maximum allowed 90/);
});

test("skips reusable workflow calls using uses without runs-on and ignores step-level keys", () => {
  const yaml = `
name: Release
jobs:
  host-packages:
    name: Host archives
    uses: ./.github/workflows/host-packages.yml

  publish:
    runs-on: ubuntu-latest
    timeout-minutes: 30 # inline comment
    steps:
      - uses: actions/checkout@v4
        timeout-minutes: 5
      - run: |
          jobs:
            fake:
              runs-on: ubuntu-latest
`;
  const result = validateWorkflowTimeouts("release.yml", yaml);
  assert.deepEqual(result.errors, []);
  assert.equal(result.runnerJobs, 1);
  assert.equal(result.skippedReusableJobs, 1);
});

test("rejects timeout-minutes on a reusable workflow call job", () => {
  const yaml = `
name: Release
jobs:
  host-packages:
    uses: ./.github/workflows/host-packages.yml
    timeout-minutes: 30
`;
  const result = validateWorkflowTimeouts("release.yml", yaml);
  assert.equal(result.errors.length, 1);
  assert.match(
    result.errors[0],
    /reusable workflow call.*must not set timeout-minutes/,
  );
});

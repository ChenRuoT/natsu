import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  formatMarkdownSummary,
  parseJunitXml,
  summarizeJunitReport,
} from "./nextest-junit-summary.mjs";

const SCRIPT_PATH = fileURLToPath(
  new URL("./nextest-junit-summary.mjs", import.meta.url),
);

test("parseJunitXml counts passed, flaky, failed, and skipped testcases", () => {
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-ci" tests="4" failures="1" errors="0">
  <testsuite name="natsu-core" tests="4" failures="1" errors="0">
    <testcase name="passing_test" classname="natsu-core::store" time="0.012"/>
    <testcase name="flaky_test" classname="natsu-core::worktree" time="0.321">
      <flakyFailure type="test failure" message="assertion failed: elapsed &lt; 200ms">stack trace</flakyFailure>
    </testcase>
    <testcase name="broken_test" classname="natsu-core::git" time="0.050">
      <rerunFailure type="test failure" message="attempt 1 failed"/>
      <failure type="test failure" message="expected &quot;a&quot; &amp; &quot;b&quot;"/>
      <system-out><![CDATA[<flakyFailure message="noise"/>]]></system-out>
    </testcase>
    <testcase name="ignored_test" classname="natsu-core::opt" time="0.000">
      <skipped/>
    </testcase>
  </testsuite>
</testsuites>`;

  const result = parseJunitXml(xml);
  assert.equal(result.total, 4);
  assert.equal(result.retries, 2);
  assert.equal(result.passed, 2);
  assert.equal(result.skipped, 1);
  assert.deepEqual(result.flaky, [
    {
      name: "natsu-core::worktree::flaky_test",
      retries: 1,
      detail: "assertion failed: elapsed < 200ms",
    },
  ]);
  assert.deepEqual(result.failed, [
    {
      name: "natsu-core::git::broken_test",
      retries: 1,
      detail: 'expected "a" & "b"',
    },
  ]);

  const md = formatMarkdownSummary(result, "Core (windows-latest)");
  assert.match(md, /\*\*Retries\*\*: 2/);
  assert.match(md, /### Core \(windows-latest\) — JUnit Summary/);
  assert.match(
    md,
    /\*\*Total\*\*: 4 \| \*\*Passed\*\*: 2 \| \*\*Flaky \(passed on retry\)\*\*: 1 \| \*\*Failed\*\*: 1 \| \*\*Skipped\*\*: 1/,
  );
  assert.match(md, /#### Flaky tests \(passed on retry\)/);
  assert.match(
    md,
    /`natsu-core::worktree::flaky_test` — assertion failed: elapsed < 200ms/,
  );
  assert.match(md, /#### Failed tests/);
  assert.match(md, /`natsu-core::git::broken_test` — expected "a" & "b"/);
});

test("parseJunitXml ignores failure-like tags inside system-out and CDATA", () => {
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-ci" tests="1" failures="0">
  <testsuite name="natsu-gpui" tests="1" failures="0">
    <testcase name="clean_test" classname="natsu-gpui::runtime" time="0.010">
      <system-out><failure message="printed in stdout"/></system-out>
      <system-err><![CDATA[<flakyFailure message="printed in stderr"/>]]></system-err>
    </testcase>
  </testsuite>
</testsuites>`;

  const result = parseJunitXml(xml);
  assert.equal(result.total, 1);
  assert.equal(result.passed, 1);
  assert.deepEqual(result.flaky, []);
  assert.deepEqual(result.failed, []);
});

test("summarizeJunitReport exits quietly when report file is missing", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "natsu-junit-missing-"));
  try {
    const missingXml = path.join(dir, "junit.xml");
    const summaryFile = path.join(dir, "summary.md");
    const result = summarizeJunitReport(missingXml, {
      label: "Core (ubuntu-latest)",
      summaryFile,
    });
    assert.equal(result, null);

    // CLI invocation should also exit 0 without creating summaryFile.
    execFileSync(
      process.execPath,
      [SCRIPT_PATH, missingXml, "Core (ubuntu-latest)"],
      {
        env: { ...process.env, GITHUB_STEP_SUMMARY: summaryFile },
        stdio: "pipe",
      },
    );
    assert.throws(() => readFileSync(summaryFile, "utf8"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("CLI appends Markdown summary to GITHUB_STEP_SUMMARY when report exists", () => {
  const dir = mkdtempSync(path.join(tmpdir(), "natsu-junit-summary-"));
  try {
    const xmlPath = path.join(dir, "junit.xml");
    const summaryFile = path.join(dir, "summary.md");
    writeFileSync(
      xmlPath,
      `<testsuites name="nextest-ci"><testsuite name="s"><testcase name="ok_test" classname="c"/></testsuite></testsuites>`,
      "utf8",
    );
    execFileSync(
      process.execPath,
      [SCRIPT_PATH, xmlPath, "Natsu GPUI (Linux)"],
      {
        env: { ...process.env, GITHUB_STEP_SUMMARY: summaryFile },
        stdio: "pipe",
      },
    );
    const written = readFileSync(summaryFile, "utf8");
    assert.match(written, /### Natsu GPUI \(Linux\) — JUnit Summary/);
    assert.match(written, /\*\*Total\*\*: 1 \| \*\*Passed\*\*: 1/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("nextest defaults to zero retries and requires documented exact CI exceptions", () => {
  const config = readFileSync(
    new URL("../.config/nextest.toml", import.meta.url),
    "utf8",
  );
  const defaults = [];
  for (const block of config.split(/(?=^[ \t]*\[)/m)) {
    const section = block.trim().split(/\r?\n/, 1)[0];
    if (!/^\s*retries\s*=/m.test(block)) continue;
    if (section === "[profile.default]" || section === "[profile.ci]") {
      assert.match(block, /^\s*retries\s*=\s*0\s*$/m);
      defaults.push(section);
      continue;
    }
    assert.equal(section, "[[profile.ci.overrides]]");
    const reason = block.match(/^# Reason: (\S.*)$/m)?.[1] ?? "";
    assert.match(reason, /^\S.+\shttps:\/\//);
    assert.ok(new Set(reason.match(/https:\/\/\S+/g)).size >= 2);
    assert.match(
      block,
      /^filter = 'binary_id\(=[\w:.-]+\) and test\(=[\w:.-]+\)'$/m,
    );
    assert.match(block, /^retries = 1$/m);
  }
  assert.deepEqual(defaults, ["[profile.default]", "[profile.ci]"]);
});

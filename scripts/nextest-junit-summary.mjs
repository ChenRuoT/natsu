#!/usr/bin/env node
// Parses a cargo-nextest JUnit XML report and appends a concise Markdown
// summary of failed and retried (flaky) test cases to $GITHUB_STEP_SUMMARY.
// Exits 0 silently if the report file does not exist (e.g. when an earlier
// formatting, clippy, or compilation step failed before nextest ran).

import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const DEFAULT_REPORT_PATH = "crates/natsu-gpui/target/nextest/ci/junit.xml";

export function decodeXmlEntities(text) {
  if (!text) return "";
  return text
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex) =>
      String.fromCodePoint(Number.parseInt(hex, 16)),
    )
    .replace(/&#(\d+);/g, (_, dec) =>
      String.fromCodePoint(Number.parseInt(dec, 10)),
    )
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

function parseAttributes(attrString) {
  const attrs = {};
  const attrRe = /([A-Za-z_][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  for (const match of attrString.matchAll(attrRe)) {
    attrs[match[1]] = decodeXmlEntities(match[2] ?? match[3] ?? "");
  }
  return attrs;
}

function stripNonStructuralContent(body) {
  return body
    .replace(/<!\[CDATA\[[\s\S]*?\]\]>/g, "")
    .replace(/<system-out\b[^>]*>[\s\S]*?<\/system-out>/g, "")
    .replace(/<system-err\b[^>]*>[\s\S]*?<\/system-err>/g, "");
}

function extractFirstTagDetail(body, tagNames) {
  const pattern = new RegExp(
    `<(${tagNames.join("|")})\\b([^>]*?)(?:\\/>|>([\\s\\S]*?)<\\/\\1>)`,
  );
  const match = body.match(pattern);
  if (!match) return null;
  const attrs = parseAttributes(match[2] ?? "");
  const type = attrs.type || "";
  const message = attrs.message || "";
  const firstLine = (message || type).split(/\r?\n/, 1)[0].trim();
  return { tag: match[1], type, message: firstLine };
}

export function parseJunitXml(xmlText) {
  const summary = {
    total: 0,
    retries: 0,
    passed: 0,
    flaky: [],
    failed: [],
    skipped: 0,
  };

  const testcaseRe = /<testcase\b([^>]*?)(?:\/>|>([\s\S]*?)<\/testcase>)/g;
  for (const match of xmlText.matchAll(testcaseRe)) {
    const attrs = parseAttributes(match[1] ?? "");
    const rawBody = match[2] ?? "";
    const body = stripNonStructuralContent(rawBody);
    const classname = attrs.classname || "";
    const name = attrs.name || "(unnamed)";
    const fullName = classname ? `${classname}::${name}` : name;

    summary.total += 1;
    // nextest emits flaky* for recovered failures and rerun* for exhausted retries.
    const retries =
      body.match(/<(?:flaky|rerun)(?:Failure|Error)\b/g)?.length ?? 0;
    summary.retries += retries;

    const failure = extractFirstTagDetail(body, ["failure", "error"]);
    if (failure) {
      summary.failed.push({
        name: fullName,
        retries,
        detail: failure.message,
      });
      continue;
    }

    const flaky = extractFirstTagDetail(body, ["flakyFailure", "flakyError"]);
    if (flaky) {
      summary.flaky.push({
        name: fullName,
        retries,
        detail: flaky.message,
      });
      summary.passed += 1;
      continue;
    }

    if (/<skipped\b/.test(body)) {
      summary.skipped += 1;
      continue;
    }

    summary.passed += 1;
  }

  return summary;
}

function escapeInlineCode(text) {
  return text.replace(/`/g, "\\`");
}

export function formatMarkdownSummary(summary, label = "nextest") {
  const lines = [
    `### ${label} — JUnit Summary`,
    "",
    `- **Total**: ${summary.total} | **Passed**: ${summary.passed} | **Flaky (passed on retry)**: ${summary.flaky.length} | **Failed**: ${summary.failed.length} | **Skipped**: ${summary.skipped} | **Retries**: ${summary.retries}`,
  ];

  if (summary.flaky.length > 0) {
    lines.push("", "#### Flaky tests (passed on retry)");
    for (const item of summary.flaky) {
      const suffix = item.detail ? ` — ${item.detail}` : "";
      lines.push(
        `- \`${escapeInlineCode(item.name)}\`${suffix} (retries: ${item.retries})`,
      );
    }
  }

  if (summary.failed.length > 0) {
    lines.push("", "#### Failed tests");
    for (const item of summary.failed) {
      const suffix = item.detail ? ` — ${item.detail}` : "";
      lines.push(
        `- \`${escapeInlineCode(item.name)}\`${suffix} (retries: ${item.retries})`,
      );
    }
  }

  lines.push("");
  return `${lines.join("\n")}\n`;
}

export function summarizeJunitReport(
  reportPath = DEFAULT_REPORT_PATH,
  { label = "nextest", summaryFile = process.env.GITHUB_STEP_SUMMARY } = {},
) {
  if (!existsSync(reportPath)) {
    return null;
  }
  const xmlText = readFileSync(reportPath, "utf8");
  const parsed = parseJunitXml(xmlText);
  const markdown = formatMarkdownSummary(parsed, label);
  if (summaryFile) {
    appendFileSync(summaryFile, markdown, "utf8");
  }
  return { parsed, markdown };
}

function main() {
  const reportPath = process.argv[2] || DEFAULT_REPORT_PATH;
  const label = process.argv[3] || "nextest";
  const result = summarizeJunitReport(reportPath, { label });
  if (!result) {
    return;
  }
  if (!process.env.GITHUB_STEP_SUMMARY) {
    process.stdout.write(result.markdown);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}

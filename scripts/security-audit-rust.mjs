#!/usr/bin/env node
// Runs `cargo-audit audit --file <lockfile> --json` directly (bypassing the
// rustup `cargo` proxy so `rust-toolchain.toml` is not auto-installed) across
// both Cargo lockfiles and enforces expiring waivers from
// `.github/security-audit-waivers.json`. Exits non-zero on any unwaived or
// expired-waiver vulnerability, unsound advisory, or yanked crate, or if
// cargo-audit fails to return valid JSON.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const LOCKFILES = ["Cargo.lock", "crates/natsu-gpui/Cargo.lock"];

function advisoryUrl(advisory) {
  if (typeof advisory?.url === "string" && advisory.url.length > 0) {
    return advisory.url;
  }
  if (typeof advisory?.id === "string" && advisory.id.length > 0) {
    return `https://rustsec.org/advisories/${advisory.id}`;
  }
  return "";
}

export function extractRustFindings(auditReport) {
  if (!auditReport || typeof auditReport !== "object") {
    throw new Error("cargo-audit report is not a JSON object");
  }
  if (auditReport.error) {
    const summary =
      typeof auditReport.error === "string"
        ? auditReport.error
        : auditReport.error.summary ||
          auditReport.error.message ||
          auditReport.error.code ||
          "unknown error";
    throw new Error(`cargo-audit returned an error: ${summary}`);
  }
  if (
    !auditReport.vulnerabilities ||
    typeof auditReport.vulnerabilities !== "object" ||
    !Array.isArray(auditReport.vulnerabilities.list)
  ) {
    throw new Error("cargo-audit report is missing `vulnerabilities.list`");
  }
  if (
    auditReport.warnings !== undefined &&
    (auditReport.warnings === null || typeof auditReport.warnings !== "object")
  ) {
    throw new Error("cargo-audit report has invalid `warnings`");
  }

  const seen = new Map();
  const addFinding = (finding) => {
    const key = `${finding.package}::${finding.advisory}`;
    if (!seen.has(key)) {
      seen.set(key, finding);
    }
  };

  for (const entry of auditReport.vulnerabilities.list) {
    if (!entry || typeof entry !== "object") continue;
    const pkg = String(entry.package?.name || entry.advisory?.package || "");
    const version = String(entry.package?.version || "");
    const advisory = String(entry.advisory?.id || "UNKNOWN");
    addFinding({
      package: pkg,
      version,
      advisory,
      severity: "vulnerability",
      title: String(entry.advisory?.title || ""),
      url: advisoryUrl(entry.advisory),
    });
  }

  const warnings = auditReport.warnings || {};

  const unsoundList = Array.isArray(warnings.unsound) ? warnings.unsound : [];
  for (const entry of unsoundList) {
    if (!entry || typeof entry !== "object") continue;
    const pkg = String(entry.package?.name || entry.advisory?.package || "");
    const version = String(entry.package?.version || "");
    const advisory = String(entry.advisory?.id || "UNKNOWN");
    addFinding({
      package: pkg,
      version,
      advisory,
      severity: "unsound",
      title: String(entry.advisory?.title || ""),
      url: advisoryUrl(entry.advisory),
    });
  }

  const yankedList = Array.isArray(warnings.yanked) ? warnings.yanked : [];
  for (const entry of yankedList) {
    if (!entry || typeof entry !== "object") continue;
    const pkg = String(entry.package?.name || "");
    const version = String(entry.package?.version || "");
    const advisory = `yanked:${version}`;
    addFinding({
      package: pkg,
      version,
      advisory,
      severity: "yanked",
      title: `Crate ${pkg} ${version} has been yanked`,
      url: pkg ? `https://crates.io/crates/${pkg}/${version}` : "",
    });
  }

  // Note: `warnings.unmaintained` is intentionally ignored for exit status.

  return [...seen.values()].sort(
    (a, b) =>
      a.package.localeCompare(b.package) ||
      a.advisory.localeCompare(b.advisory),
  );
}

export function isWaiverExpired(waiver, todayIso) {
  if (!waiver?.expires || typeof waiver.expires !== "string") return true;
  if (!/^\d{4}-\d{2}-\d{2}$/.test(waiver.expires)) return true;
  return todayIso > waiver.expires;
}

export function evaluateAuditFindings({
  lockfile,
  findings,
  waivers,
  today = new Date().toISOString().slice(0, 10),
}) {
  const scopedWaivers = waivers.filter((w) => w.lockfile === lockfile);
  const unwaived = [];
  const waived = [];
  const expired = [];
  const matchedWaiverKeys = new Set();

  for (const finding of findings) {
    const match = scopedWaivers.find(
      (w) => w.package === finding.package && w.advisory === finding.advisory,
    );
    if (!match) {
      unwaived.push(finding);
      continue;
    }
    matchedWaiverKeys.add(`${match.package}::${match.advisory}`);
    if (isWaiverExpired(match, today)) {
      expired.push({ finding, waiver: match });
    } else {
      waived.push({ finding, waiver: match });
    }
  }

  const staleWaivers = scopedWaivers.filter(
    (w) => !matchedWaiverKeys.has(`${w.package}::${w.advisory}`),
  );

  return { unwaived, waived, expired, staleWaivers };
}

export function runCargoAuditJson(
  lockfile,
  cwd,
  execFileSyncImpl = execFileSync,
) {
  let stdout = "";
  try {
    // Invoke `cargo-audit` directly (not `cargo audit`) so rustup never reads
    // `rust-toolchain.toml` or downloads a toolchain. On Windows, `cargo-audit`
    // is a native `.exe` binary resolved from PATH without a shell.
    stdout = execFileSyncImpl(
      "cargo-audit",
      ["audit", "--file", lockfile, "--json"],
      {
        cwd,
        encoding: "utf8",
        maxBuffer: 20 * 1024 * 1024,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
  } catch (err) {
    if (err?.code === "ENOENT") {
      throw new Error(
        "cargo-audit binary not found in PATH. Install it with `cargo install cargo-audit --locked` or download a prebuilt release.",
      );
    }
    if (typeof err?.stdout === "string" && err.stdout.trim().startsWith("{")) {
      stdout = err.stdout;
    } else {
      throw new Error(
        `cargo-audit failed for ${lockfile}: ${err?.stderr || err?.message || err}`,
      );
    }
  }

  try {
    return JSON.parse(stdout);
  } catch (err) {
    throw new Error(
      `cargo-audit returned invalid JSON for ${lockfile}: ${err.message}`,
    );
  }
}

function main() {
  const repoRoot = path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "..",
  );
  const waiversPath = path.join(
    repoRoot,
    ".github",
    "security-audit-waivers.json",
  );
  const waiversConfig = JSON.parse(readFileSync(waiversPath, "utf8"));
  const waivers = Array.isArray(waiversConfig.waivers)
    ? waiversConfig.waivers
    : [];
  const today = new Date().toISOString().slice(0, 10);

  let hasFailures = false;

  for (const lockfile of LOCKFILES) {
    const report = runCargoAuditJson(lockfile, repoRoot);
    const findings = extractRustFindings(report);
    const { unwaived, waived, expired, staleWaivers } = evaluateAuditFindings({
      lockfile,
      findings,
      waivers,
      today,
    });

    console.log(
      `[rust-audit] ${lockfile}: ${findings.length} finding(s) ` +
        `(${waived.length} waived, ${unwaived.length} unwaived, ${expired.length} expired)`,
    );

    for (const { finding, waiver } of waived) {
      console.log(
        `  [waived]   ${finding.severity.toUpperCase()} ${finding.package} ${finding.advisory} ` +
          `(expires ${waiver.expires}): ${waiver.reason}`,
      );
    }
    for (const { finding, waiver } of expired) {
      hasFailures = true;
      console.error(
        `  [expired]  ${finding.severity.toUpperCase()} ${finding.package} ${finding.advisory} ` +
          `(expired ${waiver.expires}): ${finding.title} (${finding.url})`,
      );
    }
    for (const finding of unwaived) {
      hasFailures = true;
      console.error(
        `  [unwaived] ${finding.severity.toUpperCase()} ${finding.package} ${finding.advisory}: ` +
          `${finding.title} (${finding.url})`,
      );
    }
    for (const stale of staleWaivers) {
      console.log(
        `  [stale]    Waiver for ${stale.package} ${stale.advisory} is no longer triggered and can be removed.`,
      );
    }
  }

  if (hasFailures) {
    process.exit(1);
  }
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  main();
}

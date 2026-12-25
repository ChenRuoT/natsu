#!/usr/bin/env node
// Runs `npm audit --package-lock-only --audit-level=high --json` across all
// three npm lockfiles and enforces temporary waivers from
// `.github/security-audit-waivers.json`. Exits non-zero on any unwaived or
// expired-waiver high/critical advisory, or if npm audit fails to return valid
// JSON.

import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const LOCKFILES = [
  { lockfile: "package-lock.json", dir: "." },
  { lockfile: "mobile/package-lock.json", dir: "mobile" },
  {
    lockfile: "scripts/native-editor/package-lock.json",
    dir: "scripts/native-editor",
  },
];

const FAILING_SEVERITIES = new Set(["high", "critical"]);
const GHSA_RE = /GHSA-[a-z0-9]{4}-[a-z0-9]{4}-[a-z0-9]{4}/i;

export function extractAdvisoryId(viaEntry) {
  if (typeof viaEntry?.url === "string") {
    const match = viaEntry.url.match(GHSA_RE);
    if (match) return match[0];
  }
  if (viaEntry?.source !== undefined && viaEntry?.source !== null) {
    return String(viaEntry.source);
  }
  return "UNKNOWN";
}

export function extractHighCriticalAdvisories(auditReport) {
  if (!auditReport || typeof auditReport !== "object") {
    throw new Error("npm audit report is not a JSON object");
  }
  if (auditReport.error) {
    const summary =
      auditReport.error.summary || auditReport.error.code || "unknown error";
    throw new Error(`npm audit returned an error: ${summary}`);
  }
  if (
    !auditReport.vulnerabilities ||
    typeof auditReport.vulnerabilities !== "object"
  ) {
    throw new Error("npm audit report is missing `vulnerabilities`");
  }

  const seen = new Map();
  for (const [pkgName, vuln] of Object.entries(auditReport.vulnerabilities)) {
    const viaList = Array.isArray(vuln?.via) ? vuln.via : [];
    for (const entry of viaList) {
      if (!entry || typeof entry !== "object") continue;
      const severity = String(entry.severity || "").toLowerCase();
      if (!FAILING_SEVERITIES.has(severity)) continue;
      const advisory = extractAdvisoryId(entry);
      const pkg = String(entry.name || pkgName);
      const key = `${pkg}::${advisory}`;
      if (!seen.has(key)) {
        seen.set(key, {
          package: pkg,
          advisory,
          severity,
          title: String(entry.title || ""),
          url: String(entry.url || ""),
        });
      }
    }
  }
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
  advisories,
  waivers,
  today = new Date().toISOString().slice(0, 10),
}) {
  const scopedWaivers = waivers.filter((w) => w.lockfile === lockfile);
  const unwaived = [];
  const waived = [];
  const expired = [];
  const matchedWaiverKeys = new Set();

  for (const finding of advisories) {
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

export function runNpmAuditJson(cwd) {
  let stdout = "";
  try {
    // Through a shell, because npm is npm.cmd on Windows. The command is constant.
    stdout = execSync(
      "npm audit --package-lock-only --audit-level=high --json",
      {
        cwd,
        encoding: "utf8",
        maxBuffer: 20 * 1024 * 1024,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
  } catch (err) {
    if (typeof err.stdout === "string" && err.stdout.trim().startsWith("{")) {
      stdout = err.stdout;
    } else {
      throw new Error(
        `npm audit failed in ${cwd}: ${err.stderr || err.message}`,
      );
    }
  }
  return JSON.parse(stdout);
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

  for (const { lockfile, dir } of LOCKFILES) {
    const cwd = path.join(repoRoot, dir);
    const report = runNpmAuditJson(cwd);
    const advisories = extractHighCriticalAdvisories(report);
    const { unwaived, waived, expired, staleWaivers } = evaluateAuditFindings({
      lockfile,
      advisories,
      waivers,
      today,
    });

    console.log(
      `[npm-audit] ${lockfile}: ${advisories.length} high/critical advisory(s) ` +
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

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  evaluateAuditFindings,
  extractHighCriticalAdvisories,
} from "./security-audit-npm.mjs";

test("extractHighCriticalAdvisories keeps only high and critical leaf advisories", () => {
  const report = {
    vulnerabilities: {
      tinypool: {
        severity: "critical",
        via: [
          {
            source: 1241260,
            name: "tinypool",
            severity: "critical",
            title: "RCE in worker options",
            url: "https://github.com/advisories/GHSA-5gmw-xhrv-c9v3",
          },
        ],
      },
      vitest: {
        severity: "critical",
        via: ["tinypool", "@vitest/mocker"],
      },
      semver: {
        severity: "moderate",
        via: [
          {
            source: 123456,
            name: "semver",
            severity: "moderate",
            title: "ReDoS",
            url: "https://github.com/advisories/GHSA-rfgr-cjwv-66j6",
          },
        ],
      },
    },
  };

  const advisories = extractHighCriticalAdvisories(report);
  assert.deepEqual(advisories, [
    {
      package: "tinypool",
      advisory: "GHSA-5gmw-xhrv-c9v3",
      severity: "critical",
      title: "RCE in worker options",
      url: "https://github.com/advisories/GHSA-5gmw-xhrv-c9v3",
    },
  ]);
});

test("extractHighCriticalAdvisories throws on npm audit error payloads", () => {
  assert.throws(
    () =>
      extractHighCriticalAdvisories({
        error: { code: "ENOAUDIT", summary: "offline" },
      }),
    /npm audit returned an error/,
  );
  assert.throws(
    () => extractHighCriticalAdvisories({}),
    /missing `vulnerabilities`/,
  );
});

test("evaluateAuditFindings classifies active waivers, unwaived findings, expired waivers, and stale waivers", () => {
  const advisories = [
    {
      package: "tinypool",
      advisory: "GHSA-5gmw-xhrv-c9v3",
      severity: "critical",
      title: "a",
      url: "",
    },
    {
      package: "ws",
      advisory: "GHSA-37g9-w4hg-h9qr",
      severity: "high",
      title: "b",
      url: "",
    },
    {
      package: "oldpkg",
      advisory: "GHSA-1111-2222-3333",
      severity: "high",
      title: "c",
      url: "",
    },
  ];
  const waivers = [
    {
      lockfile: "package-lock.json",
      package: "tinypool",
      advisory: "GHSA-5gmw-xhrv-c9v3",
      expires: "2027-03-31",
      reason: "dev-only",
    },
    {
      lockfile: "package-lock.json",
      package: "oldpkg",
      advisory: "GHSA-1111-2222-3333",
      expires: "2026-01-01",
      reason: "expired",
    },
    {
      lockfile: "package-lock.json",
      package: "fixedpkg",
      advisory: "GHSA-aaaa-bbbb-cccc",
      expires: "2027-03-31",
      reason: "already fixed",
    },
    {
      lockfile: "mobile/package-lock.json",
      package: "ws",
      advisory: "GHSA-37g9-w4hg-h9qr",
      expires: "2027-03-31",
      reason: "wrong lockfile scope",
    },
  ];

  const result = evaluateAuditFindings({
    lockfile: "package-lock.json",
    advisories,
    waivers,
    today: "2026-12-25",
  });

  assert.equal(result.waived.length, 1);
  assert.equal(result.waived[0].finding.advisory, "GHSA-5gmw-xhrv-c9v3");
  assert.equal(result.unwaived.length, 1);
  assert.equal(result.unwaived[0].advisory, "GHSA-37g9-w4hg-h9qr");
  assert.equal(result.expired.length, 1);
  assert.equal(result.expired[0].finding.advisory, "GHSA-1111-2222-3333");
  assert.equal(result.staleWaivers.length, 1);
  assert.equal(result.staleWaivers[0].package, "fixedpkg");
});

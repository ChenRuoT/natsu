import assert from "node:assert/strict";
import { test } from "node:test";
import {
  evaluateAuditFindings,
  extractRustFindings,
  runCargoAuditJson,
} from "./security-audit-rust.mjs";

test("extractRustFindings parses vulnerabilities, unsound warnings, and yanked crates while ignoring unmaintained", () => {
  const report = {
    vulnerabilities: {
      found: true,
      count: 1,
      list: [
        {
          advisory: {
            id: "RUSTSEC-2026-0459",
            package: "libsqlite3-sys",
            title: "SQLite memory exposure",
            url: "https://nvd.nist.gov/vuln/detail/CVE-2026-119375",
          },
          package: {
            name: "libsqlite3-sys",
            version: "0.38.2",
          },
        },
      ],
    },
    warnings: {
      unsound: [
        {
          kind: "unsound",
          package: {
            name: "heapless",
            version: "0.9.3",
          },
          advisory: {
            id: "RUSTSEC-2026-0578",
            package: "heapless",
            title: "SortedLinkedList::zeroize inconsistent state",
            url: "https://github.com/rust-embedded/heapless/pull/709",
          },
        },
      ],
      yanked: [
        {
          kind: "yanked",
          package: {
            name: "serde",
            version: "1.0.229",
          },
          advisory: null,
        },
      ],
      unmaintained: [
        {
          kind: "unmaintained",
          package: {
            name: "paste",
            version: "1.0.15",
          },
          advisory: {
            id: "RUSTSEC-2024-0436",
            package: "paste",
            title: "paste - no longer maintained",
          },
        },
      ],
    },
  };

  const findings = extractRustFindings(report);
  assert.deepEqual(findings, [
    {
      package: "heapless",
      version: "0.9.3",
      advisory: "RUSTSEC-2026-0578",
      severity: "unsound",
      title: "SortedLinkedList::zeroize inconsistent state",
      url: "https://github.com/rust-embedded/heapless/pull/709",
    },
    {
      package: "libsqlite3-sys",
      version: "0.38.2",
      advisory: "RUSTSEC-2026-0459",
      severity: "vulnerability",
      title: "SQLite memory exposure",
      url: "https://nvd.nist.gov/vuln/detail/CVE-2026-119375",
    },
    {
      package: "serde",
      version: "1.0.229",
      advisory: "yanked:1.0.229",
      severity: "yanked",
      title: "Crate serde 1.0.229 has been yanked",
      url: "https://crates.io/crates/serde/1.0.229",
    },
  ]);
});

test("extractRustFindings throws on error payloads and malformed reports", () => {
  assert.throws(
    () => extractRustFindings(null),
    /cargo-audit report is not a JSON object/,
  );
  assert.throws(
    () =>
      extractRustFindings({
        error: { code: "EIO", summary: "network failure" },
      }),
    /cargo-audit returned an error: network failure/,
  );
  assert.throws(
    () => extractRustFindings({}),
    /missing `vulnerabilities\.list`/,
  );
  assert.throws(
    () =>
      extractRustFindings({
        vulnerabilities: { list: [] },
        warnings: null,
      }),
    /invalid `warnings`/,
  );
});

test("evaluateAuditFindings classifies active waivers, unwaived findings, expired waivers, and stale waivers", () => {
  const findings = [
    {
      package: "libsqlite3-sys",
      version: "0.38.2",
      advisory: "RUSTSEC-2026-0459",
      severity: "vulnerability",
      title: "a",
      url: "",
    },
    {
      package: "serde",
      version: "1.0.229",
      advisory: "yanked:1.0.229",
      severity: "yanked",
      title: "b",
      url: "",
    },
    {
      package: "heapless",
      version: "0.9.3",
      advisory: "RUSTSEC-2026-0578",
      severity: "unsound",
      title: "c",
      url: "",
    },
  ];
  const waivers = [
    {
      lockfile: "crates/natsu-gpui/Cargo.lock",
      package: "libsqlite3-sys",
      advisory: "RUSTSEC-2026-0459",
      expires: "2027-03-31",
      reason: "pending rusqlite upgrade",
    },
    {
      lockfile: "crates/natsu-gpui/Cargo.lock",
      package: "heapless",
      advisory: "RUSTSEC-2026-0578",
      expires: "2026-01-01",
      reason: "expired",
    },
    {
      lockfile: "crates/natsu-gpui/Cargo.lock",
      package: "fixed-crate",
      advisory: "RUSTSEC-2026-9999",
      expires: "2027-03-31",
      reason: "already fixed",
    },
    {
      lockfile: "Cargo.lock",
      package: "serde",
      advisory: "yanked:1.0.229",
      expires: "2027-03-31",
      reason: "wrong lockfile scope",
    },
  ];

  const result = evaluateAuditFindings({
    lockfile: "crates/natsu-gpui/Cargo.lock",
    findings,
    waivers,
    today: "2026-12-26",
  });

  assert.equal(result.waived.length, 1);
  assert.equal(result.waived[0].finding.advisory, "RUSTSEC-2026-0459");
  assert.equal(result.unwaived.length, 1);
  assert.equal(result.unwaived[0].advisory, "yanked:1.0.229");
  assert.equal(result.expired.length, 1);
  assert.equal(result.expired[0].finding.advisory, "RUSTSEC-2026-0578");
  assert.equal(result.staleWaivers.length, 1);
  assert.equal(result.staleWaivers[0].package, "fixed-crate");
});

test("runCargoAuditJson parses JSON from non-zero exit stdout and handles errors", () => {
  const payload = { vulnerabilities: { found: true, count: 1, list: [] } };
  const parsed = runCargoAuditJson("Cargo.lock", "/repo", () => {
    const err = new Error("Command failed");
    err.status = 1;
    err.stdout = JSON.stringify(payload);
    throw err;
  });
  assert.deepEqual(parsed, payload);

  assert.throws(
    () =>
      runCargoAuditJson("Cargo.lock", "/repo", () => {
        const err = new Error("spawn cargo-audit ENOENT");
        err.code = "ENOENT";
        throw err;
      }),
    /cargo-audit binary not found in PATH/,
  );

  assert.throws(
    () => runCargoAuditJson("Cargo.lock", "/repo", () => "{not-json"),
    /cargo-audit returned invalid JSON/,
  );
});

import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const REPO_ROOT = resolve(import.meta.dirname, "../..");
const KEYSTROKE_QUERIES = [
  "w",
  "wo",
  "wor",
  "work",
  "works",
  "worksp",
  "workspa",
  "workspac",
  "workspace",
  "workspace.ts",
];

async function loadWorkspaceModule() {
  const bundleDir = mkdtempSync(join(tmpdir(), "natsu-bench-bundle-"));
  const outfile = join(bundleDir, "workspace.mjs");
  await build({
    entryPoints: [join(REPO_ROOT, "host/workspace.ts")],
    outfile,
    bundle: true,
    platform: "node",
    format: "esm",
    target: "node22",
  });
  const mod = await import(pathToFileURL(outfile).href);
  return {
    mod,
    cleanup: () => rmSync(bundleDir, { recursive: true, force: true }),
  };
}

function createSyntheticRepo(fileCount) {
  const dir = mkdtempSync(join(tmpdir(), "natsu-bench-10k-"));
  const git = (...args) =>
    execFileSync("git", args, { cwd: dir, stdio: "ignore" });
  git("init", "-q");
  git("config", "user.name", "Bench");
  git("config", "user.email", "bench@example.test");
  for (let d = 0; d < 100; d++) {
    const sub = join(dir, "packages", `pkg-${String(d).padStart(2, "0")}`);
    mkdirSync(sub, { recursive: true });
    const perDir = Math.floor(fileCount / 100);
    for (let f = 0; f < perDir; f++) {
      writeFileSync(join(sub, `file-${f}.ts`), `export const v = ${f};\n`);
    }
  }
  writeFileSync(
    join(dir, "packages", "pkg-00", "workspace.ts"),
    "export const workspace = true;\n",
  );
  git("add", ".");
  git("commit", "-qm", "seed synthetic repo");
  return {
    dir,
    cleanup: () => rmSync(dir, { recursive: true, force: true }),
  };
}

async function runScenario(label, repoDir, workspaceMod) {
  const { indexHostFiles, searchHostFiles, invalidateHostFilePaths } =
    workspaceMod;
  const totalFiles = (await indexHostFiles(repoDir)).length;

  // 1. File enumeration (indexHostFiles): uncached vs cached.
  const uncachedIndexStart = performance.now();
  for (let i = 0; i < KEYSTROKE_QUERIES.length; i++) {
    invalidateHostFilePaths(repoDir);
    await indexHostFiles(repoDir);
  }
  const uncachedIndexMs = performance.now() - uncachedIndexStart;

  invalidateHostFilePaths(repoDir);
  const cachedIndexStart = performance.now();
  const coldIndexStart = performance.now();
  await indexHostFiles(repoDir);
  const coldIndexMs = performance.now() - coldIndexStart;

  const warmIndexStart = performance.now();
  for (let i = 1; i < KEYSTROKE_QUERIES.length; i++) {
    await indexHostFiles(repoDir);
  }
  const warmIndexMs = performance.now() - warmIndexStart;
  const cachedIndexMs = performance.now() - cachedIndexStart;
  const avgWarmIndexMs = warmIndexMs / (KEYSTROKE_QUERIES.length - 1);
  const indexSpeedup = uncachedIndexMs / cachedIndexMs;
  const indexReductionPct =
    ((uncachedIndexMs - cachedIndexMs) / uncachedIndexMs) * 100;

  // 2. End-to-end searchHostFiles: uncached vs cached.
  const uncachedSearchStart = performance.now();
  for (const q of KEYSTROKE_QUERIES) {
    invalidateHostFilePaths(repoDir);
    await searchHostFiles(repoDir, q);
  }
  const uncachedSearchMs = performance.now() - uncachedSearchStart;

  invalidateHostFilePaths(repoDir);
  const cachedSearchStart = performance.now();
  for (const q of KEYSTROKE_QUERIES) {
    await searchHostFiles(repoDir, q);
  }
  const cachedSearchMs = performance.now() - cachedSearchStart;
  const searchSpeedup = uncachedSearchMs / cachedSearchMs;
  const searchReductionPct =
    ((uncachedSearchMs - cachedSearchMs) / uncachedSearchMs) * 100;

  console.log(`\n=== ${label} (${totalFiles} files) ===`);
  console.log(
    `indexHostFiles  uncached (10 calls, 20 git procs): ${uncachedIndexMs.toFixed(2)} ms`,
  );
  console.log(
    `indexHostFiles  cached   (10 calls,  2 git procs): ${cachedIndexMs.toFixed(2)} ms (cold: ${coldIndexMs.toFixed(2)} ms, avg warm: ${avgWarmIndexMs.toFixed(3)} ms)`,
  );
  console.log(
    `indexHostFiles  speedup: ${indexSpeedup.toFixed(1)}x | latency reduction: ${indexReductionPct.toFixed(1)}%`,
  );
  console.log(
    `searchHostFiles uncached vs cached: ${uncachedSearchMs.toFixed(2)} ms -> ${cachedSearchMs.toFixed(2)} ms (${searchSpeedup.toFixed(1)}x, -${searchReductionPct.toFixed(1)}%)`,
  );
}

const { mod, cleanup: cleanupBundle } = await loadWorkspaceModule();
const synthetic = createSyntheticRepo(10_000);
try {
  await runScenario("ChenRuoT/natsu", REPO_ROOT, mod);
  await runScenario("Synthetic 10,000-file repo", synthetic.dir, mod);
} finally {
  synthetic.cleanup();
  cleanupBundle();
}

import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  access,
  cp,
  lstat,
  mkdir,
  readdir,
  readFile,
  realpath,
  rmdir,
  stat,
  symlink,
  unlink,
} from "node:fs/promises";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

export const CONFIG_RELATIVE_PATH = ".natsu/worktree.json";
export const INCLUDE_RELATIVE_PATH = ".worktreeinclude";
export const DEFAULT_TIMEOUT_SECS = 120;
export const MAX_TIMEOUT_SECS = 600;
const MAX_CAPTURE_BYTES = 65_536;

export type WorktreeConfig = {
  copyPaths: string[];
  linkPaths: string[];
  setup: string[];
  waitForSetup: boolean;
  cleanup: string[];
  timeoutSecs: number;
};

export type LoadedWorktreeConfig = {
  hasJsonConfig: boolean;
  hasWorktreeInclude: boolean;
  config: WorktreeConfig;
  effectiveCopyPaths: string[];
  effectiveLinkPaths: string[];
};

export type HookCommandOutput = {
  command: string;
  success: boolean;
  timedOut: boolean;
  exitCode: number | null;
  stdout: string;
  stderr: string;
};

export type HookStatusSnapshot = {
  worktreePath: string;
  phase: string;
  running: boolean;
  skippedUntrusted: boolean;
  copiedPaths: string[];
  linkedPaths: string[];
  outputs: HookCommandOutput[];
  error: string | null;
  updatedAt: number;
};

export type WorktreeHookOptions = {
  trustedHookHash?: string;
};

function defaultConfig(): WorktreeConfig {
  return {
    copyPaths: [],
    linkPaths: [],
    setup: [],
    waitForSetup: true,
    cleanup: [],
    timeoutSecs: DEFAULT_TIMEOUT_SECS,
  };
}

function nowEpochSecs(): number {
  return Math.floor(Date.now() / 1000);
}

/** SHA-256 hex digest of canonical hook commands, matching `crates/natsu-core/src/worktree_hooks.rs`. */
export function hookContentHash(config: WorktreeConfig): string {
  const canonical = JSON.stringify({
    setup: config.setup,
    cleanup: config.cleanup,
  });
  return createHash("sha256").update(canonical, "utf8").digest("hex");
}

export function hasHooks(config: WorktreeConfig): boolean {
  return config.setup.length > 0 || config.cleanup.length > 0;
}

export function isTrustedHookHash(
  config: WorktreeConfig,
  trustedHookHash?: string,
): boolean {
  if (!hasHooks(config)) return true;
  if (!trustedHookHash) return false;
  return hookContentHash(config) === trustedHookHash;
}

/** Validate a relative path entry from `.natsu/worktree.json` or `.worktreeinclude`. */
export function validateRelativePath(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("Worktree path entry cannot be empty");
  }
  if (trimmed.includes("\0")) {
    throw new Error("Worktree path entry cannot contain NUL bytes");
  }
  const normalized = trimmed.replaceAll("\\", "/");
  if (normalized.startsWith("/") || isAbsolute(trimmed)) {
    throw new Error(
      `Worktree path must be relative to the repository root: ${raw}`,
    );
  }
  if (/^[a-zA-Z]:/.test(normalized)) {
    throw new Error(
      `Worktree path must be relative to the repository root: ${raw}`,
    );
  }
  const parts: string[] = [];
  for (const segment of normalized.split("/")) {
    if (!segment || segment === ".") continue;
    if (segment === "..") {
      throw new Error(
        `Worktree path cannot traverse outside the repository: ${raw}`,
      );
    }
    parts.push(segment);
  }
  if (parts.length === 0) {
    throw new Error(`Worktree path cannot be the repository root: ${raw}`);
  }
  if (parts[0]!.toLowerCase() === ".git") {
    throw new Error(`Worktree path cannot target .git metadata: ${raw}`);
  }
  return parts.join("/");
}

export function parseWorktreeInclude(content: string): string[] {
  const paths: string[] = [];
  for (const line of content.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const validated = validateRelativePath(trimmed);
    if (!paths.includes(validated)) {
      paths.push(validated);
    }
  }
  return paths;
}

function asStringArray(value: unknown, field: string): string[] {
  if (value === undefined) return [];
  if (
    !Array.isArray(value) ||
    !value.every((item) => typeof item === "string")
  ) {
    throw new Error(
      `Invalid ${CONFIG_RELATIVE_PATH}: "${field}" must be a string array`,
    );
  }
  return value;
}

async function fileExists(path: string): Promise<boolean> {
  try {
    const info = await stat(path);
    return info.isFile();
  } catch {
    return false;
  }
}

async function pathExists(path: string): Promise<boolean> {
  try {
    await access(path);
    return true;
  } catch {
    return false;
  }
}

export async function loadWorktreeConfig(
  repoRoot: string,
): Promise<LoadedWorktreeConfig> {
  const jsonPath = join(repoRoot, ".natsu", "worktree.json");
  const includePath = join(repoRoot, INCLUDE_RELATIVE_PATH);

  let hasJsonConfig = false;
  const config = defaultConfig();
  if (await fileExists(jsonPath)) {
    hasJsonConfig = true;
    const raw = await readFile(jsonPath, "utf8");
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch (error) {
      throw new Error(
        `Invalid ${CONFIG_RELATIVE_PATH}: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error(
        `Invalid ${CONFIG_RELATIVE_PATH}: expected a JSON object`,
      );
    }
    const obj = parsed as Record<string, unknown>;
    config.copyPaths = asStringArray(obj.copyPaths, "copyPaths");
    config.linkPaths = asStringArray(obj.linkPaths, "linkPaths");
    config.setup = asStringArray(obj.setup, "setup");
    config.cleanup = asStringArray(obj.cleanup, "cleanup");
    if (obj.waitForSetup !== undefined) {
      if (typeof obj.waitForSetup !== "boolean") {
        throw new Error(
          `Invalid ${CONFIG_RELATIVE_PATH}: "waitForSetup" must be a boolean`,
        );
      }
      config.waitForSetup = obj.waitForSetup;
    }
    if (obj.timeoutSecs !== undefined) {
      if (
        typeof obj.timeoutSecs !== "number" ||
        !Number.isFinite(obj.timeoutSecs) ||
        obj.timeoutSecs <= 0
      ) {
        throw new Error(
          `Invalid ${CONFIG_RELATIVE_PATH}: "timeoutSecs" must be a positive number`,
        );
      }
      config.timeoutSecs = Math.min(
        MAX_TIMEOUT_SECS,
        Math.max(1, Math.floor(obj.timeoutSecs)),
      );
    }
  }

  let hasWorktreeInclude = false;
  let includePaths: string[] = [];
  if (await fileExists(includePath)) {
    hasWorktreeInclude = true;
    includePaths = parseWorktreeInclude(await readFile(includePath, "utf8"));
  }

  const effectiveLinkPaths: string[] = [];
  const linkSet = new Set<string>();
  for (const raw of config.linkPaths) {
    const validated = validateRelativePath(raw);
    if (!linkSet.has(validated)) {
      linkSet.add(validated);
      effectiveLinkPaths.push(validated);
    }
  }

  const effectiveCopyPaths: string[] = [];
  const copySet = new Set<string>();
  for (const raw of config.copyPaths) {
    const validated = validateRelativePath(raw);
    if (!linkSet.has(validated) && !copySet.has(validated)) {
      copySet.add(validated);
      effectiveCopyPaths.push(validated);
    }
  }
  for (const rel of includePaths) {
    if (!linkSet.has(rel) && !copySet.has(rel)) {
      copySet.add(rel);
      effectiveCopyPaths.push(rel);
    }
  }

  return {
    hasJsonConfig,
    hasWorktreeInclude,
    config,
    effectiveCopyPaths,
    effectiveLinkPaths,
  };
}

async function ensureContained(
  root: string,
  candidate: string,
  label: string,
): Promise<void> {
  const canonicalRoot = await realpath(root);
  let probe = resolve(candidate);
  while (!(await pathExists(probe))) {
    const parent = dirname(probe);
    if (parent === probe) {
      throw new Error(`Path ${candidate} escapes ${label} root`);
    }
    probe = parent;
  }
  const canonicalProbe = await realpath(probe);
  const sep = process.platform === "win32" ? "\\" : "/";
  const rootPrefix = canonicalRoot.endsWith(sep)
    ? canonicalRoot
    : `${canonicalRoot}${sep}`;
  const isInside =
    process.platform === "win32"
      ? canonicalProbe.toLowerCase() === canonicalRoot.toLowerCase() ||
        canonicalProbe.toLowerCase().startsWith(rootPrefix.toLowerCase())
      : canonicalProbe === canonicalRoot ||
        canonicalProbe.startsWith(rootPrefix);
  if (!isInside) {
    throw new Error(`Path ${candidate} escapes ${label} root ${root}`);
  }
}

export async function isLinkOrJunction(path: string): Promise<boolean> {
  try {
    const info = await lstat(path);
    return info.isSymbolicLink();
  } catch {
    return false;
  }
}

export async function removeLinkOnly(path: string): Promise<void> {
  if (!(await isLinkOrJunction(path))) return;
  try {
    await unlink(path);
  } catch (error) {
    if (process.platform === "win32") {
      await rmdir(path);
    } else {
      throw error;
    }
  }
}

export async function unlinkWorktreeLinks(
  mainRepo: string,
  worktreePath: string,
): Promise<void> {
  if (!(await pathExists(worktreePath))) return;
  try {
    const loaded = await loadWorktreeConfig(mainRepo);
    for (const rel of loaded.effectiveLinkPaths) {
      const candidate = join(worktreePath, rel);
      if (await isLinkOrJunction(candidate)) {
        await removeLinkOnly(candidate);
      }
    }
  } catch {
    // Best-effort config load during teardown.
  }
  try {
    const entries = await readdir(worktreePath);
    for (const name of entries) {
      const candidate = join(worktreePath, name);
      if (await isLinkOrJunction(candidate)) {
        await removeLinkOnly(candidate);
      }
    }
  } catch {
    // Ignore if directory is already gone.
  }
}

async function createLink(src: string, dst: string): Promise<void> {
  await mkdir(dirname(dst), { recursive: true });
  if (await isLinkOrJunction(dst)) {
    await removeLinkOnly(dst);
  } else if (await pathExists(dst)) {
    throw new Error(
      `Cannot link ${dst}: destination already exists in worktree`,
    );
  }
  const srcInfo = await stat(src);
  if (process.platform === "win32") {
    await symlink(src, dst, srcInfo.isDirectory() ? "junction" : "file");
  } else {
    await symlink(src, dst, srcInfo.isDirectory() ? "dir" : "file");
  }
}

async function killProcessTree(pid: number): Promise<void> {
  if (process.platform === "win32") {
    try {
      await execFileAsync("taskkill", ["/PID", String(pid), "/T", "/F"], {
        windowsHide: true,
        timeout: 5_000,
      });
    } catch {
      // Process already exited.
    }
    return;
  }
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Process already exited.
    }
  }
}

export type HookSpawnSpec = {
  command: string;
  args: string[];
  windowsVerbatimArguments: boolean;
  detached: boolean;
};

export function buildHookSpawnSpec(
  script: string,
  env: NodeJS.ProcessEnv,
  platform: NodeJS.Platform = process.platform,
): HookSpawnSpec {
  if (platform === "win32") {
    return {
      command: env.ComSpec || env.COMSPEC || "cmd.exe",
      // Pass `"<script>"` verbatim with `/D /S /C` so libuv does not escape
      // embedded double quotes as `\"` (which cmd.exe does not unescape).
      args: ["/D", "/S", "/C", `"${script}"`],
      windowsVerbatimArguments: true,
      detached: false,
    };
  }
  return {
    command: "/bin/sh",
    args: ["-c", script],
    windowsVerbatimArguments: false,
    detached: true,
  };
}

export async function runSingleHookCommand(
  script: string,
  worktreePath: string,
  mainRepo: string,
  branch: string | null,
  timeoutMs: number,
): Promise<HookCommandOutput> {
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    NATSU_WORKTREE_PATH: worktreePath,
    NATSU_MAIN_REPO_PATH: mainRepo,
  };
  if (branch) {
    env.NATSU_WORKTREE_BRANCH = branch;
  }
  if (process.platform === "win32" && !env.PATHEXT) {
    env.PATHEXT = ".COM;.EXE;.BAT;.CMD";
  }

  const spec = buildHookSpawnSpec(script, env);

  return new Promise<HookCommandOutput>((resolvePromise, rejectPromise) => {
    const child = spawn(spec.command, spec.args, {
      cwd: worktreePath,
      env,
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
      windowsVerbatimArguments: spec.windowsVerbatimArguments,
      detached: spec.detached,
    });

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutLen = 0;
    let stderrLen = 0;
    let timedOut = false;
    let settled = false;

    const appendChunk = (
      chunks: Buffer[],
      currentLen: number,
      chunk: Buffer,
    ): number => {
      chunks.push(chunk);
      let total = currentLen + chunk.length;
      while (total > MAX_CAPTURE_BYTES && chunks.length > 1) {
        const dropped = chunks.shift()!;
        total -= dropped.length;
      }
      return total;
    };

    child.stdout?.on("data", (chunk: Buffer) => {
      stdoutLen = appendChunk(stdoutChunks, stdoutLen, chunk);
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      stderrLen = appendChunk(stderrChunks, stderrLen, chunk);
    });

    const timer = setTimeout(() => {
      timedOut = true;
      if (child.pid) {
        void killProcessTree(child.pid);
      }
    }, timeoutMs);

    child.on("error", (error) => {
      clearTimeout(timer);
      if (!settled) {
        settled = true;
        rejectPromise(
          new Error(
            `Failed to start hook command \`${script}\`: ${error.message}`,
          ),
        );
      }
    });

    child.on("close", (code) => {
      clearTimeout(timer);
      if (settled) return;
      settled = true;
      const stdout = Buffer.concat(stdoutChunks).toString("utf8").trim();
      const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
      resolvePromise({
        command: script,
        success: !timedOut && code === 0,
        timedOut,
        exitCode: code,
        stdout,
        stderr,
      });
    });
  });
}

function formatHookFailure(phase: string, out: HookCommandOutput): string {
  const reason = out.timedOut
    ? "timed out"
    : out.exitCode !== null
      ? `exited with code ${out.exitCode}`
      : "failed";
  const details = [out.stderr, out.stdout].filter(Boolean).join("\n");
  return details
    ? `Worktree ${phase} hook \`${out.command}\` ${reason}: ${details}`
    : `Worktree ${phase} hook \`${out.command}\` ${reason}`;
}

export async function applyHostWorktreeSetup(
  mainRepo: string,
  worktreePath: string,
  branch: string | null,
  options?: WorktreeHookOptions,
): Promise<HookStatusSnapshot> {
  const loaded = await loadWorktreeConfig(mainRepo);
  const copiedPaths: string[] = [];
  const linkedPaths: string[] = [];

  for (const rel of loaded.effectiveCopyPaths) {
    const src = join(mainRepo, rel);
    const dst = join(worktreePath, rel);
    await ensureContained(mainRepo, src, "repository");
    await ensureContained(worktreePath, dst, "worktree");
    if (!(await pathExists(src))) continue;
    const info = await lstat(src);
    if (info.isSymbolicLink()) {
      throw new Error(`Refusing to copy symbolic link in copyPaths: ${rel}`);
    }
    await mkdir(dirname(dst), { recursive: true });
    await cp(src, dst, { recursive: true, dereference: false });
    copiedPaths.push(rel);
  }

  for (const rel of loaded.effectiveLinkPaths) {
    const src = join(mainRepo, rel);
    const dst = join(worktreePath, rel);
    await ensureContained(mainRepo, src, "repository");
    await ensureContained(worktreePath, dst, "worktree");
    if (!(await pathExists(src))) continue;
    await createLink(src, dst);
    linkedPaths.push(rel);
  }

  const snapshot: HookStatusSnapshot = {
    worktreePath,
    phase: "setup",
    running: false,
    skippedUntrusted: false,
    copiedPaths,
    linkedPaths,
    outputs: [],
    error: null,
    updatedAt: nowEpochSecs(),
  };

  if (loaded.config.setup.length === 0) {
    return snapshot;
  }

  if (!isTrustedHookHash(loaded.config, options?.trustedHookHash)) {
    snapshot.skippedUntrusted = true;
    return snapshot;
  }

  const timeoutMs = loaded.config.timeoutSecs * 1000;
  if (loaded.config.waitForSetup) {
    for (const script of loaded.config.setup) {
      const output = await runSingleHookCommand(
        script,
        worktreePath,
        mainRepo,
        branch,
        timeoutMs,
      );
      snapshot.outputs.push(output);
      if (!output.success) {
        const message = formatHookFailure("setup", output);
        snapshot.error = message;
        snapshot.updatedAt = nowEpochSecs();
        throw new Error(message);
      }
    }
    snapshot.updatedAt = nowEpochSecs();
    return snapshot;
  }

  snapshot.running = true;
  void (async () => {
    for (const script of loaded.config.setup) {
      try {
        const output = await runSingleHookCommand(
          script,
          worktreePath,
          mainRepo,
          branch,
          timeoutMs,
        );
        if (!output.success) break;
      } catch {
        break;
      }
    }
  })();
  return snapshot;
}

export async function runHostCleanupBeforeRemove(
  mainRepo: string,
  worktreePath: string,
  branch: string | null,
  options?: WorktreeHookOptions,
): Promise<void> {
  if (!(await pathExists(worktreePath))) return;
  try {
    const loaded = await loadWorktreeConfig(mainRepo);
    if (
      loaded.config.cleanup.length > 0 &&
      isTrustedHookHash(loaded.config, options?.trustedHookHash)
    ) {
      const timeoutMs = loaded.config.timeoutSecs * 1000;
      for (const script of loaded.config.cleanup) {
        const output = await runSingleHookCommand(
          script,
          worktreePath,
          mainRepo,
          branch,
          timeoutMs,
        );
        if (!output.success) {
          throw new Error(formatHookFailure("cleanup", output));
        }
      }
    }
  } catch (error) {
    if (
      error instanceof Error &&
      error.message.startsWith("Worktree cleanup hook")
    ) {
      throw error;
    }
  }
  await unlinkWorktreeLinks(mainRepo, worktreePath);
}

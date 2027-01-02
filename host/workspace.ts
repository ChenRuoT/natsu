import { execFile, spawn } from "node:child_process";
import {
  lstat,
  mkdir,
  open,
  readdir,
  readFile,
  realpath,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { promisify } from "node:util";
import {
  FilePathsCache,
  type FilePathsLoadResult,
  resolveGitIndexPath,
  statGitIndex,
} from "./file-paths-cache";
import type {
  ProjectSearchMatch,
  ProjectSearchResult,
} from "./shared/features/search/model/search";
import type {
  GitChangedFile,
  GitDiffIndex,
  GitDiskVersion,
  GitFileDiff,
  GitFileDiffBatchItem,
  GitFileDiffsBatchResult,
  GitFileDiffVersion,
} from "./shared/platform/workspaceTypes";

const exec = promisify(execFile);
const MAX_FILE = 1024 * 1024;

export function workspacePath(
  root: string,
  input: unknown,
  allowRoot = false,
): string {
  if (typeof input !== "string" || input.length > 4096 || input.includes("\0"))
    throw new Error("Invalid workspace path");
  const path = resolve(root, input);
  const rel = relative(root, path);
  if (
    (!allowRoot && !rel) ||
    rel === ".." ||
    rel.startsWith(`..${sep}`) ||
    isAbsolute(rel) ||
    rel.split(sep).some((part) => part.toLowerCase() === ".git")
  )
    throw new Error("Path is outside the workspace");
  return path;
}

export async function existingPath(
  root: string,
  input: unknown,
  allowRoot = false,
) {
  const path = workspacePath(root, input, allowRoot);
  const actual = await realpath(path);
  const rel = relative(root, actual);
  if (
    (!allowRoot && !rel) ||
    rel === ".." ||
    rel.startsWith(`..${sep}`) ||
    isAbsolute(rel) ||
    rel.split(sep).some((part) => part.toLowerCase() === ".git")
  )
    throw new Error("Path is outside the workspace");
  return actual;
}

/** Commit hooks and the network take longer than reading a repository does. */
const SLOW_GIT_MS = 5 * 60_000;

async function git(
  root: string,
  args: string[],
  maxBuffer = 4 * 1024 * 1024,
  timeout = 10_000,
) {
  return (
    await exec("git", ["-c", "core.pager=cat", ...args], {
      cwd: root,
      timeout,
      maxBuffer,
      encoding: "utf8",
      // Nobody is at this host to answer a credential prompt.
      env: { ...process.env, LC_ALL: "C", GIT_TERMINAL_PROMPT: "0" },
    })
  ).stdout;
}

function gitWithInput(
  root: string,
  args: string[],
  input: string,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn("git", ["-c", "core.pager=cat", ...args], {
      cwd: root,
      stdio: ["pipe", "pipe", "pipe"],
    });
    const stdout: Buffer[] = [];
    const stderr: Buffer[] = [];
    const timer = setTimeout(() => child.kill(), 10_000);
    child.stdout.on("data", (chunk: Buffer) => stdout.push(chunk));
    child.stderr.on("data", (chunk: Buffer) => stderr.push(chunk));
    child.stdin.on("error", reject);
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code === 0) resolve(Buffer.concat(stdout).toString("utf8"));
      else
        reject(
          new Error(
            Buffer.concat(stderr).toString("utf8") || `git exited ${code}`,
          ),
        );
    });
    child.stdin.end(input);
  });
}

export type HostFileEntry = {
  name: string;
  path: string;
  isDir: boolean;
  ignored: boolean;
};

export async function listHostFiles(
  root: string,
  input: unknown,
): Promise<HostFileEntry[]> {
  const dir = await existingPath(root, input, true);
  if (!(await stat(dir)).isDirectory())
    throw new Error("Path is not a directory");
  // Existing desktop and phone clients re-list the root on tree refresh.
  if (relative(root, dir) === "") invalidateHostFilePaths(root);
  const entries = await readdir(dir, { withFileTypes: true });
  if (entries.length > 5000)
    throw new Error("Directory has too many entries to display");
  const visible = entries.filter((entry) => entry.name !== ".DS_Store");
  const paths = visible.map((entry) =>
    relative(root, resolve(dir, entry.name)).split(sep).join("/"),
  );
  let ignored = new Set<string>();
  if (paths.length) {
    try {
      const output = await git(root, ["check-ignore", "-z", "--", ...paths]);
      ignored = new Set(output.split("\0").filter(Boolean));
    } catch {
      /* no ignored entries or a non-Git folder */
    }
  }
  const out = await Promise.all(
    visible.map(async (entry, index) => {
      const path = paths[index];
      const isDir =
        entry.isDirectory() ||
        (entry.isSymbolicLink() &&
          (await existingPath(root, path)
            .then((actual) => stat(actual))
            .then((value) => value.isDirectory())
            .catch(() => false)));
      return {
        name: entry.name,
        path,
        isDir,
        ignored: entry.name === ".git" || ignored.has(path),
      };
    }),
  );
  return out.sort(
    (a, b) =>
      Number(b.isDir) - Number(a.isDir) ||
      a.name.localeCompare(b.name, undefined, {
        numeric: true,
        sensitivity: "base",
      }),
  );
}

/** Upper bound on paths sent for Go to File, as for a local project. */
const MAX_INDEXED_FILES = 20_000;

/** Enumerate every file in the worktree, honoring .gitignore when it is a repository. */
async function enumerateHostFilePaths(
  root: string,
): Promise<FilePathsLoadResult> {
  let paths: string[];
  let repository = false;
  try {
    repository =
      (await git(root, ["rev-parse", "--is-inside-work-tree"])).trim() ===
      "true";
  } catch (error) {
    if (
      !String((error as { stderr?: string }).stderr).includes(
        "not a git repository",
      )
    )
      throw error;
  }
  if (repository) {
    const gitIndexPath = await resolveGitIndexPath(root);
    const gitIndexStamp = gitIndexPath
      ? await statGitIndex(gitIndexPath).catch(() => null)
      : null;
    paths = (
      await git(
        root,
        ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        8 * 1024 * 1024,
      )
    )
      .split("\0")
      .filter(Boolean);
    return { paths, gitIndexPath, gitIndexStamp };
  }
  paths = [];
  const pending = [""];
  while (pending.length && paths.length < 5000) {
    const dir = pending.pop()!;
    const entries = await readdir(resolve(root, dir), {
      withFileTypes: true,
    }).catch(() => []);
    for (const entry of entries) {
      if (entry.name === ".git" || entry.name === "node_modules") continue;
      const path = dir ? `${dir}/${entry.name}` : entry.name;
      if (entry.isDirectory()) pending.push(path);
      else if (entry.isFile()) paths.push(path);
    }
  }
  return { paths, gitIndexPath: null, gitIndexStamp: null };
}

const hostFilePathsCache = new FilePathsCache({
  // Host receives tool and directory refresh signals, but no continuous
  // recursive filesystem feed. GPUI watches only its own local checkouts.
  load: enumerateHostFilePaths,
});

/** Invalidate the cached workspace file list for a specific root or all workspaces. */
export function invalidateHostFilePaths(root?: string): void {
  hostFilePathsCache.invalidate(root);
}

/** Relative paths of the worktree's files, for fuzzy Go to File on the client. */
export async function indexHostFiles(
  root: string,
  refresh = false,
): Promise<string[]> {
  return (await hostFilePathsCache.get(root, refresh)).slice(
    0,
    MAX_INDEXED_FILES,
  );
}

/** Bounded filename search for the remote Explorer. */
export async function searchHostFiles(
  root: string,
  input: unknown,
  refresh = false,
): Promise<HostFileEntry[]> {
  if (typeof input !== "string" || input.length > 200)
    throw new Error("Invalid search");
  const query = input.trim().toLocaleLowerCase();
  if (!query) return [];
  return (await hostFilePathsCache.get(root, refresh))
    .filter((path) => path.toLocaleLowerCase().includes(query))
    .slice(0, 200)
    .map((path) => ({
      name: path.split("/").pop() || path,
      path,
      isDir: false,
      ignored: false,
    }));
}

type ContentSearchOptions = {
  query: string;
  caseSensitive: boolean;
  wholeWord: boolean;
  regex: boolean;
  include: string[];
  exclude: string[];
};

function searchOptions(input: unknown): ContentSearchOptions {
  if (!input || typeof input !== "object" || Array.isArray(input))
    throw new Error("Invalid search");
  const value = input as Record<string, unknown>;
  if (
    typeof value.query !== "string" ||
    value.query.length > 200 ||
    value.query.includes("\0") ||
    [value.include, value.exclude].some(
      (item) =>
        item !== undefined &&
        (typeof item !== "string" || item.length > 1000 || item.includes("\0")),
    )
  )
    throw new Error("Invalid search");
  for (const key of ["caseSensitive", "wholeWord", "regex"])
    if (value[key] !== undefined && typeof value[key] !== "boolean")
      throw new Error("Invalid search");
  const tokens = (item: unknown) =>
    (typeof item === "string" ? item : "")
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean);
  return {
    query: value.query.trim(),
    caseSensitive: value.caseSensitive === true,
    wholeWord: value.wholeWord === true,
    regex: value.regex === true,
    include: tokens(value.include),
    exclude: tokens(value.exclude),
  };
}

function searchColumn(line: string, options: ContentSearchOptions): number {
  if (options.regex) return 1;
  const pattern = new RegExp(
    options.query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
    options.caseSensitive ? "g" : "gi",
  );
  for (const match of line.matchAll(pattern)) {
    if (options.wholeWord) {
      const before = line[match.index - 1];
      const after = line[match.index + match[0].length];
      if (
        (before && /[\p{L}\p{N}_]/u.test(before)) ||
        (after && /[\p{L}\p{N}_]/u.test(after))
      )
        continue;
    }
    return match.index + 1;
  }
  return 0;
}

/** Search file contents with the same controls and result shape as local search. */
export async function searchHostContent(
  root: string,
  input: unknown,
): Promise<ProjectSearchResult> {
  const options = searchOptions(input);
  if (!options.query) return { matches: [], truncated: false };
  const args = ["grep", "--untracked", "-I", "-z", "-n"];
  if (!options.caseSensitive) args.push("-i");
  if (options.wholeWord) args.push("-w");
  args.push(options.regex ? "-E" : "-F", "-e", options.query, "--");
  args.push(
    ...options.include,
    ...options.exclude.map((glob) => `:(exclude)${glob}`),
  );
  try {
    const output = await git(root, args, 8 * 1024 * 1024);
    const matches: ProjectSearchMatch[] = [];
    let offset = 0;
    while (offset < output.length && matches.length < 501) {
      const pathEnd = output.indexOf("\0", offset);
      const lineEnd = output.indexOf("\0", pathEnd + 1);
      const previewEnd = output.indexOf("\n", lineEnd + 1);
      if (pathEnd < 0 || lineEnd < 0) break;
      const relative = output.slice(offset, pathEnd).replace(/\\/g, "/");
      const preview = output.slice(
        lineEnd + 1,
        previewEnd < 0 ? undefined : previewEnd,
      );
      offset = previewEnd < 0 ? output.length : previewEnd + 1;
      if (
        !relative ||
        !Number.isFinite(Number(output.slice(pathEnd + 1, lineEnd)))
      )
        continue;
      const path = workspacePath(root, relative);
      matches.push({
        path: path.split(sep).join("/"),
        relative,
        line: Number(output.slice(pathEnd + 1, lineEnd)),
        column: searchColumn(preview, options) || 1,
        preview,
      });
    }
    return { matches: matches.slice(0, 500), truncated: matches.length > 500 };
  } catch (reason) {
    const code = (reason as { code?: number | string }).code;
    if (code === 1 || code === "1") return { matches: [], truncated: false };
    if (
      !/not a git repository|not in a git directory|maxBuffer/i.test(
        String(reason),
      )
    )
      throw reason;
  }

  // Ordinary folders use a bounded text scan, like the local fallback.
  if (options.regex) return { matches: [], truncated: false };
  const matches: ProjectSearchMatch[] = [];
  const pending = [""];
  let files = 0;
  let truncated = false;
  while (pending.length && matches.length <= 500 && files < 5000) {
    const parent = pending.pop()!;
    const entries = await readdir(resolve(root, parent), {
      withFileTypes: true,
    }).catch(() => []);
    for (const entry of entries) {
      if (entry.name === ".git" || entry.name === "node_modules") continue;
      const relative = parent ? `${parent}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        pending.push(relative);
        continue;
      }
      if (!entry.isFile()) continue;
      files++;
      if (files > 5000) {
        truncated = true;
        break;
      }
      if (!matchesFilters(relative, options)) continue;
      let content: string;
      let path: string;
      try {
        path = await existingPath(root, relative);
        if ((await stat(path)).size > 512 * 1024) continue;
        content = await readHostFile(root, relative);
      } catch {
        continue;
      }
      for (const [index, line] of content.split(/\r?\n/).entries()) {
        const column = searchColumn(line, options);
        if (!column) continue;
        matches.push({
          path: path.split(sep).join("/"),
          relative,
          line: index + 1,
          column,
          preview: line,
        });
        if (matches.length > 500) {
          truncated = true;
          break;
        }
      }
      if (matches.length > 500) break;
    }
  }
  if (files >= 5000 && pending.length) truncated = true;
  return { matches: matches.slice(0, 500), truncated };
}

function matchesFilters(path: string, options: ContentSearchOptions): boolean {
  const matches = (glob: string) => {
    const normalized = glob.replace(/^\.\//, "");
    if (!/[?*]/.test(normalized))
      return path === normalized || path.startsWith(`${normalized}/`);
    const pattern = normalized
      .replace(/[.+^${}()|[\]\\]/g, "\\$&")
      .replace(/\*\*/g, "\u0000")
      .replace(/\*/g, "[^/]*")
      .replace(/\?/g, "[^/]")
      .replaceAll("\u0000", ".*");
    const regex = new RegExp(`^${pattern}$`);
    return (
      regex.test(path) ||
      (!normalized.includes("/") && regex.test(path.split("/").pop()!))
    );
  };
  return (
    (!options.include.length || options.include.some(matches)) &&
    !options.exclude.some(matches)
  );
}

export async function readHostFile(
  root: string,
  input: unknown,
): Promise<string> {
  const path = await existingPath(root, input);
  const info = await stat(path);
  if (!info.isFile()) throw new Error("Path is not a file");
  if (info.size > MAX_FILE) throw new Error("File is too large to preview");
  const bytes = await readFile(path);
  if (bytes.includes(0)) throw new Error("Binary file cannot be previewed");
  return bytes.toString("utf8");
}

export async function writeHostFile(
  root: string,
  input: unknown,
  expected: unknown,
  content: unknown,
) {
  if (
    typeof expected !== "string" ||
    typeof content !== "string" ||
    Buffer.byteLength(content, "utf8") > MAX_FILE ||
    content.includes("\0")
  )
    throw new Error("Invalid file content");
  const path = await existingPath(root, input);
  const current = await readHostFile(root, input);
  if (current !== expected)
    throw new Error("File changed on the host; reload before saving");
  await writeFile(path, content, "utf8");
  invalidateHostFilePaths(root);
}

/** Create a new file or folder under an existing workspace directory. */
export async function createHostPath(
  root: string,
  parent: unknown,
  name: unknown,
  isDir: unknown,
): Promise<string> {
  if (
    typeof name !== "string" ||
    typeof isDir !== "boolean" ||
    !name ||
    name.length > 4096 ||
    name.includes("\0") ||
    /^[\\/]/.test(name)
  )
    throw new Error("Invalid file name");
  const parts = name.replace(/[\\/]+$/, "").split(/[\\/]/);
  if (
    !parts.length ||
    parts.some(
      (part) =>
        !part ||
        part === "." ||
        part === ".." ||
        part.toLowerCase() === ".git" ||
        part.length > 255 ||
        /^\s+$/.test(part),
    )
  )
    throw new Error("Invalid file name");
  let directory = await existingPath(root, parent, true);
  if (!(await stat(directory)).isDirectory())
    throw new Error("Path is not a directory");
  for (const part of parts.slice(0, -1)) {
    const candidate = workspacePath(
      root,
      relative(root, resolve(directory, part)),
    );
    await mkdir(candidate).catch((reason: NodeJS.ErrnoException) => {
      if (reason.code !== "EEXIST") throw reason;
    });
    directory = await existingPath(root, relative(root, candidate));
    if (!(await stat(directory)).isDirectory())
      throw new Error("Path is not a directory");
  }
  const path = workspacePath(
    root,
    relative(root, resolve(directory, parts.at(-1)!)),
  );
  if (isDir) await mkdir(path);
  else {
    const file = await open(path, "wx");
    await file.close();
  }
  invalidateHostFilePaths(root);
  return relative(root, path).split(sep).join("/");
}

export const HOST_CONCURRENCY = 8;
export const MAX_GIT_PATH_CHUNK_COUNT = 200;
export const MAX_GIT_PATH_CHUNK_BYTES = 16_384;
export const MAX_GIT_PATHSPEC_ARGS = 256;
// Keep pathspec chunks safely under Windows' 32 KiB CreateProcess command-line limit and Unix ARG_MAX.
export const MAX_GIT_PATHSPEC_BYTES = 16 * 1024;

export function chunkGitPathspecs(
  paths: readonly string[],
  maxArgs = MAX_GIT_PATHSPEC_ARGS,
  maxBytes = MAX_GIT_PATHSPEC_BYTES,
): string[][] {
  const limitArgs = Math.max(1, maxArgs);
  const chunks: string[][] = [];
  let current: string[] = [];
  let currentBytes = 0;
  for (const path of paths) {
    // Account for quoting and separator overhead per argument.
    const argBytes = Buffer.byteLength(path, "utf8") + 4;
    if (
      current.length > 0 &&
      (current.length >= limitArgs || currentBytes + argBytes > maxBytes)
    ) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(path);
    currentBytes += argBytes;
  }
  if (current.length > 0) chunks.push(current);
  return chunks;
}

export async function mapWithConcurrency<T, R>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  if (items.length === 0) return [];
  const limit = Math.max(1, Math.min(concurrency, items.length));
  const results = new Array<R>(items.length);
  let next = 0;
  await Promise.all(
    Array.from({ length: limit }, async () => {
      while (next < items.length) {
        const index = next++;
        results[index] = await worker(items[index], index);
      }
    }),
  );
  return results;
}

export function chunkGitPaths(
  paths: readonly string[],
  maxBytes = MAX_GIT_PATH_CHUNK_BYTES,
  maxCount = MAX_GIT_PATH_CHUNK_COUNT,
): string[][] {
  const chunks: string[][] = [];
  let current: string[] = [];
  let currentBytes = 0;
  for (const path of paths) {
    // Account for quoting and separating space on Windows CreateProcess command lines.
    const itemBytes = Buffer.byteLength(path, "utf8") + 3;
    if (
      current.length > 0 &&
      (current.length >= maxCount || currentBytes + itemBytes > maxBytes)
    ) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(path);
    currentBytes += itemBytes;
  }
  if (current.length > 0) chunks.push(current);
  return chunks;
}

async function runChunkedGitPaths(
  root: string,
  prefixArgs: string[],
  paths: readonly string[],
): Promise<void> {
  for (const chunk of chunkGitPaths(paths)) {
    await git(root, [...prefixArgs, "--", ...chunk]);
  }
}

function statusName(code: string): string {
  if (code === "??") return "untracked";
  if (code.includes("D")) return "deleted";
  if (code.includes("A") || code.includes("?")) return "added";
  return "modified";
}

type GitStatusEntry = {
  code: string;
  relative: string;
  status: string;
  staged: boolean;
  unstaged: boolean;
};

function parsePorcelainStatus(statusText: string): GitStatusEntry[] {
  const parts = statusText.split("\0");
  const entries: GitStatusEntry[] = [];
  for (let index = 0; index < parts.length; index++) {
    const item = parts[index];
    if (!item || item.length < 4) continue;
    const code = item.slice(0, 2);
    const path = item.slice(3);
    if (code.includes("R") || code.includes("C")) index++;
    entries.push({
      code,
      relative: path,
      status: statusName(code),
      staged: code[0] !== " " && code !== "??",
      unstaged: code[1] !== " " || code === "??",
    });
  }
  return entries;
}

function resolveDefaultBranch(
  defaultText: string,
  remoteText: string,
  originRefsText: string,
): string {
  let defaultBranch = defaultText.trim().replace(/^origin\//, "");
  if (!defaultBranch && remoteText.trim()) {
    const originRefs = new Set(originRefsText.split(/\r?\n/).filter(Boolean));
    if (originRefs.has("refs/remotes/origin/main")) defaultBranch = "main";
    else if (originRefs.has("refs/remotes/origin/master"))
      defaultBranch = "master";
  }
  return defaultBranch;
}

async function hostGitFileStatus(
  root: string,
  relativePath: string,
): Promise<GitStatusEntry | undefined> {
  const statusText = await git(root, [
    "--literal-pathspecs",
    "status",
    "--porcelain=v1",
    "-z",
    "--untracked-files=all",
    "--",
    relativePath,
  ]).catch((error) => {
    if (String(error).includes("not a git repository")) return "";
    throw error;
  });
  return parsePorcelainStatus(statusText).find(
    (entry) => entry.relative === relativePath,
  );
}

function parseNumstat(
  numstat: string,
): Map<string, { additions: number; deletions: number }> {
  const counts = new Map<string, { additions: number; deletions: number }>();
  for (const line of numstat.split("\n")) {
    const match = /^(\d+|-)\t(\d+|-)\t(.+)$/.exec(line);
    if (match)
      counts.set(match[3], {
        additions: Number(match[1]) || 0,
        deletions: Number(match[2]) || 0,
      });
  }
  return counts;
}

/** False outside a working tree; throws when Git cannot read the repository. */
export async function isInsideWorkTree(root: string): Promise<boolean> {
  // An ordinary folder has an empty Changes view, just as it does locally.
  const repository = await git(root, [
    "rev-parse",
    "--is-inside-work-tree",
  ]).catch((error) => {
    if (String(error).includes("not a git repository")) return "";
    throw error;
  });
  return repository.trim() === "true";
}

async function countUntrackedLines(
  root: string,
  untrackedEntries: readonly GitStatusEntry[],
): Promise<number[]> {
  return mapWithConcurrency(
    untrackedEntries,
    HOST_CONCURRENCY,
    async (entry) => {
      try {
        const fullPath = resolve(root, entry.relative);
        const info = await lstat(fullPath);
        if (info.size <= MAX_FILE && info.isFile()) {
          const content = await readFile(fullPath, "utf8");
          return content
            ? content.split("\n").length - Number(content.endsWith("\n"))
            : 0;
        }
      } catch {
        /* a file may change during refresh */
      }
      return 0;
    },
  );
}

function buildChangedFiles(
  parsedEntries: readonly GitStatusEntry[],
  counts: ReadonlyMap<string, { additions: number; deletions: number }>,
  untrackedEntries: readonly GitStatusEntry[],
  untrackedCounts: readonly number[],
): { files: GitChangedFile[]; additions: number; deletions: number } {
  const untrackedAdditions = new Map<string, number>();
  for (let index = 0; index < untrackedEntries.length; index++) {
    untrackedAdditions.set(
      untrackedEntries[index].relative,
      untrackedCounts[index],
    );
  }

  const files: GitChangedFile[] = parsedEntries.map((entry) => {
    const count = counts.get(entry.relative) ?? { additions: 0, deletions: 0 };
    const additions =
      entry.code === "??"
        ? (untrackedAdditions.get(entry.relative) ?? 0)
        : count.additions;
    return {
      path: entry.relative,
      relative: entry.relative,
      status: entry.status,
      additions,
      deletions: count.deletions,
      staged: entry.staged,
      unstaged: entry.unstaged,
    };
  });
  files.sort((a, b) => a.relative.localeCompare(b.relative));
  return {
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
  };
}

export async function hostGitBranch(root: string): Promise<string | null> {
  const branchText = await git(root, [
    "symbolic-ref",
    "--quiet",
    "--short",
    "HEAD",
  ]).catch(() => "");
  return branchText.trim() || null;
}

export async function hostGitRemoteDefaultBranch(root: string): Promise<{
  remote: string | null;
  defaultBranch: string | null;
}> {
  const [remoteText, defaultText, originRefsText] = await Promise.all([
    git(root, ["remote", "get-url", "origin"]).catch(() => ""),
    git(root, [
      "symbolic-ref",
      "--quiet",
      "--short",
      "refs/remotes/origin/HEAD",
    ]).catch(() => ""),
    git(root, [
      "for-each-ref",
      "--format=%(refname)",
      "refs/remotes/origin/main",
      "refs/remotes/origin/master",
    ]).catch(() => ""),
  ]);
  const defaultBranch = resolveDefaultBranch(
    defaultText,
    remoteText,
    originRefsText,
  );
  return {
    remote: remoteText.trim() ? "origin" : null,
    defaultBranch: defaultBranch || null,
  };
}

/** Resolves `origin` remote presence and default branch using 2 git subprocesses. */
export async function hostGitRemoteDefaultBranchFast(root: string): Promise<{
  remote: string | null;
  defaultBranch: string | null;
}> {
  const [remoteText, refsText] = await Promise.all([
    git(root, ["remote", "get-url", "origin"]).catch(() => ""),
    git(root, [
      "for-each-ref",
      "--format=%(refname)%09%(symref:short)",
      "refs/remotes/origin/HEAD",
      "refs/remotes/origin/main",
      "refs/remotes/origin/master",
    ]).catch(() => ""),
  ]);
  let defaultText = "";
  const originRefs: string[] = [];
  for (const line of refsText.split(/\r?\n/)) {
    if (!line) continue;
    const [refname, symref = ""] = line.split("\t");
    if (refname === "refs/remotes/origin/HEAD") {
      if (symref.trim()) defaultText = symref.trim();
    } else if (refname) {
      originRefs.push(refname);
    }
  }
  const defaultBranch = resolveDefaultBranch(
    defaultText,
    remoteText,
    originRefs.join("\n"),
  );
  return {
    remote: remoteText.trim() ? "origin" : null,
    defaultBranch: defaultBranch || null,
  };
}

export type GitSyncStatus = {
  branch: string | null;
  files: number;
  remote: string | null;
  upstream: string | null;
  defaultBranch: string | null;
  ahead: number;
  behind: number;
  aheadOfDefault: number;
};

type ParsedPorcelainV2Status = {
  branch: string | null;
  branchOid: string | null;
  upstream: string | null;
  hasUpstreamAb: boolean;
  ahead: number;
  behind: number;
  files: number;
};

function parsePorcelainV2Status(statusText: string): ParsedPorcelainV2Status {
  const parts = statusText.split("\0");
  let branch: string | null = null;
  let branchOid: string | null = null;
  let upstream: string | null = null;
  let hasUpstreamAb = false;
  let ahead = 0;
  let behind = 0;
  let files = 0;

  for (let index = 0; index < parts.length; index++) {
    const item = parts[index];
    if (!item) continue;
    if (item.startsWith("# ")) {
      if (item.startsWith("# branch.oid ")) {
        branchOid = item.slice("# branch.oid ".length).trim() || null;
      } else if (item.startsWith("# branch.head ")) {
        const head = item.slice("# branch.head ".length).trim();
        branch = head && head !== "(detached)" ? head : null;
      } else if (item.startsWith("# branch.upstream ")) {
        upstream = item.slice("# branch.upstream ".length).trim() || null;
      } else if (item.startsWith("# branch.ab ")) {
        const match = /^# branch\.ab \+(\d+) -(\d+)$/.exec(item);
        if (match) {
          ahead = Number(match[1]) || 0;
          behind = Number(match[2]) || 0;
          hasUpstreamAb = true;
        }
      }
      continue;
    }
    if (item.startsWith("2 ")) {
      files++;
      // Rename/copy entries in -z mode are followed by an extra NUL-terminated original path.
      index++;
      continue;
    }
    if (
      item.startsWith("1 ") ||
      item.startsWith("u ") ||
      item.startsWith("? ")
    ) {
      files++;
    }
  }

  return {
    branch,
    branchOid,
    upstream: hasUpstreamAb ? upstream : null,
    hasUpstreamAb,
    ahead,
    behind,
    files,
  };
}

/**
 * Lightweight branch, file-count, and sync metadata query for `project.git`.
 * Spawns at most 4 git subprocesses and performs 0 untracked file disk reads.
 */
export async function hostGitSyncStatus(root: string): Promise<GitSyncStatus> {
  let statusText: string;
  try {
    statusText = await git(root, [
      "status",
      "--porcelain=v2",
      "--branch",
      "-z",
      "--untracked-files=all",
    ]);
  } catch (error) {
    const message = String(error);
    if (
      message.includes("not a git repository") ||
      message.includes("must be run in a work tree")
    ) {
      return {
        branch: null,
        files: 0,
        remote: null,
        upstream: null,
        defaultBranch: null,
        ahead: 0,
        behind: 0,
        aheadOfDefault: 0,
      };
    }
    throw error;
  }

  const parsed = parsePorcelainV2Status(statusText);
  const { remote, defaultBranch } = await hostGitRemoteDefaultBranchFast(root);

  let ahead = parsed.ahead;
  let behind = parsed.behind;
  let aheadOfDefault = 0;

  if (defaultBranch && parsed.branchOid !== "(initial)") {
    if (
      parsed.upstream &&
      parsed.hasUpstreamAb &&
      parsed.upstream === `origin/${defaultBranch}`
    ) {
      aheadOfDefault = ahead;
    } else if (!parsed.upstream) {
      const fallbackText = await git(root, [
        "rev-list",
        "--left-right",
        "--count",
        `origin/${defaultBranch}...HEAD`,
      ]).catch(() => "");
      const [fallbackBehind, fallbackAhead] = fallbackText
        .trim()
        .split(/\s+/)
        .map(Number);
      behind = fallbackBehind || 0;
      ahead = fallbackAhead || 0;
      aheadOfDefault = ahead;
    } else {
      const aheadText = await git(root, [
        "rev-list",
        "--count",
        `origin/${defaultBranch}..HEAD`,
      ]).catch(() => "0");
      aheadOfDefault = Number(aheadText.trim()) || 0;
    }
  }

  return {
    branch: parsed.branch,
    files: parsed.files,
    remote,
    upstream: parsed.upstream,
    defaultBranch,
    ahead,
    behind,
    aheadOfDefault,
  };
}

export async function hostGitDiffStats(root: string): Promise<{
  files: number;
  additions: number;
  deletions: number;
}> {
  if (!(await isInsideWorkTree(root))) {
    return { files: 0, additions: 0, deletions: 0 };
  }
  const [statusText, numstat] = await Promise.all([
    git(root, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
    git(root, [
      "diff",
      "--no-ext-diff",
      "--no-textconv",
      "--numstat",
      "HEAD",
      "--",
    ]).catch(() => ""),
  ]);
  const counts = parseNumstat(numstat);
  const parsedEntries = parsePorcelainStatus(statusText);
  const untrackedEntries = parsedEntries.filter((entry) => entry.code === "??");
  const untrackedCounts = await countUntrackedLines(root, untrackedEntries);
  const { files, additions, deletions } = buildChangedFiles(
    parsedEntries,
    counts,
    untrackedEntries,
    untrackedCounts,
  );
  return { files: files.length, additions, deletions };
}

export async function hostGitWorkingTreeFiles(root: string): Promise<{
  repository: boolean;
  branch: string | null;
  files: GitChangedFile[];
  additions: number;
  deletions: number;
}> {
  if (!(await isInsideWorkTree(root))) {
    return {
      repository: false,
      branch: null,
      files: [],
      additions: 0,
      deletions: 0,
    };
  }
  const [branch, statusText, numstat] = await Promise.all([
    hostGitBranch(root),
    git(root, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
    git(root, [
      "diff",
      "--no-ext-diff",
      "--no-textconv",
      "--numstat",
      "HEAD",
      "--",
    ]).catch(() => ""),
  ]);
  const counts = parseNumstat(numstat);
  const parsedEntries = parsePorcelainStatus(statusText);
  const untrackedEntries = parsedEntries.filter((entry) => entry.code === "??");
  const untrackedCounts = await countUntrackedLines(root, untrackedEntries);
  const { files, additions, deletions } = buildChangedFiles(
    parsedEntries,
    counts,
    untrackedEntries,
    untrackedCounts,
  );
  return { repository: true, branch, files, additions, deletions };
}

async function hostGitUpstream(root: string): Promise<string | null> {
  const upstreamText = await git(root, [
    "rev-parse",
    "--abbrev-ref",
    "--symbolic-full-name",
    "@{upstream}",
  ]).catch(() => "");
  return upstreamText.trim() || null;
}

export async function hostGitAheadCount(root: string): Promise<number> {
  const [upstream, countsText] = await Promise.all([
    hostGitUpstream(root),
    git(root, [
      "rev-list",
      "--left-right",
      "--count",
      "@{upstream}...HEAD",
    ]).catch(() => ""),
  ]);
  if (upstream) {
    const [, ahead] = countsText.trim().split(/\s+/).map(Number);
    return ahead || 0;
  }
  const { defaultBranch } = await hostGitRemoteDefaultBranch(root);
  if (!defaultBranch) return 0;
  const fallback = await git(root, [
    "rev-list",
    "--left-right",
    "--count",
    `origin/${defaultBranch}...HEAD`,
  ]).catch(() => "");
  const [, ahead] = fallback.trim().split(/\s+/).map(Number);
  return ahead || 0;
}

export async function hostGitIndex(root: string): Promise<GitDiffIndex> {
  if (!(await isInsideWorkTree(root))) {
    return {
      branch: null,
      head: null,
      files: [],
      additions: 0,
      deletions: 0,
      remote: null,
      upstream: null,
      defaultBranch: null,
      ahead: 0,
      behind: 0,
      aheadOfDefault: 0,
      headPushed: false,
    };
  }
  const [
    branch,
    headText,
    statusText,
    numstat,
    { remote, defaultBranch },
    upstream,
    countsText,
    headPushedText,
  ] = await Promise.all([
    hostGitBranch(root),
    git(root, ["rev-parse", "--verify", "HEAD"]).catch(() => ""),
    git(root, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
    git(root, [
      "diff",
      "--no-ext-diff",
      "--no-textconv",
      "--numstat",
      "HEAD",
      "--",
    ]).catch(() => ""),
    hostGitRemoteDefaultBranch(root),
    hostGitUpstream(root),
    git(root, [
      "rev-list",
      "--left-right",
      "--count",
      "@{upstream}...HEAD",
    ]).catch(() => ""),
    git(root, [
      "for-each-ref",
      "--count=1",
      "--contains",
      "HEAD",
      "refs/remotes",
    ]).catch(() => ""),
  ]);
  let [behind, ahead] = countsText.trim().split(/\s+/).map(Number);
  const headPushed = Boolean(headPushedText.trim());
  const counts = parseNumstat(numstat);
  const parsedEntries = parsePorcelainStatus(statusText);
  const untrackedEntries = parsedEntries.filter((entry) => entry.code === "??");

  const [fallbackText, aheadOfDefaultText, untrackedCounts] = await Promise.all(
    [
      !upstream && defaultBranch
        ? git(root, [
            "rev-list",
            "--left-right",
            "--count",
            `origin/${defaultBranch}...HEAD`,
          ]).catch(() => "")
        : Promise.resolve(""),
      defaultBranch
        ? git(root, [
            "rev-list",
            "--count",
            `origin/${defaultBranch}..HEAD`,
          ]).catch(() => "0")
        : Promise.resolve("0"),
      countUntrackedLines(root, untrackedEntries),
    ],
  );
  if (!upstream && defaultBranch) {
    [behind, ahead] = fallbackText.trim().split(/\s+/).map(Number);
  }
  const aheadOfDefault = defaultBranch
    ? Number(aheadOfDefaultText.trim()) || 0
    : 0;

  const { files, additions, deletions } = buildChangedFiles(
    parsedEntries,
    counts,
    untrackedEntries,
    untrackedCounts,
  );
  return {
    branch,
    head: headText.trim() || null,
    files,
    additions,
    deletions,
    remote,
    upstream,
    defaultBranch,
    ahead: ahead || 0,
    behind: behind || 0,
    aheadOfDefault,
    headPushed,
  };
}

async function gitBlob(root: string, spec: string) {
  try {
    const text = await git(root, ["show", spec], MAX_FILE + 1024);
    return { text, binary: text.includes("\0"), tooLarge: false };
  } catch (error) {
    return {
      text: "",
      binary: false,
      tooLarge: String(error).includes("maxBuffer"),
    };
  }
}

const NS_PER_SEC = 1_000_000_000n;

function splitUnixNs(ns: bigint): [number, number] {
  let sec = ns / NS_PER_SEC;
  let nsec = ns % NS_PER_SEC;
  if (nsec < 0n) {
    sec -= 1n;
    nsec += NS_PER_SEC;
  }
  return [Number(sec), Number(nsec)];
}

function isMissing(error: unknown): boolean {
  const code = (error as NodeJS.ErrnoException).code;
  return code === "ENOENT" || code === "ENOTDIR";
}

/**
 * The file `input` names, held to the same rule as reading it: nothing outside
 * the workspace is looked at, so not even whether a file exists there shows.
 * A link that leads outside stands for itself. Null when nothing is there.
 */
async function versionedPath(
  root: string,
  input: string,
): Promise<{ path: string; link: boolean } | null> {
  const path = workspacePath(root, input);
  let parent = dirname(path);
  let missing = false;
  while (parent !== root) {
    try {
      await existingPath(root, parent);
      break;
    } catch (error) {
      if (!isMissing(error)) throw error;
      missing = true;
      parent = dirname(parent);
    }
  }
  if (missing) return null;
  try {
    if (!(await lstat(path)).isSymbolicLink())
      return { path: await existingPath(root, path), link: false };
  } catch (error) {
    if (isMissing(error)) return null;
    throw error;
  }
  return existingPath(root, path).then(
    (actual) => ({ path: actual, link: false }),
    () => ({ path, link: true }),
  );
}

/** Keeps a 64-bit ID exact as a JSON number; only its changes matter. */
const jsonId = (id: bigint) => Number(BigInt.asUintN(53, id));

async function statDiskVersion(
  root: string,
  input: string,
): Promise<GitDiskVersion | null> {
  const file = await versionedPath(root, input);
  if (!file) return null;
  try {
    const info = await (file.link ? lstat : stat)(file.path, { bigint: true });
    const disk: GitDiskVersion = {
      len: Number(info.size),
      modifiedNs: info.mtimeNs.toString(),
      createdNs: info.birthtimeNs > 0n ? info.birthtimeNs.toString() : null,
    };
    if (process.platform !== "win32") {
      const [ctime, ctimeNsec] = splitUnixNs(info.ctimeNs);
      disk.dev = jsonId(info.dev);
      disk.ino = jsonId(info.ino);
      disk.ctime = ctime;
      disk.ctimeNsec = ctimeNsec;
    }
    return disk;
  } catch (error) {
    if (isMissing(error)) return null;
    throw error;
  }
}

/** Clients send longer lists in parts of this size (`scm/review.rs`). */
export const MAX_DIFF_VERSION_FILES = 1000;

export async function hostFileDiffVersions(
  root: string,
  head: unknown,
  files: unknown,
): Promise<Record<string, GitFileDiffVersion>> {
  if (head != null && typeof head !== "string")
    throw new Error("Invalid HEAD revision");
  if (!Array.isArray(files)) throw new Error("Invalid file list");
  if (files.length > MAX_DIFF_VERSION_FILES)
    throw new Error(
      `Too many files in one request (at most ${MAX_DIFF_VERSION_FILES})`,
    );

  const entries: Array<{
    relative: string;
    normalized: string;
    staged: boolean;
    unstaged: boolean;
  }> = [];
  const seenNormalized = new Set<string>();
  const uniquePaths: string[] = [];
  for (const item of files) {
    if (!item || typeof item !== "object" || Array.isArray(item))
      throw new Error("Invalid file entry");
    const record = item as Record<string, unknown>;
    if (typeof record.relative !== "string")
      throw new Error("Invalid workspace path");
    const absPath = workspacePath(root, record.relative);
    const normalized = relative(root, absPath).split(sep).join("/");
    entries.push({
      relative: record.relative,
      normalized,
      staged: record.staged === true,
      unstaged: record.unstaged === true,
    });
    if (normalized && !seenNormalized.has(normalized)) {
      seenNormalized.add(normalized);
      uniquePaths.push(normalized);
    }
  }
  if (entries.length === 0) return {};

  const chunks = chunkGitPathspecs(uniquePaths);
  const [listings, unstagedDisk] = await Promise.all([
    mapWithConcurrency(chunks, HOST_CONCURRENCY, (chunk) =>
      git(root, [
        "--literal-pathspecs",
        "ls-files",
        "--stage",
        "-z",
        "--",
        ...chunk,
      ]),
    ),
    mapWithConcurrency(entries, HOST_CONCURRENCY, async (entry) =>
      entry.unstaged ? statDiskVersion(root, entry.relative) : null,
    ),
  ]);

  const index = new Map<string, string>();
  for (const listing of listings) {
    for (const record of listing.split("\0")) {
      const tab = record.indexOf("\t");
      if (tab === -1) continue;
      const version = record.slice(0, tab);
      const path = record.slice(tab + 1);
      index.set(path, `${index.get(path) ?? ""}${version}\n`);
    }
  }

  const normalizedHead = head ?? null;

  const versions: Record<string, GitFileDiffVersion> = {};
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    const indexed = index.get(entry.normalized) ?? "";
    if (entry.staged) {
      versions[`staged:${entry.relative}`] = {
        index: indexed,
        head: normalizedHead,
        disk: null,
      };
    }
    if (entry.unstaged) {
      versions[`unstaged:${entry.relative}`] = {
        index: indexed,
        head: null,
        disk: unstagedDisk[i],
      };
    }
  }
  return versions;
}

export type GitBatchBlob = {
  bytes: Buffer;
  binary: boolean;
  tooLarge: boolean;
  missing: boolean;
};

/** Hard server cap on files accepted in a single batch diff RPC. */
export const MAX_DIFF_BATCH_FILES = 64;

/** Serialized JSON byte budget per batch diff response (safely below 16 MiB MAX_BODY). */
export const MAX_BATCH_DIFF_RESPONSE_BYTES = 12 * 1024 * 1024;

async function gitShowBlob(
  root: string,
  spec: string,
  maxFileBytes = MAX_FILE,
): Promise<GitBatchBlob> {
  try {
    const { stdout } = await exec(
      "git",
      ["-c", "core.pager=cat", "show", spec],
      {
        cwd: root,
        timeout: 30_000,
        maxBuffer: maxFileBytes + 1024,
        encoding: "buffer",
        env: {
          ...process.env,
          LC_ALL: "C",
          GIT_TERMINAL_PROMPT: "0",
          GIT_OPTIONAL_LOCKS: "0",
        },
      },
    );
    const bytes = Buffer.isBuffer(stdout) ? stdout : Buffer.from(stdout);
    if (bytes.length > maxFileBytes) {
      return {
        bytes: Buffer.alloc(0),
        binary: false,
        tooLarge: true,
        missing: false,
      };
    }
    return {
      bytes,
      binary: bytes.includes(0),
      tooLarge: false,
      missing: false,
    };
  } catch (error) {
    if (String(error).includes("maxBuffer")) {
      return {
        bytes: Buffer.alloc(0),
        binary: false,
        tooLarge: true,
        missing: false,
      };
    }
    return {
      bytes: Buffer.alloc(0),
      binary: false,
      tooLarge: false,
      missing: true,
    };
  }
}

/**
 * Reads multiple Git object specs through a single streaming `git cat-file --batch`
 * pipeline. Objects larger than `maxFileBytes` are discarded on the fly without
 * buffering them in memory.
 */
export async function gitCatFileBatch(
  root: string,
  specs: readonly string[],
  maxFileBytes = MAX_FILE,
): Promise<Map<string, GitBatchBlob>> {
  const uniqueSpecs: string[] = [];
  const seen = new Set<string>();
  for (const spec of specs) {
    if (!seen.has(spec)) {
      seen.add(spec);
      uniqueSpecs.push(spec);
    }
  }
  const results = new Map<string, GitBatchBlob>();
  if (uniqueSpecs.length === 0) return results;

  const batchSpecs: string[] = [];
  const fallbackSpecs: string[] = [];
  for (const spec of uniqueSpecs) {
    if (spec.includes("\n") || spec.includes("\r") || spec.includes("\0")) {
      fallbackSpecs.push(spec);
    } else {
      batchSpecs.push(spec);
    }
  }

  if (batchSpecs.length > 0) {
    await new Promise<void>((resolvePromise, rejectPromise) => {
      const child = spawn(
        "git",
        ["-c", "core.pager=cat", "cat-file", "--batch"],
        {
          cwd: root,
          stdio: ["pipe", "pipe", "pipe"],
          env: {
            ...process.env,
            LC_ALL: "C",
            GIT_TERMINAL_PROMPT: "0",
            GIT_OPTIONAL_LOCKS: "0",
          },
        },
      );

      const stderrChunks: Buffer[] = [];
      let settled = false;
      const fail = (error: Error) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        child.kill();
        rejectPromise(error);
      };

      const timer = setTimeout(() => {
        fail(new Error("git cat-file --batch timed out"));
      }, 30_000);

      let specIndex = 0;
      let mode: "header" | "body" | "newline" = "header";
      let headerBuf: Buffer = Buffer.alloc(0);
      let bodyRemaining = 0;
      let bodyChunks: Buffer[] = [];
      let discardBody = false;
      let currentTooLarge = false;
      let currentIsBlob = false;

      child.stdout.on("data", (chunk: Buffer) => {
        if (settled) return;
        let offset = 0;
        while (offset < chunk.length) {
          if (mode === "header") {
            const nl = chunk.indexOf(0x0a, offset);
            if (nl === -1) {
              headerBuf =
                headerBuf.length === 0
                  ? Buffer.from(chunk.subarray(offset))
                  : Buffer.concat([headerBuf, chunk.subarray(offset)]);
              break;
            }
            const lineBuf =
              headerBuf.length === 0
                ? chunk.subarray(offset, nl)
                : Buffer.concat([headerBuf, chunk.subarray(offset, nl)]);
            headerBuf = Buffer.alloc(0);
            offset = nl + 1;

            const spec = batchSpecs[specIndex];
            if (spec === undefined) {
              fail(
                new Error("Unexpected extra output from git cat-file --batch"),
              );
              return;
            }
            const header = lineBuf.toString("utf8");
            if (
              header === `${spec} missing` ||
              header === `${spec} ambiguous` ||
              header === `${spec} excluded`
            ) {
              results.set(spec, {
                bytes: Buffer.alloc(0),
                binary: false,
                tooLarge: false,
                missing: true,
              });
              specIndex++;
              continue;
            }
            const match = /^([0-9a-f]{40,64}) (\S+) (\d+)$/i.exec(header);
            if (!match) {
              fail(
                new Error(
                  `Unexpected git cat-file --batch header: ${header.slice(0, 120)}`,
                ),
              );
              return;
            }
            const objType = match[2];
            const size = Number(match[3]);
            if (!Number.isSafeInteger(size) || size < 0) {
              fail(new Error("Invalid object size from git cat-file --batch"));
              return;
            }
            currentIsBlob = objType === "blob";
            currentTooLarge = currentIsBlob && size > maxFileBytes;
            discardBody = !currentIsBlob || currentTooLarge;
            bodyRemaining = size;
            bodyChunks = [];
            mode = size > 0 ? "body" : "newline";
          } else if (mode === "body") {
            const take = Math.min(bodyRemaining, chunk.length - offset);
            if (!discardBody) {
              bodyChunks.push(
                Buffer.from(chunk.subarray(offset, offset + take)),
              );
            }
            offset += take;
            bodyRemaining -= take;
            if (bodyRemaining === 0) {
              mode = "newline";
            }
          } else {
            if (chunk[offset] !== 0x0a) {
              fail(
                new Error("Missing trailing newline in git cat-file --batch"),
              );
              return;
            }
            offset += 1;
            const spec = batchSpecs[specIndex++];
            if (!currentIsBlob) {
              results.set(spec, {
                bytes: Buffer.alloc(0),
                binary: false,
                tooLarge: false,
                missing: true,
              });
            } else if (currentTooLarge) {
              results.set(spec, {
                bytes: Buffer.alloc(0),
                binary: false,
                tooLarge: true,
                missing: false,
              });
            } else {
              const bytes =
                bodyChunks.length === 0
                  ? Buffer.alloc(0)
                  : bodyChunks.length === 1
                    ? bodyChunks[0]
                    : Buffer.concat(bodyChunks);
              results.set(spec, {
                bytes,
                binary: bytes.includes(0),
                tooLarge: false,
                missing: false,
              });
            }
            bodyChunks = [];
            mode = "header";
          }
        }
      });

      child.stderr.on("data", (chunk: Buffer) => stderrChunks.push(chunk));
      child.stdin.on("error", () => {});
      child.on("error", (error) => fail(error));
      child.on("close", (code) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (
          code !== 0 ||
          specIndex !== batchSpecs.length ||
          mode !== "header" ||
          headerBuf.length !== 0
        ) {
          const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
          rejectPromise(
            new Error(stderr || `git cat-file --batch exited ${code}`),
          );
          return;
        }
        resolvePromise();
      });

      child.stdin.end(`${batchSpecs.join("\n")}\n`, "utf8");
    });
  }

  if (fallbackSpecs.length > 0) {
    const fallbackBlobs = await mapWithConcurrency(
      fallbackSpecs,
      HOST_CONCURRENCY,
      (spec) => gitShowBlob(root, spec, maxFileBytes),
    );
    for (let i = 0; i < fallbackSpecs.length; i++) {
      results.set(fallbackSpecs[i], fallbackBlobs[i]);
    }
  }

  return results;
}

/**
 * Slices batch diff items so the serialized JSON payload stays within
 * `maxResponseBytes`. Always includes at least one item to guarantee progress.
 */
export function sliceBatchDiffItems(
  items: readonly GitFileDiffBatchItem[],
  maxResponseBytes = MAX_BATCH_DIFF_RESPONSE_BYTES,
): GitFileDiffsBatchResult {
  if (items.length === 0) {
    return { items: [], nextOffset: null };
  }
  const budget = Math.max(1, maxResponseBytes);
  const sliced: GitFileDiffBatchItem[] = [];
  let bytes = 64; // JSON envelope overhead
  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    const itemBytes = Buffer.byteLength(JSON.stringify(item), "utf8") + 1;
    if (sliced.length > 0 && bytes + itemBytes > budget) {
      return { items: sliced, nextOffset: i };
    }
    sliced.push(item);
    bytes += itemBytes;
  }
  return { items: sliced, nextOffset: null };
}

export async function hostFileDiffsBatch(
  root: string,
  files: unknown,
  options?: { maxResponseBytes?: number },
): Promise<GitFileDiffsBatchResult> {
  if (!Array.isArray(files)) throw new Error("Invalid file list");
  if (files.length > MAX_DIFF_BATCH_FILES)
    throw new Error(
      `Too many files in one request (at most ${MAX_DIFF_BATCH_FILES})`,
    );
  if (files.length === 0) return { items: [], nextOffset: null };

  type Prepared =
    | { ok: false; error: string }
    | {
        ok: true;
        relativePath: string;
        staged: boolean | undefined;
        untrackedHint: boolean;
      };

  const prepared: Prepared[] = [];
  const validPaths: string[] = [];
  const seenPaths = new Set<string>();

  for (const item of files) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      prepared.push({ ok: false, error: "Invalid file entry" });
      continue;
    }
    const record = item as Record<string, unknown>;
    try {
      const fullPath = workspacePath(root, record.relative);
      const relativePath = relative(root, fullPath).split(sep).join("/");
      prepared.push({
        ok: true,
        relativePath,
        staged: typeof record.staged === "boolean" ? record.staged : undefined,
        untrackedHint: record.untracked === true,
      });
      if (!seenPaths.has(relativePath)) {
        seenPaths.add(relativePath);
        validPaths.push(relativePath);
      }
    } catch (error) {
      prepared.push({
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  const statusMap = new Map<string, GitStatusEntry>();
  if (validPaths.length > 0) {
    for (const chunk of chunkGitPaths(validPaths)) {
      const statusText = await git(root, [
        "--literal-pathspecs",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
        ...chunk,
      ]).catch((error) => {
        if (String(error).includes("not a git repository")) return "";
        throw error;
      });
      for (const entry of parsePorcelainStatus(statusText)) {
        statusMap.set(entry.relative, entry);
      }
    }
  }

  type ResolvedEntry =
    | { ok: false; error: string }
    | {
        ok: true;
        relativePath: string;
        status: string;
        useStaged: boolean;
        originalSpec: string | null;
        currentSpec: string | null;
      };

  const resolved: ResolvedEntry[] = [];
  const specs: string[] = [];
  const diskIndices: number[] = [];

  for (let i = 0; i < prepared.length; i++) {
    const entry = prepared[i];
    if (!entry.ok) {
      resolved.push(entry);
      continue;
    }
    const file = statusMap.get(entry.relativePath);
    if (!file) {
      resolved.push({ ok: false, error: "File has no uncommitted changes" });
      continue;
    }
    const useStaged = entry.staged ?? !file.unstaged;
    const originalSpec = useStaged
      ? `HEAD:${entry.relativePath}`
      : file.status === "untracked" || entry.untrackedHint
        ? null
        : `:${entry.relativePath}`;
    const currentSpec = useStaged ? `:${entry.relativePath}` : null;
    if (originalSpec) specs.push(originalSpec);
    if (currentSpec) specs.push(currentSpec);
    if (!useStaged) diskIndices.push(i);
    resolved.push({
      ok: true,
      relativePath: entry.relativePath,
      status: file.status,
      useStaged,
      originalSpec,
      currentSpec,
    });
  }

  type DiskRead =
    | { ok: true; text: string; binary: boolean; tooLarge: boolean }
    | { ok: false; error: string };

  const [blobs, diskResults] = await Promise.all([
    gitCatFileBatch(root, specs, MAX_FILE),
    mapWithConcurrency(
      diskIndices,
      HOST_CONCURRENCY,
      async (idx): Promise<DiskRead> => {
        const item = resolved[idx];
        if (!item.ok) return { ok: false, error: item.error };
        try {
          const text = await readHostFile(root, item.relativePath);
          return { ok: true, text, binary: false, tooLarge: false };
        } catch (error) {
          if (item.status === "deleted") {
            return { ok: true, text: "", binary: false, tooLarge: false };
          }
          if (String(error).includes("too large")) {
            return { ok: true, text: "", binary: false, tooLarge: true };
          }
          if (String(error).includes("Binary file")) {
            return { ok: true, text: "", binary: true, tooLarge: false };
          }
          return {
            ok: false,
            error: error instanceof Error ? error.message : String(error),
          };
        }
      },
    ),
  ]);

  const diskByIndex = new Map<number, DiskRead>();
  for (let i = 0; i < diskIndices.length; i++) {
    diskByIndex.set(diskIndices[i], diskResults[i]);
  }

  const items: GitFileDiffBatchItem[] = [];
  for (let i = 0; i < resolved.length; i++) {
    const entry = resolved[i];
    if (!entry.ok) {
      items.push(entry);
      continue;
    }
    const origBlob = entry.originalSpec
      ? blobs.get(entry.originalSpec)
      : undefined;
    const origBinary = origBlob?.binary ?? false;
    const origTooLarge = origBlob?.tooLarge ?? false;
    const origText =
      origBlob && !origBlob.missing && !origBinary && !origTooLarge
        ? origBlob.bytes.toString("utf8")
        : "";

    let currBinary = false;
    let currTooLarge = false;
    let currText = "";
    if (entry.useStaged) {
      const currBlob = entry.currentSpec
        ? blobs.get(entry.currentSpec)
        : undefined;
      currBinary = currBlob?.binary ?? false;
      currTooLarge = currBlob?.tooLarge ?? false;
      currText =
        currBlob && !currBlob.missing && !currBinary && !currTooLarge
          ? currBlob.bytes.toString("utf8")
          : "";
    } else {
      const disk = diskByIndex.get(i);
      if (!disk || !disk.ok) {
        items.push({ ok: false, error: disk?.error ?? "Could not read file" });
        continue;
      }
      currBinary = disk.binary;
      currTooLarge = disk.tooLarge;
      currText = disk.text;
    }

    const binary = origBinary || currBinary;
    const tooLarge = origTooLarge || currTooLarge;
    items.push({
      ok: true,
      diff: {
        path: entry.relativePath,
        relative: entry.relativePath,
        status: entry.status,
        original: binary || tooLarge ? "" : origText,
        current: binary || tooLarge ? "" : currText,
        binary,
        tooLarge,
      },
    });
  }

  return sliceBatchDiffItems(items, options?.maxResponseBytes);
}

export async function hostFileDiff(
  root: string,
  input: unknown,
  staged?: boolean,
  /** Its entry from an index just read, to spare reading it again per file. */
  known?: GitChangedFile,
): Promise<GitFileDiff> {
  const path = workspacePath(root, input);
  const relativePath = relative(root, path).split(sep).join("/");
  const file =
    known?.relative === relativePath
      ? known
      : await hostGitFileStatus(root, relativePath);
  if (!file) throw new Error("File has no uncommitted changes");
  const useStaged = staged ?? !file.unstaged;
  const [original, current] = await Promise.all([
    gitBlob(root, `${useStaged ? "HEAD" : ""}:${relativePath}`),
    useStaged
      ? gitBlob(root, `:${relativePath}`)
      : readHostFile(root, relativePath).then(
          (text) => ({ text, binary: false, tooLarge: false }),
          (error) => {
            if (file.status === "deleted")
              return { text: "", binary: false, tooLarge: false };
            if (String(error).includes("too large"))
              return { text: "", binary: false, tooLarge: true };
            if (String(error).includes("Binary file"))
              return { text: "", binary: true, tooLarge: false };
            throw error;
          },
        ),
  ]);
  return {
    path: relativePath,
    relative: relativePath,
    status: file.status,
    original: original.text,
    current: current.text,
    binary: original.binary || current.binary,
    tooLarge: original.tooLarge || current.tooLarge,
  };
}

export async function hostGitAction(
  root: string,
  action: unknown,
  input?: unknown,
  message?: unknown,
  contents?: unknown,
) {
  const discard = async (file: { relative: string; status: string }) => {
    const path = relative(root, workspacePath(root, file.relative));
    if (file.status === "untracked") await rm(resolve(root, path));
    else
      await git(root, [
        "--literal-pathspecs",
        "restore",
        "--worktree",
        "--",
        path,
      ]);
  };
  switch (action) {
    case "stageContents": {
      const path = relative(root, workspacePath(root, input))
        .split(sep)
        .join("/");
      if (
        typeof contents !== "string" ||
        Buffer.byteLength(contents) > MAX_FILE
      )
        throw new Error("File too large or invalid");
      const hash = (
        await gitWithInput(
          root,
          ["hash-object", "-w", "--path", path, "--stdin"],
          contents,
        )
      ).trim();
      const staged = await git(root, ["ls-files", "--stage", "--", path]);
      const mode = staged.match(/^([0-7]{6})\s/)?.[1] ?? "100644";
      await git(root, [
        "update-index",
        "--add",
        "--cacheinfo",
        mode,
        hash,
        path,
      ]);
      invalidateHostFilePaths(root);
      return;
    }
    case "stage":
    case "unstage": {
      const rawPaths = Array.isArray(input) ? input : [input];
      if (rawPaths.length === 0) return;
      const paths = rawPaths.map((item) =>
        relative(root, workspacePath(root, item)),
      );
      await runChunkedGitPaths(
        root,
        action === "stage"
          ? ["--literal-pathspecs", "add"]
          : ["--literal-pathspecs", "restore", "--staged"],
        paths,
      );
      invalidateHostFilePaths(root);
      return;
    }
    case "stageAll":
      await git(root, ["add", "-A", "--", "."]);
      invalidateHostFilePaths(root);
      return;
    case "unstageAll":
      await git(root, ["reset", "-q", "--", "."]);
      invalidateHostFilePaths(root);
      return;
    case "discard": {
      const path = relative(root, workspacePath(root, input))
        .split(sep)
        .join("/");
      const file = await hostGitFileStatus(root, path);
      if (!file || !file.unstaged)
        throw new Error("File has no changes to discard");
      await discard(file);
      invalidateHostFilePaths(root);
      return;
    }
    case "discardAll": {
      const statusText = await git(root, [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
      ]).catch((error) => {
        if (String(error).includes("not a git repository")) return "";
        throw error;
      });
      const unstaged = parsePorcelainStatus(statusText).filter(
        (entry) => entry.unstaged,
      );
      if (unstaged.length === 0) return;
      const untrackedPaths: string[] = [];
      const trackedPaths: string[] = [];
      for (const file of unstaged) {
        const validated = workspacePath(root, file.relative);
        if (file.status === "untracked") untrackedPaths.push(validated);
        else trackedPaths.push(relative(root, validated));
      }
      await Promise.all([
        trackedPaths.length > 0
          ? runChunkedGitPaths(
              root,
              ["--literal-pathspecs", "restore", "--worktree"],
              trackedPaths,
            )
          : Promise.resolve(),
        untrackedPaths.length > 0
          ? mapWithConcurrency(untrackedPaths, HOST_CONCURRENCY, (path) =>
              rm(path),
            )
          : Promise.resolve(),
      ]);
      invalidateHostFilePaths(root);
      return;
    }
    case "commit": {
      if (
        typeof message !== "string" ||
        !message.trim() ||
        message.length > 100_000
      )
        throw new Error("Enter a commit message");
      await git(root, ["commit", "-m", message], 1024 * 1024, SLOW_GIT_MS);
      invalidateHostFilePaths(root);
      return;
    }
    case "push":
      await git(root, ["push", "-u", "origin", "HEAD"], undefined, SLOW_GIT_MS);
      return;
    case "sync":
      if (await hostGitUpstream(root)) {
        await git(root, ["pull", "--no-edit", "--ff"], undefined, SLOW_GIT_MS);
        invalidateHostFilePaths(root);
        await git(root, ["push"], undefined, SLOW_GIT_MS);
      } else
        await git(
          root,
          ["push", "-u", "origin", "HEAD"],
          undefined,
          SLOW_GIT_MS,
        );
      return;
    case "createPr": {
      const output = await exec("gh", ["pr", "create", "--fill"], {
        cwd: root,
        timeout: 30_000,
        maxBuffer: 1024 * 1024,
        env: {
          ...process.env,
          GH_PROMPT_DISABLED: "1",
          GIT_TERMINAL_PROMPT: "0",
        },
      });
      return output.stdout.trim();
    }
    default:
      throw new Error("Unsupported Git action");
  }
}

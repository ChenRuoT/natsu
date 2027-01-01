import { execFile } from "node:child_process";
import {
  cp,
  lstat,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rename,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import {
  basename,
  dirname,
  extname,
  isAbsolute,
  join,
  relative,
  resolve,
  sep,
} from "node:path";
import { promisify } from "node:util";
import {
  createHostBranch,
  hostBranches,
  switchHostBranch,
} from "./git-branches";
import { hostWorktrees } from "./git-worktrees";
import { hostPrStatus, invalidateHostPrCache } from "./pr-status";
import type {
  FileMtime,
  FsEntry,
  GitFileDiffBatchItem,
  GitFileDiffsBatchResult,
  ProjectFile,
} from "./shared/platform/workspaceTypes";
import type { HostStore } from "./store";
import {
  createHostPath,
  existingPath,
  gitCatFileBatch,
  hostFileDiff,
  hostFileDiffsBatch,
  hostFileDiffVersions,
  hostGitAction,
  hostGitBranch,
  hostGitDiffStats,
  hostGitIndex,
  hostGitRemoteDefaultBranch,
  indexHostFiles,
  invalidateHostFilePaths,
  isInsideWorkTree,
  listHostFiles,
  MAX_DIFF_BATCH_FILES,
  searchHostContent,
  sliceBatchDiffItems,
  workspacePath,
} from "./workspace";

const exec = promisify(execFile);

/** Local file commands the host answers for a remote project, with the same
 * names, arguments and results as this app's Tauri commands, so the same UI
 * works on either machine. Paths are absolute host paths and must lie inside
 * a registered project or one of its worktrees. */
export const WORKSPACE_COMMANDS = [
  "list_dir",
  "list_project_files",
  "read_text_file",
  "read_binary_file",
  "read_file_preview",
  "write_text_file",
  "stat_files",
  "create_path",
  "rename_path",
  "delete_path",
  "copy_path",
  "move_path",
  "git_diff_index",
  "git_diff_files",
  "git_diff_stats",
  "git_file_diff",
  "git_file_diffs_batch",
  "git_file_diff_versions",
  "git_stage_contents",
  "git_stage_file",
  "git_unstage_file",
  "git_discard_file",
  "git_discard_all",
  "git_stage_all",
  "git_unstage_all",
  "git_commit",
  "git_locate_files",
  "git_head_message",
  "git_push",
  "git_pull",
  "git_sync",
  "git_pr_status",
  "git_pr_create",
  "git_pr_create_draft",
  "git_history",
  "git_commit_files",
  "git_commit_file_diff",
  "git_commit_file_diffs_batch",
  "git_staged_context",
  "git_range_context",
  "git_branches",
  "git_checkout",
  "git_create_branch",
  "git_stash",
  "git_worktrees",
  "search_project",
] as const;
export type WorkspaceCommand = (typeof WORKSPACE_COMMANDS)[number];

// Remote RPC has bounded request and response bodies. Keep file operations
// within those bounds even after JSON escaping or base64 encoding.
const MAX_TEXT_FILE = 1024 * 1024;
const MAX_PREVIEW_FILE = 10 * 1024 * 1024;
const MAX_STAT_FILES = 64;
const MAX_ROOT_REFRESH_CONCURRENCY = 4;
const MAX_GIT_LOCATE_CONCURRENCY = 8;
const MAX_FS_CONCURRENCY = 8;
const MAX_GIT_PATHSPEC_ARGS = 256;
// Keep pathspec chunks safely under Windows' 32 KiB CreateProcess command-line limit.
const MAX_GIT_PATHSPEC_BYTES = 24 * 1024;

const slashed = (path: string) => path.replace(/\\/g, "/");
const joined = (parent: string, name: string) =>
  `${slashed(parent).replace(/\/+$/, "")}/${slashed(name).replace(/^\/+|\/+$/g, "")}`;
const alreadyExists = (name: string) =>
  `A file or folder ${name} already exists at this location. Please choose a different name.`;

async function mapWithConcurrency<T, R>(
  items: readonly T[],
  limit: number,
  worker: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  if (items.length === 0) return [];
  const results = new Array<R>(items.length);
  let nextIndex = 0;
  let aborted = false;
  const concurrency = Math.max(1, Math.min(limit, items.length));
  await Promise.all(
    Array.from({ length: concurrency }, async () => {
      while (!aborted) {
        const index = nextIndex++;
        if (index >= items.length) return;
        try {
          results[index] = await worker(items[index], index);
        } catch (error) {
          aborted = true;
          throw error;
        }
      }
    }),
  );
  return results;
}

function chunkGitPathspecs(paths: readonly string[]): string[][] {
  const chunks: string[][] = [];
  let current: string[] = [];
  let currentBytes = 0;
  for (const path of paths) {
    // Account for quoting and separator overhead per argument.
    const argBytes = Buffer.byteLength(path, "utf8") + 4;
    if (
      current.length > 0 &&
      (current.length >= MAX_GIT_PATHSPEC_ARGS ||
        currentBytes + argBytes > MAX_GIT_PATHSPEC_BYTES)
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

type Located = { root: string; relative: string };

export class WorkspaceCommands {
  private rootsInFlight = new Map<
    string,
    { generation: number; promise: Promise<string[]> }
  >();
  private rootsGeneration = 0;
  private activeRootRefreshes = 0;
  private pendingRootRefreshes: Array<() => void> = [];

  invalidateRoots(): void {
    this.rootsGeneration++;
    this.rootsInFlight.clear();
  }

  private runRootRefresh<T>(task: () => Promise<T>): Promise<T> {
    const start = () => {
      this.activeRootRefreshes++;
      let result: Promise<T>;
      try {
        result = task();
      } catch (error) {
        result = Promise.reject(error);
      }
      return result.finally(() => {
        this.activeRootRefreshes--;
        this.pendingRootRefreshes.shift()?.();
      });
    };
    if (this.activeRootRefreshes < MAX_ROOT_REFRESH_CONCURRENCY) return start();
    return new Promise<T>((resolve, reject) => {
      this.pendingRootRefreshes.push(() => {
        start().then(resolve, reject);
      });
    });
  }

  constructor(
    private readonly store: HostStore,
    private readonly withIdleProject: <T>(
      projectId: string,
      action: () => Promise<T>,
    ) => Promise<T>,
  ) {}

  run(command: unknown, args: unknown): Promise<unknown> {
    if (!WORKSPACE_COMMANDS.includes(command as WorkspaceCommand))
      throw new Error("Unsupported workspace command");
    const input =
      args && typeof args === "object" && !Array.isArray(args)
        ? (args as Record<string, unknown>)
        : {};
    switch (command as WorkspaceCommand) {
      case "list_dir":
        return this.listDir(input.path);
      case "list_project_files":
        return this.listProjectFiles(input.cwd, input.refresh === true);
      case "read_text_file":
        return this.readText(input.path);
      case "read_binary_file":
        return this.readBinary(input.path);
      case "read_file_preview":
        return this.preview(input.path, input.maxLines, input.startLine);
      case "write_text_file":
        return this.writeText(input.path, input.content);
      case "stat_files":
        return this.statFiles(input.paths);
      case "create_path":
        return this.create(input.parent, input.name, input.isDir);
      case "rename_path":
        return this.rename(input.path, input.name);
      case "delete_path":
        return this.delete(input.path);
      case "copy_path":
        return this.copy(input.from, input.destParent);
      case "move_path":
        return this.move(input.from, input.destParent);
      case "git_diff_index":
      case "git_diff_files":
        return this.gitIndex(input.cwd);
      case "git_diff_stats":
        return this.gitDiffStats(input.cwd);
      case "git_file_diff":
        return this.gitFileDiff(input.cwd, input.relative, input.staged);
      case "git_file_diffs_batch":
        return this.gitFileDiffsBatch(input.cwd, input.files);
      case "git_file_diff_versions":
        return this.gitFileDiffVersions(input.cwd, input.head, input.files);
      case "git_stage_contents":
        return this.gitAction(
          input.cwd,
          "stageContents",
          input.relative,
          undefined,
          input.contents,
        );
      case "git_stage_file":
        return this.gitAction(input.cwd, "stage", input.relative);
      case "git_unstage_file":
        return this.gitAction(input.cwd, "unstage", input.relative);
      case "git_discard_file":
        return this.gitAction(input.cwd, "discard", input.relative);
      case "git_discard_all":
        return this.gitAction(input.cwd, "discardAll");
      case "git_stage_all":
        return this.gitAction(input.cwd, "stageAll");
      case "git_unstage_all":
        return this.gitAction(input.cwd, "unstageAll");
      case "git_commit":
        return this.gitCommit(
          input.cwd,
          input.message,
          input.amend,
          input.paths,
        );
      case "git_locate_files":
        return this.gitLocateFiles(input.paths);
      case "git_head_message":
        return this.gitCommand(input.cwd, ["log", "-1", "--format=%B"]);
      case "git_push":
        return this.gitAction(input.cwd, "push");
      case "git_pull":
        return this.gitCommand(input.cwd, ["pull", "--ff-only"]).then(
          () => undefined,
        );
      case "git_sync":
        return this.gitSync(input.cwd);
      case "git_pr_status":
        return this.gitPrStatus(input.cwd);
      case "git_pr_create":
        return this.gitPrCreate(
          input.cwd,
          input.title,
          input.body,
          input.base,
          input.head,
          false,
        );
      case "git_pr_create_draft":
        return this.gitPrCreate(
          input.cwd,
          input.title,
          input.body,
          input.base,
          input.head,
          true,
        );
      case "git_history":
        return this.gitHistory(input.cwd, input.limit);
      case "git_commit_files":
        return this.gitCommitFiles(input.cwd, input.sha);
      case "git_commit_file_diff":
        return this.gitCommitFileDiff(input.cwd, input.sha, input.relative);
      case "git_commit_file_diffs_batch":
        return this.gitCommitFileDiffsBatch(
          input.cwd,
          input.sha,
          input.relatives,
        );
      case "git_staged_context":
        return this.gitStagedContext(input.cwd, input.paths);
      case "git_range_context":
        return this.gitRangeContext(input.cwd, input.base);
      case "git_branches":
        return this.gitBranches(input.cwd);
      case "git_checkout":
        return this.gitCheckout(input.cwd, input.name, input.remote);
      case "git_create_branch":
        return this.gitCreateBranch(input.cwd, input.name);
      case "git_stash":
        return this.gitStash(input.cwd, input.message);
      case "git_worktrees":
        return this.gitWorktrees(input.cwd);
      case "search_project":
        return this.searchProject(input.options);
    }
  }

  /** Share concurrent discovery only. Completed lists never authorize another request. */
  private async linkedRoots() {
    const generation = this.rootsGeneration;
    const projects = this.store.projects();
    const groups = await Promise.all(
      projects.map((project) => {
        const inFlight = this.rootsInFlight.get(project.cwd);
        if (inFlight && inFlight.generation === generation) {
          return inFlight.promise;
        }
        const promise = this.runRootRefresh(() =>
          hostWorktrees(project.cwd)
            .then((listed) =>
              listed.worktrees
                .filter((tree) => !tree.missing && tree.path !== project.cwd)
                .map((tree) => tree.path),
            )
            .catch(() => []),
        ).finally(() => {
          if (this.rootsInFlight.get(project.cwd)?.promise === promise)
            this.rootsInFlight.delete(project.cwd);
        });
        this.rootsInFlight.set(project.cwd, { generation, promise });
        return promise;
      }),
    );
    if (generation !== this.rootsGeneration) return [];
    return groups.flatMap((roots, i) =>
      roots.map((root) => ({ root, project: projects[i] })),
    );
  }

  /** Finds the project root that contains `input`, which may not exist yet. */
  private async locate(input: unknown) {
    if (
      typeof input !== "string" ||
      !isAbsolute(input) ||
      input.length > 4096 ||
      input.includes("\0")
    )
      throw new Error("Invalid workspace path");
    let actual = resolve(input);
    let missing = "";
    // Resolve symlinks on the nearest existing ancestor, then re-append the
    // part that does not exist yet (a file about to be created or written).
    for (;;) {
      const real = await realpath(actual).catch(() => undefined);
      if (real) {
        actual = missing ? resolve(real, missing) : real;
        break;
      }
      const parent = dirname(actual);
      if (parent === actual) break;
      missing = missing ? `${basename(actual)}/${missing}` : basename(actual);
      actual = parent;
    }
    const relativeTo = (root: string) => {
      const rel = relative(root, actual);
      return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel))
        ? rel
        : null;
    };
    // Explicit project directories need no Git discovery, including non-Git projects.
    for (const project of this.store.projects()) {
      const rel = relativeTo(project.cwd);
      if (
        rel !== null &&
        (await realpath(project.cwd).catch(() => null)) === project.cwd
      )
        return { root: project.cwd, relative: rel, project };
    }
    for (const { root, project } of await this.linkedRoots()) {
      const rel = relativeTo(root);
      if (rel !== null && (await realpath(root).catch(() => null)) === root)
        return { root, relative: rel, project };
    }
    throw new Error("Path is outside this machine’s projects");
  }

  private async existing(input: unknown, allowRoot = false) {
    const { root, relative: rel } = await this.locate(input);
    return { root, path: await existingPath(root, rel, allowRoot) };
  }

  private async listDir(input: unknown): Promise<FsEntry[]> {
    const { root, relative: rel } = await this.locate(input);
    const entries = await listHostFiles(root, rel);
    return entries.map((entry) => ({
      ...entry,
      path: joined(input as string, entry.name),
    }));
  }

  private async listProjectFiles(
    input: unknown,
    refresh: boolean,
  ): Promise<ProjectFile[]> {
    const { path } = await this.existing(input, true);
    const cwd = input as string;
    return (await indexHostFiles(path, refresh)).map((file) => ({
      name: file.split("/").pop() || file,
      path: joined(cwd, file),
      relative: file,
    }));
  }

  private async file(input: unknown, limit: number, tooLarge: string) {
    const { path } = await this.existing(input);
    const info = await stat(path);
    if (!info.isFile()) throw new Error("Not a file");
    if (info.size > limit)
      throw new Error(
        `File is too large to ${tooLarge} (maximum ${limit / 1024 / 1024} MB).`,
      );
    return readFile(path);
  }

  private async readText(input: unknown): Promise<string> {
    const bytes = await this.file(input, MAX_TEXT_FILE, "edit");
    if (bytes.includes(0)) throw new Error("Binary files cannot be edited.");
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    } catch {
      throw new Error("File is not valid UTF-8.");
    }
  }

  /** Base64, since host responses are JSON; the client decodes it. */
  private async readBinary(input: unknown): Promise<string> {
    return (await this.file(input, MAX_PREVIEW_FILE, "preview")).toString(
      "base64",
    );
  }

  private async preview(
    input: unknown,
    maxLines: unknown,
    startLine: unknown,
  ): Promise<string[]> {
    const text = (await this.file(input, MAX_TEXT_FILE, "preview")).toString(
      "utf8",
    );
    if (text.includes("\0")) throw new Error("Binary file");
    const limit = Math.min(12, Math.max(1, Number(maxLines) || 6));
    const start = Math.max(1, Number(startLine) || 1);
    return text
      .split(/\r?\n/)
      .slice(start - 1, start - 1 + limit)
      .map((line) => (line.length > 200 ? `${line.slice(0, 199)}…` : line));
  }

  private async writeText(input: unknown, content: unknown): Promise<void> {
    if (typeof content !== "string") throw new Error("Invalid file content");
    if (Buffer.byteLength(content, "utf8") > MAX_TEXT_FILE)
      throw new Error(
        `File is too large to save (maximum ${MAX_TEXT_FILE / 1024 / 1024} MB).`,
      );
    const { root, relative: rel } = await this.locate(input);
    const path = workspacePath(root, rel);
    if (
      await stat(path).then(
        (info) => info.isDirectory(),
        () => false,
      )
    )
      throw new Error("Cannot save text to a directory.");
    // Replace atomically, as the local command does.
    const temporary = `${path}.natsu-${process.pid}-${Date.now()}`;
    await writeFile(temporary, content, "utf8");
    await rename(temporary, path).catch(async (reason) => {
      await rm(temporary, { force: true });
      throw reason;
    });
    invalidateHostFilePaths(root);
  }

  private async statFiles(input: unknown): Promise<FileMtime[]> {
    if (!Array.isArray(input) || input.length > MAX_STAT_FILES)
      throw new Error("Too many paths");
    return Promise.all(
      input.map(async (path) => {
        const mtimeMs = await this.existing(path)
          .then(({ path: actual }) => stat(actual))
          .then((info) => (info.isFile() ? Math.floor(info.mtimeMs) : null))
          .catch(() => null);
        return { path: String(path), mtimeMs };
      }),
    );
  }

  private async create(
    parent: unknown,
    name: unknown,
    isDir: unknown,
  ): Promise<string> {
    const { root, relative: rel } = await this.locate(parent);
    try {
      await createHostPath(root, rel, name, isDir);
    } catch (reason) {
      if ((reason as NodeJS.ErrnoException).code === "EEXIST")
        throw new Error(alreadyExists(String(name)));
      throw reason;
    }
    return joined(parent as string, name as string);
  }

  private async rename(input: unknown, name: unknown): Promise<string> {
    if (
      typeof name !== "string" ||
      !name.trim() ||
      /^[\\/]/.test(name) ||
      name.includes("\0")
    )
      throw new Error("A file or folder name must be provided.");
    const { root, path: from } = await this.existing(input);
    const target = joined(dirname(input as string), name);
    const { root: targetRoot, relative: rel } = await this.locate(target);
    if (targetRoot !== root)
      throw new Error("Cannot move a file between working copies.");
    const to = workspacePath(root, rel);
    if (to === from) return input as string;
    if (
      await lstat(to).then(
        () => true,
        () => false,
      )
    )
      throw new Error(alreadyExists(name));
    if (!relative(from, to).startsWith(".."))
      throw new Error("Cannot move a folder into itself.");
    await mkdir(dirname(to), { recursive: true });
    await rename(from, to);
    invalidateHostFilePaths(root);
    return target;
  }

  private async delete(input: unknown): Promise<void> {
    const { root, path } = await this.existing(input);
    await rm(path, { recursive: true });
    invalidateHostFilePaths(root);
  }

  private async destination(from: unknown, destParent: unknown) {
    const source = await this.existing(from);
    const parent = await this.existing(destParent, true);
    if (!(await stat(parent.path)).isDirectory())
      throw new Error(`${String(destParent)} is not a folder`);
    if (
      (await stat(source.path)).isDirectory() &&
      !relative(source.path, parent.path).startsWith("..")
    )
      throw new Error("Cannot paste a folder into itself.");
    return {
      source: source.path,
      sourceRoot: source.root,
      parent: parent.path,
      parentRoot: parent.root,
    };
  }

  private async copy(from: unknown, destParent: unknown): Promise<string> {
    const { source, parent, parentRoot } = await this.destination(
      from,
      destParent,
    );
    const name = basename(source);
    const ext = extname(name);
    const stem = ext ? name.slice(0, -ext.length) : name;
    for (let n = 0; ; n++) {
      const candidate =
        n === 0
          ? name
          : n === 1
            ? `${stem} copy${ext}`
            : `${stem} copy ${n}${ext}`;
      const to = resolve(parent, candidate);
      if (
        await lstat(to).then(
          () => true,
          () => false,
        )
      )
        continue;
      await cp(source, to, { recursive: true, errorOnExist: true });
      invalidateHostFilePaths(parentRoot);
      return joined(destParent as string, candidate);
    }
  }

  private async move(from: unknown, destParent: unknown): Promise<string> {
    const { source, sourceRoot, parent, parentRoot } = await this.destination(
      from,
      destParent,
    );
    const name = basename(source);
    const to = resolve(parent, name);
    if (to === source) return from as string;
    if (
      await lstat(to).then(
        () => true,
        () => false,
      )
    )
      throw new Error(alreadyExists(name));
    await rename(source, to);
    invalidateHostFilePaths(sourceRoot);
    if (parentRoot !== sourceRoot) {
      invalidateHostFilePaths(parentRoot);
    }
    return joined(destParent as string, name);
  }

  private async gitRoot(input: unknown): Promise<string> {
    const { path } = await this.existing(input, true);
    if (!(await stat(path)).isDirectory())
      throw new Error("Not a working copy");
    return path;
  }

  private async searchProject(input: unknown) {
    if (!input || typeof input !== "object" || Array.isArray(input))
      throw new Error("Invalid search");
    const options = input as Record<string, unknown>;
    return searchHostContent(await this.gitRoot(options.cwd), options);
  }

  private async gitIndex(input: unknown) {
    return hostGitIndex(await this.gitRoot(input));
  }

  private async gitDiffStats(input: unknown) {
    return hostGitDiffStats(await this.gitRoot(input));
  }

  private async gitFileDiff(cwd: unknown, relative: unknown, staged: unknown) {
    return hostFileDiff(await this.gitRoot(cwd), relative, staged === true);
  }

  private async gitFileDiffsBatch(cwd: unknown, files: unknown) {
    return hostFileDiffsBatch(await this.gitRoot(cwd), files);
  }

  private async gitFileDiffVersions(
    cwd: unknown,
    head: unknown,
    files: unknown,
  ) {
    return hostFileDiffVersions(await this.gitRoot(cwd), head, files);
  }

  private async gitAction(
    cwd: unknown,
    action: string,
    relative?: unknown,
    message?: unknown,
    contents?: unknown,
  ) {
    return hostGitAction(
      await this.gitRoot(cwd),
      action,
      relative,
      message,
      contents,
    );
  }

  private async gitCommand(
    cwd: unknown,
    args: string[],
    env?: NodeJS.ProcessEnv,
  ): Promise<string> {
    const root = await this.gitRoot(cwd);
    return (
      await exec("git", ["-c", "core.pager=cat", ...args], {
        cwd: root,
        timeout: 30_000,
        maxBuffer: 4 * 1024 * 1024,
        encoding: "utf8",
        env: { ...process.env, GIT_TERMINAL_PROMPT: "0", ...env },
      })
    ).stdout;
  }

  private gitCommandWithInput(
    root: string,
    args: string[],
    input: string,
    env?: NodeJS.ProcessEnv,
  ): Promise<string> {
    return new Promise((resolvePromise, rejectPromise) => {
      const child = execFile(
        "git",
        ["-c", "core.pager=cat", ...args],
        {
          cwd: root,
          timeout: 30_000,
          maxBuffer: 4 * 1024 * 1024,
          encoding: "utf8",
          env: { ...process.env, GIT_TERMINAL_PROMPT: "0", ...env },
        },
        (error, stdout) => {
          if (error) rejectPromise(error);
          else resolvePromise(stdout);
        },
      );
      if (child.stdin) {
        child.stdin.on("error", () => {});
        child.stdin.end(input, "utf8");
      }
    });
  }

  private async gitCommit(
    cwd: unknown,
    message: unknown,
    amend: unknown,
    paths: unknown,
  ) {
    if (
      typeof message !== "string" ||
      !message.trim() ||
      message.length > 100_000
    )
      throw new Error("Enter a commit message");
    const root = await this.gitRoot(cwd);
    try {
      if (paths != null) {
        if (amend === true)
          throw new Error("Selected-file commits cannot amend HEAD");

        const { selected, existing } = await this.gitSelectedPaths(root, paths);
        if (existing.length)
          await this.gitCommand(root, [
            "--literal-pathspecs",
            "add",
            "-A",
            "--",
            ...existing,
          ]);
        await this.gitCommand(root, [
          "--literal-pathspecs",
          "commit",
          "--only",
          "--cleanup=strip",
          "-m",
          message,
          "--",
          ...selected,
        ]);
      } else {
        await this.gitCommand(root, [
          "commit",
          ...(amend === true ? ["--amend"] : []),
          "-m",
          message,
        ]);
      }
    } finally {
      invalidateHostPrCache(root);
    }
  }

  private async gitLocateFiles(paths: unknown) {
    if (!Array.isArray(paths)) throw new Error("Invalid file paths");
    for (const path of paths) {
      if (typeof path !== "string" || !isAbsolute(path) || path.includes("\0"))
        throw new Error("Invalid file path");
    }
    return this.gitLocateTargetPaths(paths as string[]);
  }

  /** Request-scoped parent-directory deduplicated Git checkout lookup. */
  private async gitLocateTargetPaths(
    paths: readonly string[],
  ): Promise<Array<Located | null>> {
    if (paths.length === 0) return [];
    const parentCache = new Map<string, Promise<Located>>();
    const existingDirCache = new Map<string, Promise<string>>();

    const locateParent = (dir: string) => {
      let pending = parentCache.get(dir);
      if (!pending) {
        pending = this.locate(dir);
        parentCache.set(dir, pending);
      }
      return pending;
    };

    const findExistingDirectory = (startDir: string) => {
      let pending = existingDirCache.get(startDir);
      if (!pending) {
        pending = (async () => {
          let directory = startDir;
          while (
            !(await stat(directory).then(
              (entry) => entry.isDirectory(),
              () => false,
            ))
          ) {
            const next = dirname(directory);
            if (next === directory)
              throw new Error("File has no existing parent");
            directory = next;
          }
          return directory;
        })();
        existingDirCache.set(startDir, pending);
      }
      return pending;
    };

    const resolved = await mapWithConcurrency(
      paths,
      MAX_FS_CONCURRENCY,
      async (path) => {
        // Resolve parents, keeping a symlink itself in the checkout that owns it.
        const parent = await locateParent(dirname(path));
        const actual = resolve(parent.root, parent.relative, basename(path));
        const directory = await findExistingDirectory(dirname(actual));
        return { actual, directory };
      },
    );

    const uniqueDirs = [...new Set(resolved.map((item) => item.directory))];
    const rootByDir = new Map<string, Promise<string | null>>();
    await mapWithConcurrency(
      uniqueDirs,
      MAX_GIT_LOCATE_CONCURRENCY,
      async (directory) => {
        let pending = rootByDir.get(directory);
        if (!pending) {
          pending = (async () => {
            let top: string;
            try {
              top = (
                await exec(
                  "git",
                  ["-C", directory, "rev-parse", "--show-toplevel"],
                  {
                    timeout: 30_000,
                    encoding: "utf8",
                    env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
                  },
                )
              ).stdout.replace(/[\r\n]+$/, "");
            } catch (error) {
              if (String(error).includes("not a git repository")) return null;
              throw error;
            }
            // Discovery cannot widen the host's registered project boundaries.
            return this.gitRoot(top);
          })();
          rootByDir.set(directory, pending);
        }
        return pending;
      },
    );

    const locations: Array<Located | null> = [];
    for (const { actual, directory } of resolved) {
      const root = await rootByDir.get(directory);
      if (!root) {
        locations.push(null);
      } else {
        locations.push({
          root: slashed(root),
          relative:
            process.platform === "win32"
              ? slashed(relative(root, actual))
              : relative(root, actual),
        });
      }
    }
    return locations;
  }

  private async gitHeadObjectTypes(
    root: string,
    paths: readonly string[],
  ): Promise<string[]> {
    const types = new Array<string>(paths.length).fill("");
    const batchIndices: number[] = [];
    const batchLines: string[] = [];
    const fallbackIndices: number[] = [];

    for (let i = 0; i < paths.length; i++) {
      const normalized =
        process.platform === "win32" ? slashed(paths[i]) : paths[i];
      if (normalized.includes("\n") || normalized.includes("\r")) {
        fallbackIndices.push(i);
      } else {
        batchIndices.push(i);
        batchLines.push(`HEAD:${normalized}`);
      }
    }

    if (batchLines.length > 0) {
      const output = await this.gitCommandWithInput(
        root,
        ["cat-file", "--batch-check=%(objecttype)"],
        `${batchLines.join("\n")}\n`,
      );
      const lines = output.split("\n");
      for (let i = 0; i < batchIndices.length; i++) {
        const line = (lines[i] ?? "").replace(/\r$/, "");
        if (line === "blob" || line === "tree") {
          types[batchIndices[i]] = line;
        }
      }
    }

    if (fallbackIndices.length > 0) {
      await mapWithConcurrency(
        fallbackIndices,
        MAX_GIT_LOCATE_CONCURRENCY,
        async (index) => {
          const normalized =
            process.platform === "win32" ? slashed(paths[index]) : paths[index];
          const type = await this.gitCommand(root, [
            "cat-file",
            "-t",
            `HEAD:${normalized}`,
          ]).catch(() => "");
          types[index] = type.trim();
        },
      );
    }

    return types;
  }

  private async gitSelectedPaths(
    root: string,
    paths: unknown,
  ): Promise<{ selected: string[]; existing: string[] }> {
    if (!Array.isArray(paths) || paths.length === 0)
      throw new Error("Select at least one file");
    const uniquePaths: string[] = [];
    const seen = new Set<string>();
    for (const path of paths) {
      if (
        typeof path !== "string" ||
        isAbsolute(path) ||
        path.includes("\0") ||
        (process.platform === "win32" ? slashed(path) : path)
          .split("/")
          .some(
            (part) =>
              !part ||
              part === "." ||
              part === ".." ||
              part.toLowerCase() === ".git",
          )
      )
        throw new Error("Invalid selected file path");
      if (!seen.has(path)) {
        seen.add(path);
        uniquePaths.push(path);
      }
    }

    const targets = uniquePaths.map((path) => workspacePath(root, path));
    const existsFlags = await mapWithConcurrency(
      targets,
      MAX_FS_CONCURRENCY,
      async (target) => {
        const entry = await lstat(target).catch(
          (error: NodeJS.ErrnoException) => {
            if (error.code === "ENOENT") return null;
            throw error;
          },
        );
        if (entry?.isDirectory())
          throw new Error("Select files rather than directories");
        return entry !== null;
      },
    );

    const locations = await this.gitLocateTargetPaths(targets);
    const expectedRoot = slashed(root);
    for (const location of locations) {
      if (!location || location.root !== expectedRoot)
        throw new Error("Selected files must belong to this repository");
    }

    const chunks = chunkGitPathspecs(uniquePaths);
    const [lsOutputs, headTypes] = await Promise.all([
      mapWithConcurrency(chunks, MAX_GIT_LOCATE_CONCURRENCY, (chunk) =>
        this.gitCommand(root, [
          "--literal-pathspecs",
          "ls-files",
          "-z",
          "--",
          ...chunk,
        ]),
      ),
      this.gitHeadObjectTypes(root, uniquePaths),
    ]);

    // Even missing folders must not widen a literal selection to their children.
    const trackedExact = new Set<string>();
    const trackedDirs = new Set<string>();
    for (const output of lsOutputs) {
      for (const entry of output.split("\0")) {
        if (!entry) continue;
        trackedExact.add(entry);
        let slash = entry.indexOf("/");
        while (slash !== -1) {
          trackedDirs.add(entry.slice(0, slash));
          slash = entry.indexOf("/", slash + 1);
        }
      }
    }

    const existing: string[] = [];
    for (let i = 0; i < uniquePaths.length; i++) {
      const path = uniquePaths[i];
      const normalized = process.platform === "win32" ? slashed(path) : path;
      if (trackedDirs.has(normalized))
        throw new Error("Select files rather than directories");
      const type = headTypes[i];
      if (type === "tree")
        throw new Error("Select files rather than directories");
      const existsOnDisk = existsFlags[i];
      if (!existsOnDisk && !trackedExact.has(normalized) && type !== "blob")
        throw new Error("Selected file does not exist in this repository");
      if (existsOnDisk) existing.push(path);
    }

    return { selected: uniquePaths, existing };
  }

  private async gitSync(cwd: unknown) {
    const root = await this.gitRoot(cwd);
    try {
      await this.gitCommand(root, ["pull", "--ff-only"]);
      await this.gitAction(root, "push");
    } finally {
      invalidateHostPrCache(root);
    }
  }

  private async ghCommand(cwd: unknown, args: string[]): Promise<string> {
    const root = await this.gitRoot(cwd);
    return (
      await exec("gh", args, {
        cwd: root,
        timeout: 30_000,
        maxBuffer: 1024 * 1024,
        encoding: "utf8",
        env: {
          ...process.env,
          GH_PROMPT_DISABLED: "1",
          GIT_TERMINAL_PROMPT: "0",
        },
      })
    ).stdout.trim();
  }

  private async gitPrStatus(cwd: unknown) {
    const root = await this.gitRoot(cwd);
    return hostPrStatus(root);
  }

  private async gitPrCreate(
    cwd: unknown,
    title: unknown,
    body: unknown,
    base: unknown,
    head: unknown,
    draft: boolean,
  ) {
    if (
      [title, body, base, head].some(
        (value) => typeof value !== "string" || value.length > 100_000,
      )
    )
      throw new Error("Invalid pull request");
    const trimmedTitle = (title as string).trim();
    if (!trimmedTitle) throw new Error("Pull request title cannot be empty");
    const args = [
      "pr",
      "create",
      "--title",
      trimmedTitle,
      "--body",
      (body as string).trim(),
      "--base",
      (base as string).trim(),
      "--head",
      (head as string).trim(),
    ];
    if (draft) args.push("--draft");
    const root = await this.gitRoot(cwd);
    try {
      return await this.ghCommand(root, args);
    } finally {
      invalidateHostPrCache(root);
    }
  }

  private gitSha(value: unknown): string {
    if (typeof value !== "string" || !/^[0-9a-f]{4,40}$/i.test(value))
      throw new Error("Invalid commit");
    return value;
  }

  private async gitCommitSha(cwd: unknown, input: unknown): Promise<string> {
    const sha = this.gitSha(input);
    const resolved = await this.gitCommand(cwd, [
      "rev-parse",
      "--verify",
      `${sha}^{commit}`,
    ]).catch(() => "");
    if (!/^[0-9a-f]{40,64}$/i.test(resolved.trim()))
      throw new Error("Unknown commit");
    return resolved.trim();
  }

  private async gitHistory(cwd: unknown, limit: unknown) {
    const count = Number.isSafeInteger(limit)
      ? Math.min(500, Math.max(1, Number(limit)))
      : 200;
    const root = await this.gitRoot(cwd);
    const [head, upstream, { defaultBranch, remote }, remoteNames] =
      await Promise.all([
        this.gitCommand(root, ["rev-parse", "--verify", "HEAD"]).catch(
          () => "",
        ),
        this.gitCommand(root, [
          "rev-parse",
          "--abbrev-ref",
          "@{upstream}",
        ]).catch(() => ""),
        hostGitRemoteDefaultBranch(root),
        this.gitCommand(root, ["remote"]).catch(() => ""),
      ]);
    const headSha = head.trim() || null;
    if (!headSha) {
      // No commits yet, or not a repository; one Git cannot read throws here.
      await isInsideWorkTree(root);
      return { head: null, commits: [] };
    }
    const tips = ["HEAD"];
    if (upstream.trim()) tips.push("@{upstream}");
    if (defaultBranch && remote) {
      const defaultRef = `refs/remotes/origin/${defaultBranch}`;
      const exists = await this.gitCommand(root, [
        "rev-parse",
        "--verify",
        defaultRef,
      ]).then(
        () => true,
        () => false,
      );
      if (exists) tips.push(`origin/${defaultBranch}`);
    }
    const output = await this.gitCommand(root, [
      "log",
      "--topo-order",
      "--decorate=short",
      `--max-count=${count}`,
      "--format=%H%x00%h%x00%P%x00%an%x00%at%x00%D%x00%s%x1e",
      ...tips,
    ]).catch(() => "");
    const remotes = remoteNames
      .split("\n")
      .map((name) => name.trim())
      .filter(Boolean);
    const commits = output.split("\x1e").flatMap((record) => {
      const [sha, shortSha, parents, author, timestamp, decorations, subject] =
        record.trim().split("\0");
      if (!sha || !/^[0-9a-f]{40,64}$/i.test(sha)) return [];
      const refs = (decorations ?? "")
        .split(",")
        .map((raw) => raw.trim())
        .filter(Boolean)
        .flatMap((raw) => {
          if (raw === "HEAD" || raw.endsWith("/HEAD")) return [];
          if (raw.startsWith("HEAD -> "))
            return [{ name: raw.slice(8), kind: "local" }];
          if (raw.startsWith("tag: "))
            return [{ name: raw.slice(5), kind: "tag" }];
          return [
            {
              name: raw,
              kind: remotes.some(
                (remote) => raw === remote || raw.startsWith(`${remote}/`),
              )
                ? "remote"
                : "local",
            },
          ];
        });
      return [
        {
          sha,
          shortSha: shortSha || sha.slice(0, 7),
          parents: parents ? parents.split(" ") : [],
          author,
          timestamp: Number(timestamp),
          subject,
          refs,
          head: sha === headSha,
        },
      ];
    });
    return { head: headSha, commits };
  }

  private async gitCommitFiles(cwd: unknown, shaInput: unknown) {
    const sha = await this.gitCommitSha(cwd, shaInput);
    const [names, stats] = await Promise.all([
      this.gitCommand(cwd, [
        "diff-tree",
        "--root",
        "--no-commit-id",
        "--no-renames",
        "--name-status",
        "-r",
        sha,
      ]),
      this.gitCommand(cwd, [
        "diff-tree",
        "--root",
        "--no-commit-id",
        "--no-renames",
        "--numstat",
        "-r",
        sha,
      ]),
    ]);
    const counts = new Map(
      stats
        .split("\n")
        .filter(Boolean)
        .map((line) => {
          const [added, removed, path] = line.split("\t");
          return [
            path,
            { additions: Number(added) || 0, deletions: Number(removed) || 0 },
          ] as const;
        }),
    );
    return names
      .split("\n")
      .filter(Boolean)
      .map((line) => {
        const [code, relativePath] = line.split("\t");
        return {
          path: relativePath,
          relative: relativePath,
          status:
            code === "A" ? "added" : code === "D" ? "deleted" : "modified",
          ...(counts.get(relativePath) ?? { additions: 0, deletions: 0 }),
          staged: false,
          unstaged: false,
        };
      });
  }

  private async gitCommitFileDiff(
    cwd: unknown,
    shaInput: unknown,
    input: unknown,
  ) {
    const sha = await this.gitCommitSha(cwd, shaInput);
    const root = await this.gitRoot(cwd);
    const path = relative(root, workspacePath(root, input)).replace(/\\/g, "/");
    const parent = await this.gitCommand(root, [
      "rev-parse",
      "--verify",
      `${sha}^`,
    ]).catch(() => "");
    const [original, current] = await Promise.all([
      parent
        ? this.gitBlob(root, `${parent.trim()}:${path}`)
        : Promise.resolve({ bytes: Buffer.alloc(0), tooLarge: false }),
      this.gitBlob(root, `${sha}:${path}`),
    ]);
    const binary = original.bytes.includes(0) || current.bytes.includes(0);
    const tooLarge =
      original.tooLarge ||
      current.tooLarge ||
      original.bytes.length > MAX_TEXT_FILE ||
      current.bytes.length > MAX_TEXT_FILE;
    const status =
      !original.bytes.length && current.bytes.length
        ? "added"
        : original.bytes.length && !current.bytes.length
          ? "deleted"
          : "modified";
    return {
      path,
      relative: path,
      status,
      original: binary || tooLarge ? "" : original.bytes.toString("utf8"),
      current: binary || tooLarge ? "" : current.bytes.toString("utf8"),
      binary,
      tooLarge,
    };
  }

  private async gitCommitFileDiffsBatch(
    cwd: unknown,
    shaInput: unknown,
    relativesInput: unknown,
    maxResponseBytes?: number,
  ): Promise<GitFileDiffsBatchResult> {
    if (!Array.isArray(relativesInput)) throw new Error("Invalid file list");
    if (relativesInput.length > MAX_DIFF_BATCH_FILES)
      throw new Error(
        `Too many files in one request (at most ${MAX_DIFF_BATCH_FILES})`,
      );
    const root = await this.gitRoot(cwd);
    const sha = await this.gitCommitSha(root, shaInput);
    if (relativesInput.length === 0) return { items: [], nextOffset: null };

    const parent = (
      await this.gitCommand(root, ["rev-parse", "--verify", `${sha}^`]).catch(
        () => "",
      )
    ).trim();

    type Prepared =
      | { ok: false; error: string }
      | {
          ok: true;
          path: string;
          parentSpec: string | null;
          currentSpec: string;
        };

    const prepared: Prepared[] = [];
    const specs: string[] = [];
    for (const entry of relativesInput) {
      try {
        const path = relative(root, workspacePath(root, entry))
          .split(sep)
          .join("/");
        const parentSpec = parent ? `${parent}:${path}` : null;
        const currentSpec = `${sha}:${path}`;
        if (parentSpec) specs.push(parentSpec);
        specs.push(currentSpec);
        prepared.push({ ok: true, path, parentSpec, currentSpec });
      } catch (error) {
        prepared.push({
          ok: false,
          error: error instanceof Error ? error.message : String(error),
        });
      }
    }

    const blobs = await gitCatFileBatch(root, specs, MAX_TEXT_FILE);
    const items: GitFileDiffBatchItem[] = [];
    for (const entry of prepared) {
      if (!entry.ok) {
        items.push(entry);
        continue;
      }
      const origBlob = entry.parentSpec
        ? blobs.get(entry.parentSpec)
        : undefined;
      const currBlob = blobs.get(entry.currentSpec);
      const origBytes =
        origBlob && !origBlob.missing ? origBlob.bytes : Buffer.alloc(0);
      const currBytes =
        currBlob && !currBlob.missing ? currBlob.bytes : Buffer.alloc(0);
      const origTooLarge = origBlob?.tooLarge ?? false;
      const currTooLarge = currBlob?.tooLarge ?? false;
      const binary = (origBlob?.binary ?? false) || (currBlob?.binary ?? false);
      const tooLarge =
        origTooLarge ||
        currTooLarge ||
        origBytes.length > MAX_TEXT_FILE ||
        currBytes.length > MAX_TEXT_FILE;
      const hasOrig = origBytes.length > 0 || origTooLarge;
      const hasCurr = currBytes.length > 0 || currTooLarge;
      const status =
        !hasOrig && hasCurr
          ? "added"
          : hasOrig && !hasCurr
            ? "deleted"
            : "modified";
      items.push({
        ok: true,
        diff: {
          path: entry.path,
          relative: entry.path,
          status,
          original: binary || tooLarge ? "" : origBytes.toString("utf8"),
          current: binary || tooLarge ? "" : currBytes.toString("utf8"),
          binary,
          tooLarge,
        },
      });
    }

    return sliceBatchDiffItems(items, maxResponseBytes);
  }

  private async gitBlob(root: string, spec: string) {
    try {
      const { stdout } = await exec("git", ["show", spec], {
        cwd: root,
        timeout: 30_000,
        maxBuffer: MAX_TEXT_FILE + 1024,
        encoding: "buffer",
        env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
      });
      return {
        bytes: Buffer.isBuffer(stdout) ? stdout : Buffer.from(stdout),
        tooLarge: false,
      };
    } catch (reason) {
      return {
        bytes: Buffer.alloc(0),
        tooLarge: String(reason).includes("maxBuffer"),
      };
    }
  }

  private async gitStagedContext(cwd: unknown, paths: unknown) {
    if (paths != null) {
      const root = await this.gitRoot(cwd);
      const { selected } = await this.gitSelectedPaths(root, paths);
      const directory = await mkdtemp(join(tmpdir(), "natsu-git-selection-"));
      const env = { GIT_INDEX_FILE: join(directory, "index") };
      const run = (args: string[]) =>
        this.gitCommand(root, ["--literal-pathspecs", ...args], env);
      try {
        const hasHead = await this.gitCommand(root, [
          "rev-parse",
          "--verify",
          "HEAD",
        ]).then(
          () => true,
          () => false,
        );
        await run(["read-tree", hasHead ? "HEAD" : "--empty"]);
        await run(["add", "-A", "--", ...selected]);
        const [branch, summary, patch] = await Promise.all([
          hostGitBranch(root),
          run(["diff", "--cached", "--stat", "--no-renames"]),
          run([
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
          ]),
        ]);
        return { branch, summary, patch };
      } finally {
        await rm(directory, { recursive: true, force: true });
      }
    }
    const root = await this.gitRoot(cwd);
    const [branch, summary, patch] = await Promise.all([
      hostGitBranch(root),
      this.gitCommand(root, ["diff", "--cached", "--stat"]),
      this.gitCommand(root, ["diff", "--cached", "--no-ext-diff"]),
    ]);
    return { branch, summary, patch };
  }

  private async gitRangeContext(cwd: unknown, onto?: unknown) {
    const root = await this.gitRoot(cwd);
    const [branch, target] =
      onto != null
        ? [await hostGitBranch(root), onto]
        : await Promise.all([
            hostGitBranch(root),
            hostGitRemoteDefaultBranch(root).then(
              ({ defaultBranch }) => defaultBranch,
            ),
          ]);
    if (!target) {
      // Report a repository Git cannot read as that, not as a missing branch.
      await isInsideWorkTree(root);
      throw new Error("Default branch is unknown");
    }
    if (
      typeof target !== "string" ||
      !/^[^-\s][^\s]*$/.test(target) ||
      target.includes("..")
    )
      throw new Error("Invalid base branch");
    const base = `origin/${target}`;
    const head = branch ?? "HEAD";
    const [commitSummary, diffSummary, diffPatch] = await Promise.all([
      this.gitCommand(root, ["log", "--oneline", `${base}..HEAD`]),
      this.gitCommand(root, ["diff", "--stat", `${base}...HEAD`]),
      this.gitCommand(root, ["diff", "--no-ext-diff", `${base}...HEAD`]),
    ]);
    return { base: target, head, commitSummary, diffSummary, diffPatch };
  }

  private async gitBranches(cwd: unknown) {
    const state = await hostBranches(await this.gitRoot(cwd));
    return {
      current: state.current,
      detached: state.current === null,
      branches: [
        ...state.branches.map((name) => ({
          name,
          current: name === state.current,
          remote: null,
        })),
        ...state.remotes.map((entry) => ({
          name: entry.name,
          current: false,
          remote: entry.remote,
        })),
      ],
    };
  }

  private async gitCheckout(cwd: unknown, name: unknown, remote: unknown) {
    const root = await this.gitRoot(cwd);
    const state = await this.withIdleGitProject(root, () =>
      switchHostBranch(root, name, remote),
    );
    return state.current ?? "HEAD";
  }

  private async gitCreateBranch(cwd: unknown, name: unknown) {
    const root = await this.gitRoot(cwd);
    const state = await this.withIdleGitProject(root, () =>
      createHostBranch(root, name),
    );
    return state.current ?? "HEAD";
  }

  private async withIdleGitProject<T>(
    cwd: string,
    action: () => Promise<T>,
  ): Promise<T> {
    const { project } = await this.locate(cwd);
    return this.withIdleProject(project.id, action);
  }

  private async gitStash(cwd: unknown, message: unknown) {
    if (
      message != null &&
      (typeof message !== "string" || message.length > 1000)
    )
      throw new Error("Invalid stash message");
    await this.gitCommand(cwd, [
      "stash",
      "push",
      "-u",
      ...(message ? ["-m", message] : []),
    ]);
  }

  private async gitWorktrees(cwd: unknown) {
    const listed = await hostWorktrees(await this.gitRoot(cwd));
    return {
      defaultRoot: listed.defaultRoot,
      worktrees: listed.worktrees.map((tree) => ({
        ...tree,
        locked: false,
        prunable: tree.missing,
        dirty: null,
        unpushed: null,
        sessionIds: [],
      })),
    };
  }
}

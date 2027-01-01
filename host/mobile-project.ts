import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { promisify } from "node:util";
import { hostWorktrees, resolveHostWorktreeAsync } from "./git-worktrees";
import {
  buildUnifiedFile,
  type UnifiedLine,
} from "./shared/features/source-control/model/unifiedDiff";
import { scorePath } from "./shared/lib/fuzzy";
import {
  HOST_CONCURRENCY,
  hostFileDiff,
  hostGitAction,
  hostGitAheadCount,
  hostGitIndex,
  hostGitWorkingTreeFiles,
  indexHostFiles,
  listHostFiles,
  mapWithConcurrency,
  readHostFile,
} from "./workspace";

const exec = promisify(execFile);

/** What one reply spends on diffs; further files are listed without theirs. */
const DIFF_CHARS = 1_000_000;
const DIFF_FILES = 30;
/** Tens of thousands of lines, well inside a reply's limit. */
const FILE_CHARS = 1024 * 1024;

const basename = (path: string) =>
  path.split(/[/\\]/).filter(Boolean).at(-1) ?? path;

/** `path` without a trailing `:12`, `:12:3`, `#L12` or `#L12-L20`. */
const withoutLocation = (path: string) =>
  path.replace(/#L\d+(-L\d+)?$/, "").replace(/^(.+?)(:\d+){1,2}$/, "$1");

/** The file a transcript means by `Composer.tsx` or `app/main.ts:12`. */
function findFile(
  files: string[],
  root: string,
  reference: string,
): string | undefined {
  const base = root.replaceAll("\\", "/").replace(/\/$/, "");
  let hint = withoutLocation(
    reference
      .trim()
      .replaceAll("\\", "/")
      .replace(/^file:\/\//, ""),
  );
  if (hint.startsWith(`${base}/`)) hint = hint.slice(base.length + 1);
  hint = hint.replace(/^(\.\/)+/, "").replace(/^\/+/, "");
  if (!hint) return undefined;
  if (files.includes(hint)) return hint;
  const shortest = (matches: string[]) =>
    matches.sort((a, b) => a.length - b.length)[0];
  return (
    shortest(files.filter((file) => file.endsWith(`/${hint}`))) ??
    shortest(files.filter((file) => basename(file) === basename(hint)))
  );
}

async function file(root: string, path: string) {
  let found = path;
  let text: string;
  try {
    text = await readHostFile(root, path);
  } catch (error) {
    const match = findFile(await indexHostFiles(root), root, path);
    if (!match || match === path) throw error;
    found = match;
    text = await readHostFile(root, match);
  }
  return {
    path: found,
    text: text.slice(0, FILE_CHARS),
    truncated: text.length > FILE_CHARS,
  };
}

function changesRevision(
  branch: string,
  worktreePath: string | undefined,
  files: Array<{
    relative: string;
    status: string;
    additions: number;
    deletions: number;
    staged: boolean;
    unstaged: boolean;
    hasDiff: boolean;
  }>,
): string {
  const hash = createHash("sha256");
  hash.update(branch);
  hash.update("\0");
  hash.update(worktreePath ?? "");
  for (const entry of files) {
    hash.update("\0");
    hash.update(entry.relative);
    hash.update("\x1f");
    hash.update(entry.status);
    hash.update("\x1f");
    hash.update(
      `${entry.additions}:${entry.deletions}:${entry.staged ? 1 : 0}:${entry.unstaged ? 1 : 0}:${entry.hasDiff ? 1 : 0}`,
    );
  }
  return hash.digest("hex").slice(0, 16);
}

// Older phones read file.lines.length unconditionally, even beyond the budget.
async function legacyChanges(
  root: string,
  index: Awaited<ReturnType<typeof hostGitWorkingTreeFiles>>,
  worktreePath?: string,
) {
  const diffCandidates = index.files.slice(0, DIFF_FILES);
  const diffs = await mapWithConcurrency(
    diffCandidates,
    HOST_CONCURRENCY,
    (entry) =>
      hostFileDiff(root, entry.relative, !entry.unstaged, entry).catch(
        () => undefined,
      ),
  );
  let budget = DIFF_CHARS;
  const files = index.files.map((entry, idx) => {
    let lines: UnifiedLine[] = [];
    if (budget > 0 && idx < DIFF_FILES) {
      const diff = diffs[idx];
      const size = diff ? diff.original.length + diff.current.length : 0;
      if (diff && !diff.binary && !diff.tooLarge && size <= budget) {
        budget -= size;
        lines = buildUnifiedFile(diff.original, diff.current).lines;
      }
    }
    const { relative, status, additions, deletions, staged, unstaged } = entry;
    return { relative, status, additions, deletions, staged, unstaged, lines };
  });
  return {
    repository: index.repository,
    branch: index.branch ?? "",
    files,
    ...(worktreePath !== undefined ? { worktreePath } : {}),
  };
}

async function changes(root: string, worktreePath: unknown, onDemand: boolean) {
  const index = await hostGitWorkingTreeFiles(root);
  const branch = index.branch ?? "";
  const echoedWorktree =
    typeof worktreePath === "string" ? worktreePath : undefined;
  if (!onDemand) return legacyChanges(root, index, echoedWorktree);
  const files = index.files.map((entry) => {
    const { relative, status, additions, deletions, staged, unstaged } = entry;
    return {
      relative,
      status,
      additions,
      deletions,
      staged,
      unstaged,
      hasDiff: status !== "deleted",
    };
  });
  return {
    repository: index.repository,
    branch,
    revision: changesRevision(branch, echoedWorktree, files),
    files,
    // Echoed so the phone can tell these are the changes it asked for.
    ...(echoedWorktree !== undefined ? { worktreePath: echoedWorktree } : {}),
  };
}

async function fileDiff(root: string, params: Record<string, unknown>) {
  const path = typeof params.path === "string" ? params.path.trim() : "";
  if (!path) throw new Error("Invalid workspace path");
  const staged = typeof params.staged === "boolean" ? params.staged : undefined;
  const diff = await hostFileDiff(root, path, staged);
  const size = diff.original.length + diff.current.length;
  if (diff.binary) {
    return {
      relative: diff.relative,
      status: diff.status,
      binary: true,
      tooLarge: false,
      lines: [],
    };
  }
  if (diff.tooLarge || size > DIFF_CHARS) {
    return {
      relative: diff.relative,
      status: diff.status,
      binary: false,
      tooLarge: true,
      lines: [],
    };
  }
  return {
    relative: diff.relative,
    status: diff.status,
    binary: false,
    tooLarge: false,
    lines: buildUnifiedFile(diff.original, diff.current).lines,
  };
}

/** The branch's open pull request, when `gh` is here and signed in. */
async function openPr(
  root: string,
): Promise<{ number: number; url: string } | null> {
  try {
    const { stdout } = await exec(
      "gh",
      ["pr", "view", "--json", "number,url,state"],
      {
        cwd: root,
        timeout: 8_000,
        windowsHide: true,
        env: {
          ...process.env,
          GH_PROMPT_DISABLED: "1",
          GIT_TERMINAL_PROMPT: "0",
        },
      },
    );
    const pr = JSON.parse(stdout) as {
      number: number;
      url: string;
      state: string;
    };
    return pr.state === "OPEN" ? { number: pr.number, url: pr.url } : null;
  } catch {
    return null;
  }
}

async function status(root: string) {
  const [index, pr] = await Promise.all([hostGitIndex(root), openPr(root)]);
  return {
    branch: index.branch ?? "",
    files: index.files.length,
    remote: !!index.remote,
    upstream: !!index.upstream,
    defaultBranch: index.defaultBranch ?? "",
    ahead: index.ahead,
    behind: index.behind,
    aheadOfDefault: index.aheadOfDefault,
    // Writing a commit message with a provider is the desktop's for now.
    canGenerate: false,
    pr,
  };
}

/** A phone's look at one of the host's projects, or a worktree of it, in the desktop's shapes. */
export async function readProject(
  method: string,
  cwd: string,
  params: Record<string, unknown>,
): Promise<unknown> {
  if (method === "project.worktrees") {
    const { worktrees } = await hostWorktrees(cwd);
    return {
      worktrees: worktrees
        .filter((tree) => !tree.isMain && !tree.missing)
        .map((tree) => ({
          path: tree.path,
          name: tree.branch ?? basename(tree.path),
        })),
    };
  }
  const root = await resolveHostWorktreeAsync(cwd, params.worktreePath);
  switch (method) {
    case "project.changes":
      return changes(
        root,
        params.worktreePath,
        params.supportsFileDiff === true,
      );
    case "project.fileDiff":
      return fileDiff(root, params);
    case "project.files": {
      const entries = await listHostFiles(root, params.path ?? "");
      return {
        entries: entries
          .filter((entry) => entry.name !== ".git")
          .map(({ name, isDir, ignored }) => ({ name, isDir, ignored })),
      };
    }
    case "project.file":
      return file(root, String(params.path ?? ""));
    case "project.search": {
      const query = String(params.query ?? "")
        .trim()
        .slice(0, 200);
      if (!query) return { results: [] };
      const scored = (await indexHostFiles(root)).flatMap((path) => {
        const name = basename(path);
        const hit = scorePath(query, path, name);
        return hit ? [{ path, name, score: hit.score }] : [];
      });
      scored.sort((a, b) => b.score - a.score || a.path.length - b.path.length);
      return {
        results: scored.slice(0, 50).map(({ path, name }) => ({ path, name })),
      };
    }
    case "project.git":
      return status(root);
    default:
      throw new Error("Unsupported mobile operation");
  }
}

/** Staging, committing, pushing and pull requests from the phone's commit sheet. */
export async function runGitAction(
  cwd: string,
  params: Record<string, unknown>,
): Promise<{ url?: string }> {
  const root = await resolveHostWorktreeAsync(cwd, params.worktreePath);
  const paths = Array.isArray(params.paths) ? params.paths : [];
  const pullRequest = async () => ({
    url: String(await hostGitAction(root, "createPr")),
  });
  switch (params.action) {
    case "stage":
    case "unstage":
      if (paths.length > 0) await hostGitAction(root, params.action, paths);
      return {};
    case "stageAll":
    case "unstageAll":
      await hostGitAction(root, params.action);
      return {};
    case "commit":
      await hostGitAction(root, "commit", undefined, params.message);
      if (params.push !== true && params.createPr !== true) return {};
      await hostGitAction(root, "push");
      return params.createPr === true ? pullRequest() : {};
    case "sync":
      await hostGitAction(root, "sync");
      return {};
    case "pr":
      if ((await hostGitAheadCount(root)) > 0)
        await hostGitAction(root, "push");
      return pullRequest();
    default:
      throw new Error("Unsupported git action");
  }
}

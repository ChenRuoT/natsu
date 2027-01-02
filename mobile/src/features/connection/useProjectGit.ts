import { useCallback, useEffect, useSyncExternalStore } from "react";
import { makeCommandId } from "./nativeLink";
import { useConnectionActions, useConnectionState } from "./ConnectionProvider";
import { createSharedPollingStore } from "./projectPollingStore";

/** How the working copy's branch stands, for the commit sheet's actions. */
export type GitStatus = {
  branch: string;
  files: number;
  remote: boolean;
  upstream: boolean;
  defaultBranch: string;
  ahead: number;
  behind: number;
  aheadOfDefault: number;
  /** Whether the desktop can write a commit message here; not for remote projects. */
  canGenerate: boolean;
  /** The branch's open pull request. */
  pr: { number: number; url: string } | null;
};

export type GitAction =
  | { action: "stage" | "unstage"; paths: string[] }
  | { action: "stageAll" | "unstageAll" }
  | { action: "generate" }
  | { action: "commit"; message: string }
  | { action: "sync" }
  | { action: "pr" };

export function sameGitStatus(before: GitStatus, next: GitStatus): boolean {
  return (
    before.branch === next.branch &&
    before.files === next.files &&
    before.remote === next.remote &&
    before.upstream === next.upstream &&
    before.defaultBranch === next.defaultBranch &&
    before.ahead === next.ahead &&
    before.behind === next.behind &&
    before.aheadOfDefault === next.aheadOfDefault &&
    before.canGenerate === next.canGenerate &&
    before.pr?.number === next.pr?.number &&
    before.pr?.url === next.pr?.url
  );
}

const gitStore = createSharedPollingStore<GitStatus>({
  intervalMs: 10_000,
  isEqual: sameGitStatus,
});

/** Clears cached git status and active polling state (for tests). */
export function resetProjectGitStore() {
  gitStore.reset();
}

/**
 * The branch status behind the commit sheet, read while `enabled`, and a way to
 * run its actions on the desktop. Generating a message or pushing can take
 * longer than a request may, so an action is asked for again under the same ID
 * until the desktop has its answer.
 */
export function useProjectGit(
  projectId: string,
  enabled: boolean,
  worktreePath?: string,
  /** The composer's harness, which writes commit messages and pull requests. */
  harness?: string,
) {
  const { command } = useConnectionActions();
  const { pairing } = useConnectionState();
  const scope = worktreePath ? { projectId, worktreePath } : { projectId };
  const scopeKey = `${pairing?.desktop.fingerprint ?? ""}\n${projectId}\n${worktreePath ?? ""}`;

  const subscribe = useCallback(
    (listener: () => void) => gitStore.subscribe(scopeKey, listener),
    [scopeKey],
  );
  const getSnapshot = useCallback(
    () => gitStore.getSnapshot(scopeKey),
    [scopeKey],
  );
  const snapshot = useSyncExternalStore(subscribe, getSnapshot);

  const fetchGit = useCallback(
    () =>
      command<GitStatus>("project.git", {
        projectId,
        ...(worktreePath ? { worktreePath } : {}),
      }),
    [command, projectId, worktreePath],
  );

  useEffect(() => {
    if (!enabled) return;
    return gitStore.activate(scopeKey, fetchGit);
  }, [scopeKey, enabled, fetchGit]);

  const reload = useCallback(() => {
    gitStore.reload(scopeKey, fetchGit);
  }, [scopeKey, fetchGit]);

  const run = async (action: GitAction) => {
    const id = makeCommandId();
    const params = { ...scope, ...(harness ? { harness } : {}), ...action };
    for (;;) {
      const result = await command<{ pending?: boolean; message?: string; url?: string }>(
        "project.gitAction",
        params,
        id,
      );
      if (!result.pending) return result;
    }
  };

  return { status: snapshot.data, error: snapshot.error, reload, run };
}

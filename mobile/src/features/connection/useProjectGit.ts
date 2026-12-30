import { useCallback, useEffect, useRef, useState } from "react";
import { AppState } from "react-native";
import { makeCommandId } from "./nativeLink";
import { useConnection } from "./ConnectionProvider";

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

/** The last status read for each working copy, shown at once while it is read again. */
const lastRead = new Map<string, GitStatus>();

/** Shallow equality check for GitStatus so unchanged polls keep the same object reference. */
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
    (before.pr === next.pr ||
      (before.pr !== null &&
        next.pr !== null &&
        before.pr.number === next.pr.number &&
        before.pr.url === next.pr.url))
  );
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
  const { command } = useConnection();
  const scopeKey = `${projectId}\n${worktreePath ?? ""}`;
  const [status, setStatus] = useState<GitStatus | null>(() => lastRead.get(scopeKey) ?? null);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  const [shown, setShown] = useState(scopeKey);
  const hasErrorRef = useRef(false);
  if (shown !== scopeKey) {
    setShown(scopeKey);
    setStatus(lastRead.get(scopeKey) ?? null);
    setError(null);
  }

  useEffect(() => {
    hasErrorRef.current = false;
  }, [scopeKey]);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      if (AppState.currentState === "active") {
        try {
          const value = await command<GitStatus>("project.git", {
            projectId,
            ...(worktreePath ? { worktreePath } : {}),
          });
          const key = `${projectId}\n${worktreePath ?? ""}`;
          const before = lastRead.get(key);
          const same = !!before && sameGitStatus(before, value);
          if (!same) lastRead.set(key, value);
          if (!disposed) {
            if (!same) setStatus(value);
            if (hasErrorRef.current) {
              hasErrorRef.current = false;
              setError(null);
            }
          }
        } catch (reason) {
          if (!disposed) {
            hasErrorRef.current = true;
            setError(reason instanceof Error ? reason.message : String(reason));
          }
        }
      }
      if (!disposed) timer = setTimeout(() => void poll(), 10000);
    };
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [projectId, enabled, worktreePath, command, nonce]);

  const reload = useCallback(() => setNonce((n) => n + 1), []);

  const run = useCallback(
    async (action: GitAction) => {
      const id = makeCommandId();
      const params = {
        projectId,
        ...(worktreePath ? { worktreePath } : {}),
        ...(harness ? { harness } : {}),
        ...action,
      };
      for (;;) {
        const result = await command<{ pending?: boolean; message?: string; url?: string }>(
          "project.gitAction",
          params,
          id,
        );
        if (!result.pending) return result;
      }
    },
    [command, projectId, worktreePath, harness],
  );

  return { status, error, reload, run };
}

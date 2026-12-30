import { useCallback, useEffect, useState } from "react";
import { AppState } from "react-native";
import type { ChangedFile } from "@/features/workspace/types";
import { t as tNow } from "@/i18n/i18n";
import { useConnection } from "./ConnectionProvider";
export type Changes = {
  branch: string;
  files: ChangedFile[];
  worktreePath?: string;
  revision?: string;
};
/** The last changes read for each working copy, so a screen moved to shows
 *  them at once while it reads them again. */
const lastRead = new Map<string, Changes>();
const keyFor = (projectId: string, worktreePath?: string) =>
  `${projectId}\n${worktreePath ?? ""}`;

/** Fast change equality check: prefers the host's revision fingerprint, else
 *  compares lightweight file metadata shallowly without serializing payloads. */
export function sameChanges(before: Changes, next: Changes): boolean {
  if (before.branch !== next.branch || before.worktreePath !== next.worktreePath) {
    return false;
  }
  if (before.revision && next.revision) {
    return before.revision === next.revision;
  }
  if (before.files.length !== next.files.length) {
    return false;
  }
  for (let i = 0; i < before.files.length; i++) {
    const a = before.files[i];
    const b = next.files[i];
    if (
      a.relative !== b.relative ||
      a.status !== b.status ||
      a.additions !== b.additions ||
      a.deletions !== b.deletions ||
      a.staged !== b.staged ||
      a.unstaged !== b.unstaged ||
      a.hasDiff !== b.hasDiff ||
      a.lines?.length !== b.lines?.length ||
      // Legacy hosts send inline diffs. Edits can keep the same line counts.
      a.lines?.some((line, j) => {
        const other = b.lines?.[j];
        return !other || line.kind !== other.kind || line.text !== other.text ||
          line.oldNumber !== other.oldNumber || line.newNumber !== other.newNumber;
      })
    ) {
      return false;
    }
  }
  return true;
}

/** The project checkout's changes, or a worktree's when given its path. */
export function useProjectChanges(projectId: string, enabled: boolean, worktreePath?: string) {
  const { command } = useConnection();
  const [result, setResult] = useState<Changes | null>(
    () => lastRead.get(keyFor(projectId, worktreePath)) ?? null,
  );
  const [error, setError] = useState<string | null>(null);
  // Bumped to read again at once, say after a commit.
  const [nonce, setNonce] = useState(0);
  // Another working copy's changes aren't these; clear them rather than show them meanwhile.
  const [shown, setShown] = useState(worktreePath);
  if (shown !== worktreePath) {
    setShown(worktreePath);
    setResult(lastRead.get(keyFor(projectId, worktreePath)) ?? null);
    setError(null);
  }
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      if (AppState.currentState === "active") {
        try {
          const value = await command<Changes>("project.changes", {
            projectId,
            supportsFileDiff: true,
            ...(worktreePath ? { worktreePath } : {}),
          });
          // A desktop that predates worktrees answers with the checkout's
          // changes; say so rather than show them as the worktree's.
          if (value.worktreePath !== worktreePath)
            throw new Error(tNow("workspace.useProjectChanges.updateDesktop"));
          const key = keyFor(projectId, worktreePath);
          // Unchanged, the screen showing them needn't render again.
          const before = lastRead.get(key);
          const same = !!before && sameChanges(before, value);
          if (!same) lastRead.set(key, value);
          if (!disposed) {
            setResult(same ? before : value);
            setError(null);
          }
        } catch (reason) {
          if (!disposed)
            setError(reason instanceof Error ? reason.message : String(reason));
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
  return { result, error, reload };
}

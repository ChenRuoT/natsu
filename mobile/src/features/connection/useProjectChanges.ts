import { useCallback, useEffect, useSyncExternalStore } from "react";
import type { ChangedFile } from "@/features/workspace/types";
import { t as tNow } from "@/i18n/i18n";
import { useConnectionActions, useConnectionState } from "./ConnectionProvider";
import { createSharedPollingStore } from "./projectPollingStore";
export type Changes = {
  repository?: boolean;
  branch: string;
  files: ChangedFile[];
  worktreePath?: string;
  revision?: string;
};

const keyFor = (pairingKey: string, projectId: string, worktreePath?: string) =>
  `${pairingKey}\n${projectId}\n${worktreePath ?? ""}`;

/** Fast change equality check: prefers the host's revision fingerprint, else
 *  compares lightweight file metadata shallowly without serializing payloads. */
export function sameChanges(before: Changes, next: Changes): boolean {
  if (before.branch !== next.branch || before.worktreePath !== next.worktreePath ||
      before.repository !== next.repository) {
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

const changesStore = createSharedPollingStore<Changes>({
  intervalMs: 10_000,
  isEqual: sameChanges,
});

/** Clears cached changes and active polling state (for tests). */
export function resetProjectChangesStore() {
  changesStore.reset();
}

/** The project checkout's changes, or a worktree's when given its path. */
export function useProjectChanges(projectId: string, enabled: boolean, worktreePath?: string) {
  const { command } = useConnectionActions();
  const { pairing, connected } = useConnectionState();
  const scopeKey = keyFor(pairing?.desktop.fingerprint ?? "", projectId, worktreePath);

  const subscribe = useCallback(
    (listener: () => void) => changesStore.subscribe(scopeKey, listener),
    [scopeKey],
  );
  const getSnapshot = useCallback(
    () => changesStore.getSnapshot(scopeKey),
    [scopeKey],
  );
  const snapshot = useSyncExternalStore(subscribe, getSnapshot);

  const fetchChanges = useCallback(async () => {
    const value = await command<Changes>("project.changes", {
      projectId,
      supportsFileDiff: true,
      ...(worktreePath ? { worktreePath } : {}),
    });
    if (!value || !Array.isArray(value.files) || typeof value.branch !== "string" ||
        (value.repository !== undefined && typeof value.repository !== "boolean")) {
      throw new Error(tNow("workspace.workspaceMenuAndroid.failed"));
    }
    // A desktop that predates worktrees answers with the checkout's
    // changes; say so rather than show them as the worktree's.
    if (value.worktreePath !== worktreePath) {
      throw new Error(tNow("workspace.useProjectChanges.updateDesktop"));
    }
    return value;
  }, [command, projectId, worktreePath]);

  useEffect(() => {
    if (!enabled || connected === false) return;
    return changesStore.activate(scopeKey, fetchChanges);
  }, [scopeKey, enabled, connected, fetchChanges]);

  const reload = useCallback(() => {
    changesStore.reload(scopeKey, fetchChanges);
  }, [scopeKey, fetchChanges]);

  const { data: result, error, current } = snapshot;
  const status: ChangeStatus = result
    ? !current || error !== null || connected === false ? "stale"
      : result.repository === false ? "plain"
      : result.files.length ? "changed"
      // A legacy peer may encode a plain folder as an empty branch and list.
      : result.repository === true || result.branch ? "clean" : "unmeasured"
    : error !== null || connected === false ? "failed" : enabled ? "loading" : "unmeasured";
  return { result, error, status, reload };
}

export type ChangeStatus = "unmeasured" | "loading" | "plain" | "clean" | "changed" | "stale" | "failed";

import { useEffect, useMemo, useState } from "react";
import type { Worktree } from "@/features/workspace/types";
import { useConnectionActions, useConnectionState } from "./ConnectionProvider";
/** The last list read for each project, shown at once while it is read again. */
const lastRead = new Map<string, Worktree[]>();
/**
 * The project's other worktrees, fetched once per screen for the workspace
 * menu. `loaded` once there is a list to go by, from this read or the last.
 * Read only once `enabled`; until then the last list stands.
 */
export function useProjectWorktrees(projectId: string, enabled = true) {
  const { command } = useConnectionActions();
  const { pairing, connected } = useConnectionState();
  const key = JSON.stringify([pairing?.desktop.fingerprint, projectId]);
  const request = useMemo(() => ({ key, enabled, connected }), [key, enabled, connected]);
  const [snapshot, setSnapshot] = useState<{ request: typeof request; items: Worktree[]; current: boolean }>();
  const hit = snapshot?.request === request ? snapshot : undefined;
  const worktrees = hit?.items ?? lastRead.get(key);
  useEffect(() => {
    if (!request.enabled || request.connected === false) return;
    let disposed = false;
    command<{ worktrees: Worktree[] }>("project.worktrees", { projectId })
      .then((value) => {
        if (disposed) return;
        lastRead.set(key, value.worktrees);
        setSnapshot({ request, items: value.worktrees, current: true });
      })
      // An older desktop doesn't answer this; the menu then offers no existing ones.
      .catch(() => {
        if (!disposed) setSnapshot({ request, items: lastRead.get(key) ?? [], current: false });
      });
    return () => {
      disposed = true;
    };
  }, [projectId, key, command, request]);
  return { worktrees: worktrees ?? [], loaded: worktrees !== undefined, current: hit?.current };
}

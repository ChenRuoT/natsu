/** The boundaries the user approved. */
/**
 * How writers are kept apart. "worktree": each has its own Git worktree and
 * the lead merges it. "shared": the project is not a Git repository with a
 * commit, so writers edit the lead's folder directly, each in its own files.
 */
export type SwarmIsolation = "worktree" | "shared";

export type SwarmLimits = {
  /** Members that may run a turn at the same time. */
  active: number;
  /** Turns the swarm may spend in total, the lead's included. */
  turns: number;
};

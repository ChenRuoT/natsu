import type { HarnessId } from "../../sessions/model/session";
import type { OrchestrationWorkspace } from "../../orchestration/model/orchestrationState";
import type { OrchestrationChoice } from "../../orchestration/model/orchestrationPlan";
import type { SwarmPreferenceSnapshot } from "./preferences";

/**
 * A Swarm is CLI agents working toward one goal and talking on a shared
 * board. The state below is everything Natsu keeps about it. It records the
 * boundaries Natsu enforces (write scopes, checkouts, limits) and the
 * conversation; how the work is divided, who talks to whom and when it is
 * done are decisions the lead and members make, so nothing here encodes a
 * workflow.
 */
export type SwarmStatus = "active" | "paused" | "finished" | "stopped";

/**
 * idle: between turns; a post that reaches it starts its next turn.
 * running / stopping: a turn is in flight / being stopped.
 * merging: the lead is bringing its checkout into the project.
 * stopped: Natsu or the lead stopped it; only the lead or the user wakes it.
 * retired: no longer part of the swarm.
 */
export type MemberState =
  | "idle"
  | "running"
  | "stopping"
  | "merging"
  | "stopped"
  | "retired";

/** Why a member is stopped. */
export type StopKind = "boundary" | "failure" | "interrupt" | "lead";

/** One message on the board. A member's final reply each turn is a post. */
export type SwarmPost = {
  n: number;
  /** A member name, "lead" or "user". */
  from: string;
  /** Member names, "lead" or "all"; empty means "on the board". */
  to: string[];
  text: string;
  at: number;
  /** Reaches its recipients at their next turn without waking them. */
  quiet?: boolean;
};

export type SwarmMember = {
  /** Unique handle; the address on the board. */
  name: string;
  sessionId: string;
  /** One line describing what the member is for. */
  role: string;
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
  /** Write scope relative to the project; empty for a read-only member. */
  files: string[];
  /** The scope resolved in the lead checkout (for exclusive ownership). */
  scopes: string[];
  /** The scope resolved in the member's own checkout. */
  writeScopes?: string[];
  scratchDir?: string;
  /** Members whose every post reaches this one. */
  watches: string[];
  state: MemberState;
  /** Highest post number already delivered to this member. */
  seen: number;
  turns: number;
  /** Its checkout; absent until its first turn and after a merge. */
  workspace?: OrchestrationWorkspace;
  /** The turn in flight; `through` is the last post it was given. */
  turn?: { id: string; through: number; startedAt: number };
  stoppedBy?: StopKind;
  stoppedAt?: number;
  note?: string;
  /** Delivered with its next turn, e.g. after an interruption. */
  retry?: string;
};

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

export type SwarmRun = {
  version: 1;
  /** The plan card's block ID; one run per approved plan. */
  id: string;
  leadId: string;
  title: string;
  goal: string;
  /** The lead's checkout: where merged work lands. */
  workspace: OrchestrationWorkspace;
  status: SwarmStatus;
  limits: SwarmLimits;
  /** Harness/model pairs members may run. */
  choices: OrchestrationChoice[];
  /** User model preferences resolved when the swarm was planned. */
  preferences?: SwarmPreferenceSnapshot;
  members: SwarmMember[];
  posts: SwarmPost[];
  /** Turns spent so far, the lead's included. */
  turns: number;
  /** Highest post number the lead has been shown. */
  leadSeen: number;
  /** Events already reported to the lead. */
  announced: string[];
  startedAt: number;
  /** The Natsu executable the lead's control client runs. */
  cli: string;
  /** Renewed whenever control is granted, so providers reconnect. */
  epoch: string;
  /** The board, written in full for members to read. */
  boardFile?: string;
  /** Absent on swarms saved before it existed: those used worktrees. */
  isolation?: SwarmIsolation;
  error?: string;
  /** Lead control receipts, so a retried request never applies twice. */
  requests: Record<string, { signature: string; result: unknown }>;
};

export type TurnOutcome = {
  status: "completed" | "failed" | "cancelled";
  text: string;
  error?: string;
};

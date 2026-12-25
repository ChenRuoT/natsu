import type { OrchestrationChoice } from "../../orchestration/model/orchestrationPlan";
import type { HarnessId, RuntimeMode } from "../../sessions/model/session";
import type { SwarmPreferenceSnapshot } from "./preferences";
import type { SwarmIsolation, SwarmLimits } from "./types";

/** One member as the lead planned it and the user may edit it. */
export type SwarmPlanMember = {
  name: string;
  role: string;
  /** The member's first post from the lead: everything it starts with. */
  brief: string;
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
  files: string[];
  watches: string[];
  /** Start at once; otherwise it waits until a post reaches it. */
  wake: boolean;
};

/**
 * The plan card. Execution needs the user's confirmation of this card, unless
 * the lead's permission mode already lets agents act without asking.
 */
export type SwarmProposal = {
  version: 1;
  kind: "swarm";
  leadId: string;
  cwd: string;
  /** The checkout inspected while planning; merged work lands here. */
  checkoutCwd?: string;
  request: string;
  author: OrchestrationChoice;
  choices: OrchestrationChoice[];
  limits: SwarmLimits;
  status: "planning" | "ready" | "invalid" | "starting" | "approved";
  title: string;
  summary: string;
  members: SwarmPlanMember[];
  error?: string;
  /** Detected before planning; the swarm detects it again when it starts. */
  isolation?: SwarmIsolation;
  /** Snapshot of user model preferences resolved when planning started. */
  preferences?: SwarmPreferenceSnapshot;
  /** Kept on an invalid card so a retry repairs the response directly. */
  response?: string;
  /** Started without confirmation, under the lead's permission mode at the time. */
  autoStarted?: RuntimeMode;
};

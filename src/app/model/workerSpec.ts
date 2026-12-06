import type { HarnessId } from "../../features/sessions/model/session";
import type { OrchestrationWorkspace } from "../../features/orchestration/model/orchestrationState";

/**
 * One managed agent as the app's worker primitives see it, whichever team
 * engine (Orchestrator or Swarm) runs it: its session, model and checkout.
 */
export type WorkerSpec = {
  leadId: string;
  projectCwd: string;
  /** The lead's checkout: shared agents work here, isolated ones merge here. */
  leadCheckoutCwd: string;
  /** Temporary branch for an isolated checkout. */
  branch: string;
  sessionId: string;
  title: string;
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
  /** Works in the lead's checkout instead of its own worktree. */
  shared: boolean;
  /** Its retained checkout, if it already has one. */
  workspace?: OrchestrationWorkspace;
  /** Its write scopes resolved in its own checkout; only these integrate. */
  scopes?: string[];
};

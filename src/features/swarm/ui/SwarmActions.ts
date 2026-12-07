import { createContext } from "react";
import type { SwarmProposal } from "../model/plan";
import type { OrchestrationWorkerDetail } from "../../orchestration/ui/OrchestrationActions";

/** What a Swarm card can ask the app to do. Absent where no workspace backs it. */
export const SwarmActions = createContext<{
  /** Save the user's edits to a ready plan. */
  update(leadId: string, blockId: string, proposal: SwarmProposal): void;
  /** Start the swarm the card describes. */
  confirm(leadId: string, blockId: string): Promise<void>;
  /** Plan again, repairing an invalid response. */
  retry(leadId: string, blockId: string): void;
  /** Open members as tabs beside the lead. */
  openAgents?(workers: OrchestrationWorkerDetail[]): void;
  /** Open Swarm preferred model settings. */
  openPreferences?(): void;
} | null>(null);

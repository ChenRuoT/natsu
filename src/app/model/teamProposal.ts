import type { Block, Session } from "../../features/sessions/model/session";
import {
  completeOrchestrationProposal,
  completeOrRepairOrchestrationProposal,
  orchestrationPlanningPrompt,
  orchestrationRepairPrompt,
  proposalBlock,
  withOrchestrationProposal,
  type OrchestrationProposal,
  type OrchestrationSettings,
} from "../../features/orchestration/model/orchestrationPlan";
import {
  completeSwarmProposal,
  swarmPlanningPrompt,
  swarmProposalMarkdown,
  swarmRepairPrompt,
  type SwarmProposal,
} from "../../features/swarm/model/plan";

/**
 * The plan card a planning turn produces: an Orchestrator proposal or a
 * Swarm plan. The planning turn itself is shared; each feature owns its card.
 */
export type TeamProposal = OrchestrationProposal | SwarmProposal;

export const isSwarmProposal = (
  proposal: TeamProposal,
): proposal is SwarmProposal => (proposal as SwarmProposal).kind === "swarm";

export function teamProposalBlock(id: string, proposal: TeamProposal): Block {
  if (!isSwarmProposal(proposal)) return proposalBlock(id, proposal);
  return {
    id,
    role: "plan",
    text: swarmProposalMarkdown(proposal),
    swarm: proposal,
    streaming: true,
  };
}

export function withTeamProposal(
  session: Session,
  blockId: string,
  proposal: TeamProposal,
): Session {
  if (!isSwarmProposal(proposal))
    return withOrchestrationProposal(session, blockId, proposal);
  return {
    ...session,
    blocks: session.blocks.map((block) =>
      block.id === blockId
        ? {
            ...block,
            text: swarmProposalMarkdown(proposal),
            swarm: proposal,
            streaming: proposal.status === "planning",
          }
        : block,
    ),
  };
}

/** Attach the discovered harness/model catalog to a planning card. */
export function withCatalog(
  proposal: TeamProposal,
  settings: OrchestrationSettings,
): TeamProposal {
  return isSwarmProposal(proposal)
    ? { ...proposal, choices: settings.choices }
    : { ...proposal, settings };
}

export function teamPlanningPrompt(proposal: TeamProposal, prompt: string): string {
  return isSwarmProposal(proposal)
    ? swarmPlanningPrompt(prompt, proposal)
    : orchestrationPlanningPrompt(
        prompt,
        proposal.settings,
        proposal.checkoutCwd ?? proposal.cwd,
      );
}

export function teamRepairPrompt(
  proposal: TeamProposal,
  retry: { error?: string; response?: string },
): string {
  return isSwarmProposal(proposal)
    ? swarmRepairPrompt({ ...proposal, ...retry })
    : orchestrationRepairPrompt({ ...proposal, ...retry });
}

export function completeTeamProposal(
  proposal: TeamProposal,
  response: string,
  error?: string,
): TeamProposal {
  return isSwarmProposal(proposal)
    ? completeSwarmProposal(proposal, response, error)
    : completeOrchestrationProposal(proposal, response, error);
}

/** At most one corrective turn; provider failures never loop. */
export async function completeOrRepairTeamProposal(
  proposal: TeamProposal,
  response: string,
  repair: (prompt: string) => Promise<string>,
  canRepair: () => boolean,
): Promise<TeamProposal> {
  if (!isSwarmProposal(proposal))
    return completeOrRepairOrchestrationProposal(proposal, response, repair, canRepair);
  const first = completeSwarmProposal(proposal, response);
  if (first.status !== "invalid" || !canRepair()) return first;
  return completeSwarmProposal(proposal, await repair(swarmRepairPrompt(first)));
}

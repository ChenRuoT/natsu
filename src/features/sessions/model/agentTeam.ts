import { useMemo, useSyncExternalStore } from "react";
import type { HarnessId } from "./session";
import type { TaskStatus } from "../../orchestration/model/orchestrationState";
import { orchestrator } from "../../orchestration/model/orchestration";
import { swarm } from "../../swarm/model/engine";
import { swarmTeam } from "../../swarm/model/team";

/**
 * A lead session and the agents it runs, as session-level code sees it:
 * which sessions are managed, by whom, in which checkout and how they are
 * doing. Orchestrator runs and swarms both have this shape; their engines
 * are independent.
 */
export type AgentTeam = {
  leadId: string;
  status: "active" | "paused" | "stopped" | "finished";
  kind?: "swarm";
  cwd: string;
  workspace?: { checkoutCwd: string };
  tasks: {
    sessionId: string;
    title: string;
    harness: HarnessId;
    model: string;
    status: TaskStatus;
  }[];
};

export const teamCheckoutCwd = (team: AgentTeam) =>
  team.workspace?.checkoutCwd ?? team.cwd;

export const liveTeam = (team: AgentTeam) =>
  team.status === "active" || team.status === "paused";

/** Every team in the app: orchestrator runs and swarms. */
export function useAgentTeams(): readonly AgentTeam[] {
  const runs = useSyncExternalStore(
    orchestrator.subscribe,
    orchestrator.snapshot,
    orchestrator.snapshot,
  );
  const swarms = useSyncExternalStore(swarm.subscribe, swarm.snapshot, swarm.snapshot);
  return useMemo(() => [...runs, ...swarms.map(swarmTeam)], [runs, swarms]);
}

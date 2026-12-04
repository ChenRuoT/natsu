import type { TaskStatus } from "../../orchestration/model/orchestrationState";
import type { AgentTeam } from "../../sessions/model/agentTeam";
import { wanted } from "./core";
import type { SwarmMember, SwarmRun } from "./types";

/** A member's state in the vocabulary the sidebar and tabs share. */
export function memberStatus(run: SwarmRun, member: SwarmMember): TaskStatus {
  switch (member.state) {
    case "running":
    case "merging":
      return "running";
    case "stopping":
      return "cancelling";
    case "retired":
      return "cancelled";
    case "stopped":
      return member.stoppedBy === "boundary"
        ? "blocked"
        : member.stoppedBy === "failure"
          ? "failed"
          : "interrupted";
    case "idle":
      return run.status === "active" && wanted(run, member) ? "queued" : "completed";
  }
}

export function swarmTeam(run: SwarmRun): AgentTeam {
  return {
    leadId: run.leadId,
    status: run.status,
    kind: "swarm",
    cwd: run.workspace.projectCwd,
    workspace: run.workspace,
    tasks: run.members.map((member) => ({
      sessionId: member.sessionId,
      title: member.name,
      harness: member.harness,
      model: member.model,
      status: memberStatus(run, member),
    })),
  };
}

import type { Mono, Project, SessionSummary } from "@/features/workspace/types";
import type { TFunction } from "@/i18n/i18n";

export type Waiting = NonNullable<SessionSummary["waiting"]>;

export function requestLabel(waiting: Waiting | undefined, t: TFunction) {
  if (waiting === "approval") return t("sessions.liveSessions.needsApproval");
  if (waiting === "question") return t("sessions.liveSessions.hasQuestion");
  return undefined;
}

type Destination =
  | { kind: "mono"; mono: Mono }
  | { kind: "session"; session: SessionSummary; project: Project };

/** Only live catalog entries can advertise work. Remembered pages contain
 * navigation metadata and may outlive a resolved or revoked request. */
export function pendingRequests(projects: Project[], monos: Mono[], sessions: SessionSummary[]) {
  const visible = new Map(projects.map((project) => [project.id, project]));
  const byProject = new Map<string, SessionSummary[]>();
  const requests: Destination[] = [];
  for (const mono of monos) {
    if (mono.waiting || mono.status === "needs-you") requests.push({ kind: "mono", mono });
  }
  const seen = new Set<string>();
  for (const session of sessions) {
    if (!session.waiting || seen.has(session.id)) continue;
    const project = visible.get(session.projectId);
    if (!project) continue;
    seen.add(session.id);
    requests.push({ kind: "session", session, project });
    const group = byProject.get(project.id) ?? [];
    group.push(session);
    byProject.set(project.id, group);
  }
  return { requests, byProject };
}

export function requestSummary(sessions: SessionSummary[] | undefined, t: TFunction) {
  if (!sessions?.length) return "";
  const approvals = sessions.filter((s) => s.waiting === "approval").length;
  const questions = sessions.filter((s) => s.waiting === "question").length;
  return [
    approvals && t("sessions.pending.approvals", { count: approvals }),
    questions && t("sessions.pending.questions", { count: questions }),
  ].filter(Boolean).join(" · ");
}

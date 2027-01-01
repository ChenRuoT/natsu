import type { NotificationCategory } from "@/features/settings/notifications";
import type { SessionSummary } from "@/features/workspace/types";

/** What a notification carries. A push holds only a reference that the
 *  computer it is from explains when asked, though an older desktop's names
 *  the session or Mono; the phone's own also say what they are for. */
export type NoticeData = {
  projectId?: string;
  sessionId?: string;
  monoId?: string;
  /** The computer that sent it, by fingerprint; missing from an older one. */
  node?: string;
  /** The reference that computer explains. */
  ref?: string;
  /** For the phone's own alerts: the computer, by fingerprint, and the kind. */
  computer?: string;
  category?: NotificationCategory;
};

export function expectedRequest(category: NotificationCategory | undefined) {
  return category === "agentApproval" ? "approval" : category === "agentQuestion" ? "question" : undefined;
}

/**
 * Whether a session's notification still in the tray has nothing left to say,
 * now that its session is known: it was read, what it asked was settled, or
 * the session has gone on since it finished. Kept when that isn't certain.
 */
export function isSettled(
  category: NotificationCategory | undefined,
  session: Pick<SessionSummary, "busy" | "waiting">,
  viewing: boolean,
): boolean {
  if (viewing) return true;
  if (session.waiting)
    return (
      category === "agentFinished" ||
      (category === "agentApproval" && session.waiting !== "approval") ||
      (category === "agentQuestion" && session.waiting !== "question")
    );
  // Answered and working again, or working on what came after it finished.
  if (session.busy) return true;
  return category === "agentApproval" || category === "agentQuestion";
}

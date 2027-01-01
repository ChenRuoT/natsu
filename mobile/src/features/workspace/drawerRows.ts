import type { Mono, Project, SessionSummary } from "./types";

export type Filter = "all" | "unread" | "working";
export type Show = "both" | "monos" | "projects";

export function projectUnread(project: Project): number | undefined {
  const count = project.unreadSessions;
  return typeof count === "number" && Number.isSafeInteger(count) && count >= 0 ? count : undefined;
}

/** Waiting for input is independent of both work in progress and unseen replies.
 * Every busy session travels with the catalog, including those beyond its recent page. */
export function drawerRows(
  projects: Project[], roster: Mono[], sessions: SessionSummary[], unread: ReadonlySet<string>,
  show: Show, filter: Filter, query: string, connected: boolean,
) {
  const needle = query.trim().toLowerCase();
  const matches = ({ name }: { name: string }) => !needle || name.toLowerCase().includes(needle);
  const active = new Set<string>();
  const waiting = new Set<string>();
  for (const session of sessions) {
    if (session.waiting) waiting.add(session.projectId);
    else if (session.busy) active.add(session.projectId);
  }
  const namedMonos = show === "projects" ? [] : roster.filter(matches);
  const namedProjects = show === "monos" ? [] : projects.filter(matches);
  const listedMonos = namedMonos
    .filter(mono => filter === "all" || (filter === "unread" ? unread.has(mono.id)
      : mono.status === "working" && !mono.waiting))
    .sort((a,b) => (b.lastActiveAt || 0) - (a.lastActiveAt || 0));
  const listedProjects = namedProjects.filter(project => filter === "all" ||
    (filter === "unread" ? (projectUnread(project) ?? 0) > 0
      : active.has(project.id) || (!!project.busy && !waiting.has(project.id))));
  const unsupported = filter === "unread" && namedProjects.some(p => projectUnread(p) === undefined);
  const configured = projects.length > 0 || roster.length > 0;
  const empty = listedMonos.length || listedProjects.length ? undefined
    : !connected && !configured ? "unavailable"
    : !configured ? "none"
    : unsupported ? "unsupported"
    : needle && !namedProjects.length && !namedMonos.length ? "search"
    : filter === "unread" ? "read"
    : filter === "working" ? "idle" : "search";
  return { listedMonos, listedProjects, unsupported, empty };
}

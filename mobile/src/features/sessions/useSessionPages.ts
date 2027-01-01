import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { useCatalog } from "@/features/connection/ConnectionProvider";
import type { SessionSummary } from "@/features/workspace/types";
import { type SessionPage, useWorkspaceActions } from "@/features/workspace/WorkspaceProvider";

type Source = ReturnType<typeof useWorkspaceActions>["listSessions"];
type Pages = SessionPage & { source: Source; key: string };

// WorkspaceProvider remounts for a new pairing. Its stable listSessions
// callback scopes results to that provider, even for identical project IDs.
const recent = new WeakMap<Source, Map<string, Pages>>();
const MAX_LISTS = 8;
const MAX_ROWS = 60;

function remember(page: Pages) {
  let cache = recent.get(page.source);
  if (!cache) {
    cache = new Map();
    recent.set(page.source, cache);
  }
  cache.delete(page.key);
  cache.set(page.key, page.sessions.length > MAX_ROWS
    ? { ...page, sessions: page.sessions.slice(0, MAX_ROWS), hasMore: true } : page);
  const oldest = cache.keys().next().value;
  if (oldest !== undefined && cache.size > MAX_LISTS) cache.delete(oldest);
}

function matches(session: SessionSummary, query: string) {
  return !query || [session.title, session.model, session.branch]
    .some((field) => field.toLowerCase().includes(query));
}

/** Show the most recent page while the visible project refreshes. Only the
 * live list holds its full scrollback. An inactive list sends no requests. */
export function useSessionPages(projectId: string, query: string, active: boolean) {
  const { listSessions } = useWorkspaceActions();
  const catalog = useCatalog();
  // The poll carries only a prefix plus active sessions. It can invalidate
  // a page, but cannot decide which older rows were archived or displaced.
  // Ignore progress ticks and changes to other projects.
  const order = active ? JSON.stringify(catalog.sessions
    .filter((session) => session.projectId === projectId && matches(session, query))
    .map((session) => session.id)) : "";
  const key = JSON.stringify([projectId, query]);
  const [pages, setPages] = useState<Pages | null>(null);
  const [loading, setLoading] = useState<Pages | null>(null);
  const current = pages?.source === listSessions && pages.key === key
    ? pages : recent.get(listSessions)?.get(key) ?? null;
  const fetching = useRef<object | null>(null);
  useLayoutEffect(() => {
    // An old offset cannot be applied to a replaced first page or a new query.
    return () => {
      fetching.current = null;
      setLoading(null);
    };
  }, [current, active, order]);

  useEffect(() => {
    if (pages) remember(pages);
  }, [pages]);

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    const timer = setTimeout(
      () => {
        listSessions(projectId, query, 0).then(
          (page) => {
            if (cancelled) return;
            setPages((previous) => {
              const next = { source: listSessions, key, ...page };
              if (previous?.source !== listSessions || previous.key !== key) return next;
              if (sameFirstPage(previous, page)) return previous;
              return joinScrollback(next, previous);
            });
          },
          () => {
            // An older desktop without paging: the poll's recent sessions stand in.
          },
        );
      },
      query ? 250 : 0,
    );
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [active, key, projectId, query, listSessions, order]);

  if (!current) return null;
  const loadMore = () => {
    if (!active || !current.hasMore || fetching.current) return;
    const request = {};
    fetching.current = request;
    setLoading(current);
    listSessions(projectId, query, current.sessions.length)
      .then((page) => {
        if (fetching.current !== request) return;
        // New sessions shift the offsets. Skip any already listed.
        const seen = new Set(current.sessions.map((session) => session.id));
        setPages({
          source: listSessions,
          key,
          sessions: [...current.sessions, ...page.sessions.filter((s) => !seen.has(s.id))],
          hasMore: page.hasMore,
        });
      }, () => {})
      .finally(() => {
        if (fetching.current === request) {
          fetching.current = null;
          setLoading(null);
        }
      });
  };

  return { sessions: current.sessions, hasMore: current.hasMore, loadMore, loadingMore: loading === current };
}

// A prepend or reorder shifts offsets. Keep loaded history only when the
// refreshed page still has a boundary in it. A final page replaces it all.
function joinScrollback(next: Pages, previous: Pages): Pages {
  if (!next.hasMore || !next.sessions.length || previous.sessions.length <= next.sessions.length)
    return next;
  const last = next.sessions.at(-1)!.id;
  const boundary = previous.sessions.findIndex((session) => session.id === last);
  if (boundary < 0) return next;
  const seen = new Set(next.sessions.map((session) => session.id));
  const tail = previous.sessions.slice(boundary + 1).filter((session) => !seen.has(session.id));
  return { ...next, sessions: [...next.sessions, ...tail] };
}

function sameFirstPage(shown: SessionPage, page: SessionPage) {
  // A shorter final page is authoritative, even when it is empty or the
  // remaining sessions are an unchanged prefix of the old results.
  const extra = shown.sessions.length - page.sessions.length;
  if (extra < 0 || (extra > 0 && !page.hasMore)) return false;
  if (extra === 0 && page.hasMore !== shown.hasMore) return false;
  return page.sessions.every(
    (session, index) => JSON.stringify(session) === JSON.stringify(shown.sessions[index]),
  );
}

/**
 * What a session list shows: the paged sessions, kept fresh by the poll's copy
 * of any it carries and by renames and deletes made here, or, until the first
 * page lands, the poll's recent ones matching the search.
 */
export function visibleSessions(
  pages: ReturnType<typeof useSessionPages>,
  recent: SessionSummary[],
  query: string,
  edited: (session: SessionSummary) => SessionSummary | null,
) {
  if (!pages) return recent.filter((session) => matches(session, query));
  const live = new Map(recent.map((session) => [session.id, session]));
  return pages.sessions.flatMap((session) => {
    const poll = live.get(session.id);
    // A page can be newer than the last workspace poll, especially when
    // returning from a chat. Only Host revisions can be ordered reliably.
    const newerPage = poll?.revision !== undefined && session.revision !== undefined &&
      poll.revision < session.revision;
    const row = edited(poll && !newerPage ? poll : session);
    return row && matches(row, query) ? row : [];
  });
}

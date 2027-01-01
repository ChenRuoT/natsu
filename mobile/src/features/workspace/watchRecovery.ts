import type { Catalog } from "@/features/connection/ConnectionProvider";
import type { ConversationProgress, Turn } from "./types";

// A quiet watch is normal after a snapshot. Before the first snapshot, or
// when only the catalog advanced, the same silence needs a bounded read.
const FIRST_SNAPSHOT_MS = 2_000;
const CATALOG_GRACE_MS = 900;
const RETRY_MS = [3_000, 9_000];

function version(value?: number) {
  return value !== undefined && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

type Hint = { at: number; revision?: number; activity?: string; preview?: string };
export function conversationHint(catalog: Catalog, id: string | null): Hint | null {
  if (!id) return null;
  if (id.startsWith("mono:")) {
    const mono = catalog.monos.find((m) => m.id === id.slice(5));
    return mono ? { at: mono.lastActiveAt, activity: mono.status, preview: mono.lastMessage } : null;
  }
  const session = catalog.sessions.find((s) => s.id === id);
  return session ? {
    at: session.updatedAt,
    revision: version(session.revision),
    activity: session.waiting ?? (session.busy ? "working" : "idle"),
  } : null;
}

function same(a: Hint | null, b: Hint | null) {
  return a?.revision === b?.revision && a?.at === b?.at && a?.activity === b?.activity && a?.preview === b?.preview;
}

/** Compare the most recent visible message only. A repeated line in an
 * earlier turn, hidden work, or an optimistic echo isn't a read receipt. */
export function latestText(turns: Turn[]): string | null {
  for (let i = turns.length - 1; i >= 0; i--) {
    const turn = turns[i];
    if (turn.id.startsWith("pending:")) return null;
    const item = turn.items.findLast((item) => item.type === "text" || item.type === "user");
    if (item) return item.text.trim();
  }
  return null;
}

export type SyncState = "checking" | "current" | "stale";
export type RepairResult = "received" | "superseded" | "retry" | "refused";

/** One supervisor per visible conversation. Independent of the native next()
 * timeout. Reads are single-flight, even when the catalog changes mid-read.
 * Never sends, answers or decides anything on behalf of the user. */
export function watchRecovery(
  initial: Hint | null,
  publish: (state: SyncState) => void,
  read: (relevant: () => boolean) => Promise<RepairResult>,
  replaceStream: () => void,
) {
  let target = initial;
  let lastText: string | null = null;
  let lastBusy: boolean | undefined;
  let lastRevision: number | undefined;
  let lastAt: number | undefined;
  let revision = 0;
  let failures = 0;
  let hasBaseline = false;
  let streamEnded = false;
  let catalogAdvanced = false;
  let disposed = false;
  let checking = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let state: SyncState = "checking";
  publish(state);

  function regresses(progress: ConversationProgress) {
    const value = version(progress.revision);
    return value !== undefined && lastRevision !== undefined && value < lastRevision;
  }
  function remember(text: string | null, busy: boolean | undefined, progress: ConversationProgress) {
    hasBaseline = true;
    lastText = text;
    lastBusy = busy;
    lastRevision = version(progress.revision);
    lastAt = version(progress.updatedAt);
  }
  function matches(hint: Hint) {
    if (hint.revision !== undefined && lastRevision !== undefined)
      return lastRevision >= hint.revision;
    if (hint.activity !== (lastBusy ? "working" : "idle")) return false;
    // A Mono's actual preview outranks a timestamp. A GPUI session's
    // wall clock is only an equality hint, never an ordering guarantee.
    if (hint.preview !== undefined)
      return !!hint.preview && lastText === hint.preview.trim();
    return !!lastAt && lastAt === hint.at;
  }
  function change(next: SyncState) {
    if (state === next || disposed) return;
    state = next;
    publish(state);
  }
  function cancel() {
    clearTimeout(timer);
    timer = undefined;
  }
  function schedule(delay: number) {
    if (disposed || timer !== undefined || checking) return;
    timer = setTimeout(() => {
      timer = undefined;
      void repair();
    }, delay);
  }
  function current() {
    cancel();
    failures = 0;
    catalogAdvanced = false;
    change("current");
  }
  async function repair() {
    if (disposed || checking) return;
    cancel();
    checking = true;
    const request = revision;
    const relevant = () => !disposed && request === revision;
    const result = await read(relevant);
    checking = false;
    if (disposed) return;
    if (!relevant() || result === "superseded") {
      if (state === "checking") schedule(CATALOG_GRACE_MS);
      return;
    }
    if (result === "received") {
      current();
      // Further patches would be relative to the old stream, not the read.
      // Ask once for a fresh baseline, without rearming the initial timeout.
      replaceStream();
      return;
    }
    hasBaseline = false;
    change("stale");
    if (result === "retry" && failures < RETRY_MS.length) schedule(RETRY_MS[failures++]);
  }
  schedule(FIRST_SNAPSHOT_MS);
  return {
    acceptRead(turns: Turn[], busy: boolean, progress: ConversationProgress) {
      const value = version(progress.revision);
      if (regresses(progress) ||
          (value !== undefined && target?.revision !== undefined && value < target.revision))
        return false;
      remember(latestText(turns), busy, progress);
      current();
      if (streamEnded) {
        // Any authoritative read can restore a closed watch, including a
        // post-send read. Supersede the repair so it cannot reopen twice.
        revision++;
        streamEnded = false;
        replaceStream();
      }
      return true;
    },
    snapshot(turns: Turn[], busy: boolean | undefined, progress: ConversationProgress) {
      // An older baseline can arrive after a corrective read. Do not let
      // it overwrite the confirmed transcript or its run and approval IDs.
      if (regresses(progress)) return false;
      const value = version(progress.revision);
      if (value !== undefined && target?.revision !== undefined && value < target.revision) {
        change("checking");
        schedule(CATALOG_GRACE_MS);
        return false;
      }
      streamEnded = false;
      revision++;
      const text = latestText(turns);
      const advanced = lastText !== null && text !== lastText;
      remember(text, busy, progress);
      // A Mono preview may be ahead when the watch opens. If the live
      // transcript then keeps moving while the catalog stands still, don't
      // restart a healthy stream just because the old preview hasn't caught up.
      if (state !== "current" && target?.preview && lastText !== target.preview.trim() &&
          !busy && (catalogAdvanced || !advanced)) {
        change("checking");
        schedule(CATALOG_GRACE_MS);
        return true;
      }
      current();
      return true;
    },
    catalog(next: Hint | null) {
      if (same(next, target)) return;
      target = next;
      if (!next) return;
      catalogAdvanced = true;
      revision++;
      failures = 0;
      // A first frame can beat an old catalog. It is evidence even while
      // checking, but a matching preview cannot bring back a closed watch.
      if (hasBaseline && !streamEnded && matches(next)) {
        current();
        return;
      }
      change("checking");
      schedule(CATALOG_GRACE_MS);
    },
    retry(reason?: "stream-ended") {
      if (disposed) return;
      if (reason === "stream-ended") streamEnded = true;
      if (checking) return;
      failures = 0;
      change("checking");
      void repair();
    },
    failed() {
      hasBaseline = false;
      revision++;
      cancel();
      change("stale");
    },
    dispose() {
      disposed = true;
      cancel();
    },
  };
}

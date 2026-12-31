import type { Catalog } from "@/features/connection/ConnectionProvider";
import type { Turn } from "./types";

// A quiet watch is normal after a snapshot. Before the first snapshot, or
// when only the catalog advanced, the same silence needs a bounded read.
const FIRST_SNAPSHOT_MS = 2_000;
const CATALOG_GRACE_MS = 900;
const RETRY_MS = [3_000, 9_000];

type Hint = { at: number; activity?: string; preview?: string };
export function conversationHint(catalog: Catalog, id: string | null): Hint | null {
  if (!id) return null;
  if (id.startsWith("mono:")) {
    const mono = catalog.monos.find((m) => m.id === id.slice(5));
    return mono ? { at: mono.lastActiveAt, activity: mono.status, preview: mono.lastMessage } : null;
  }
  const session = catalog.sessions.find((s) => s.id === id);
  return session ? { at: session.updatedAt, activity: session.waiting ?? (session.busy ? "working" : "idle") } : null;
}

function same(a: Hint | null, b: Hint | null) {
  return a?.at === b?.at && a?.activity === b?.activity && a?.preview === b?.preview;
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
  let revision = 0;
  let failures = 0;
  let confirmed = false;
  let catalogAdvanced = false;
  let disposed = false;
  let checking = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let state: SyncState = "checking";
  publish(state);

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
    confirmed = true;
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
    change("stale");
    if (result === "retry" && failures < RETRY_MS.length) schedule(RETRY_MS[failures++]);
  }
  schedule(FIRST_SNAPSHOT_MS);
  return {
    snapshot(turns: Turn[], busy: boolean | undefined) {
      revision++;
      const text = latestText(turns);
      const advanced = lastText !== null && text !== lastText;
      lastText = text;
      lastBusy = busy;
      // A Mono preview may be ahead when the watch opens. If the live
      // transcript then keeps moving while the catalog stands still, don't
      // restart a healthy stream just because the old preview hasn't caught up.
      if (state !== "current" && target?.preview && lastText !== target.preview.trim() &&
          !busy && (catalogAdvanced || !advanced)) {
        change("checking");
        schedule(CATALOG_GRACE_MS);
        return;
      }
      current();
    },
    catalog(next: Hint | null) {
      if (same(next, target)) return;
      target = next;
      if (!next) return;
      catalogAdvanced = true;
      revision++;
      failures = 0;
      // A matching preview and state were already streamed. A timestamp
      // alone (legacy sessions) is a hint, never proof of the message.
      if (confirmed && next.preview && lastText === next.preview.trim() &&
          next.activity === (lastBusy ? "working" : "idle")) {
        current();
        return;
      }
      change("checking");
      schedule(CATALOG_GRACE_MS);
    },
    retry() {
      if (disposed || checking) return;
      failures = 0;
      change("checking");
      void repair();
    },
    failed() {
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

import { AppState, type NativeEventSubscription } from "react-native";

export type PollingSnapshot<T> = {
  readonly data: T | null;
  readonly error: string | null;
  /** Obtained during this uninterrupted foreground subscription. */
  readonly current: boolean;
};

type Fetcher<T> = () => Promise<T>;

type Entry<T> = {
  data: T | null;
  error: string | null;
  snapshot: PollingSnapshot<T>;
  listeners: Set<() => void>;
  activeDrivers: Map<symbol, Fetcher<T>>;
  timer: ReturnType<typeof setTimeout> | null;
  inFlight: Promise<void> | null;
  pendingReload: boolean;
  pendingReloadFetcher: Fetcher<T> | null;
  generation: number;
};

const EMPTY_SNAPSHOT: PollingSnapshot<never> = Object.freeze({
  data: null,
  error: null,
  current: false,
});

export type SharedPollingStore<T> = {
  subscribe: (key: string, listener: () => void) => () => void;
  getSnapshot: (key: string) => PollingSnapshot<T>;
  activate: (key: string, fetcher: Fetcher<T>) => () => void;
  reload: (key: string, fetcher: Fetcher<T>) => void;
  reset: () => void;
};

/**
 * Reference-counted polling store keyed by working copy.
 * Guarantees at most one 10-second timer loop and one in-flight RPC per key,
 * fans out updates to every mounted subscriber (active or unfocused), and
 * keeps the last read cached so revisiting a screen renders it immediately.
 */
export function createSharedPollingStore<T>({
  intervalMs = 10_000,
  isEqual,
}: {
  intervalMs?: number;
  isEqual?: (before: T, next: T) => boolean;
} = {}): SharedPollingStore<T> {
  const entries = new Map<string, Entry<T>>();
  let totalActiveDrivers = 0;
  let appStateSub: NativeEventSubscription | null = null;

  const getOrCreate = (key: string): Entry<T> => {
    let entry = entries.get(key);
    if (!entry) {
      entry = {
        data: null,
        error: null,
        snapshot: EMPTY_SNAPSHOT as PollingSnapshot<T>,
        listeners: new Set(),
        activeDrivers: new Map(),
        timer: null,
        inFlight: null,
        pendingReload: false,
        pendingReloadFetcher: null,
        generation: 0,
      };
      entries.set(key, entry);
    }
    return entry;
  };

  const clearTimer = (entry: Entry<T>) => {
    if (entry.timer !== null) {
      clearTimeout(entry.timer);
      entry.timer = null;
    }
  };

  const notify = (entry: Entry<T>) => {
    for (const listener of entry.listeners) {
      listener();
    }
  };

  const updateSnapshot = (entry: Entry<T>, data: T | null, error: string | null, current = false) => {
    if (entry.data === data && entry.error === error && entry.snapshot.current === current) return;
    entry.data = data;
    entry.error = error;
    entry.snapshot =
      data === null && error === null
        ? (EMPTY_SNAPSHOT as PollingSnapshot<T>)
        : Object.freeze({ data, error, current });
    notify(entry);
  };

  const suspend = (entry: Entry<T>) => {
    entry.generation += 1;
    updateSnapshot(entry, entry.data, entry.error);
  };

  const firstActiveFetcher = (entry: Entry<T>): Fetcher<T> | undefined => {
    for (const fetcher of entry.activeDrivers.values()) {
      return fetcher;
    }
    return undefined;
  };

  const schedule = (entry: Entry<T>) => {
    clearTimer(entry);
    if (entry.activeDrivers.size === 0) return;
    entry.timer = setTimeout(() => {
      entry.timer = null;
      const fetcher = firstActiveFetcher(entry);
      if (fetcher) triggerPoll(entry, fetcher);
    }, intervalMs);
  };

  const runFetch = (entry: Entry<T>, fetcher: Fetcher<T>) => {
    clearTimer(entry);
    const generation = entry.generation;
    const task = (async () => {
      try {
        const value = await fetcher();
        if (generation !== entry.generation) return;
        const same = entry.data !== null && !!isEqual && isEqual(entry.data, value);
        const nextData = same ? entry.data : value;
        updateSnapshot(entry, nextData, null, entry.activeDrivers.size > 0);
      } catch (reason) {
        if (generation === entry.generation && (entry.listeners.size > 0 || entry.activeDrivers.size > 0)) {
          const message = reason instanceof Error ? reason.message : String(reason);
          updateSnapshot(entry, entry.data, message);
        }
      } finally {
        entry.inFlight = null;
        if (entry.pendingReload || generation !== entry.generation) {
          const nextFetcher = entry.pendingReloadFetcher ?? firstActiveFetcher(entry);
          entry.pendingReload = false;
          entry.pendingReloadFetcher = null;
          if (nextFetcher && AppState.currentState === "active") {
            runFetch(entry, nextFetcher);
          } else {
            schedule(entry);
          }
        } else {
          schedule(entry);
        }
      }
    })();
    entry.inFlight = task;
  };

  const triggerPoll = (entry: Entry<T>, fetcher: Fetcher<T>) => {
    if (entry.inFlight) return;
    if (AppState.currentState !== "active") {
      schedule(entry);
      return;
    }
    runFetch(entry, fetcher);
  };

  const ensureAppStateListener = () => {
    if (appStateSub || typeof AppState.addEventListener !== "function") return;
    appStateSub = AppState.addEventListener("change", (nextState) => {
      for (const entry of entries.values()) {
        const fetcher = firstActiveFetcher(entry);
        if (fetcher) {
          clearTimer(entry);
          if (nextState === "active") triggerPoll(entry, fetcher);
          else suspend(entry);
        }
      }
    });
  };

  const releaseAppStateListener = () => {
    if (totalActiveDrivers > 0 || !appStateSub) return;
    appStateSub.remove();
    appStateSub = null;
  };

  return {
    subscribe(key, listener) {
      const entry = getOrCreate(key);
      entry.listeners.add(listener);
      return () => {
        entry.listeners.delete(listener);
        if (entry.listeners.size === 0 && entry.activeDrivers.size === 0 && entry.error !== null) {
          entry.error = null;
          entry.snapshot =
            entry.data === null
              ? (EMPTY_SNAPSHOT as PollingSnapshot<T>)
              : Object.freeze({ data: entry.data, error: null, current: false });
        }
      };
    },

    getSnapshot(key) {
      return entries.get(key)?.snapshot ?? (EMPTY_SNAPSHOT as PollingSnapshot<T>);
    },

    activate(key, fetcher) {
      const entry = getOrCreate(key);
      const token = Symbol("driver");
      const wasIdle = entry.activeDrivers.size === 0;
      entry.activeDrivers.set(token, fetcher);
      totalActiveDrivers += 1;
      ensureAppStateListener();

      if (wasIdle) {
        triggerPoll(entry, fetcher);
      }

      return () => {
        if (!entry.activeDrivers.delete(token)) return;
        totalActiveDrivers = Math.max(0, totalActiveDrivers - 1);
        if (entry.activeDrivers.size === 0) {
          clearTimer(entry);
          suspend(entry);
          entry.pendingReload = false;
          entry.pendingReloadFetcher = null;
        }
        releaseAppStateListener();
      };
    },

    reload(key, fetcher) {
      const entry = getOrCreate(key);
      if (entry.inFlight) {
        entry.pendingReload = true;
        entry.pendingReloadFetcher = fetcher;
        return;
      }
      clearTimer(entry);
      if (AppState.currentState !== "active") {
        schedule(entry);
        return;
      }
      runFetch(entry, fetcher);
    },

    reset() {
      for (const entry of entries.values()) {
        clearTimer(entry);
        entry.listeners.clear();
        entry.activeDrivers.clear();
        entry.pendingReload = false;
        entry.pendingReloadFetcher = null;
      }
      entries.clear();
      totalActiveDrivers = 0;
      if (appStateSub) {
        appStateSub.remove();
        appStateSub = null;
      }
    },
  };
}

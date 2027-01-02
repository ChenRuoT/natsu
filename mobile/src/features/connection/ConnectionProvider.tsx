import {
  createContext,
  use,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { AppState, Platform } from "react-native";
import Constants from "expo-constants";
import Storage from "expo-sqlite/kv-store";
import { migrateModelDefaults } from "@/features/settings/modelStorage";
import { forgetCachedTurns } from "@/features/workspace/turnCache";
import type {
  ApprovalPrompt,
  ConversationProgress,
  FollowUp,
  Project,
  Mono,
  SessionSummary,
  Message,
  QuestionPrompt,
  UsageLimitState,
  Turn,
} from "@/features/workspace/types";
import {
  nativeCall,
  parseInvitation,
  request,
  type Address,
  type Pairing,
  type Desktop,
  type Identity,
} from "./nativeLink";
import { explainFailure } from "./diagnosis";
import { proveIdentity, storedIdentity } from "./identity";
import { abandonReceipts, resumeReceipts } from "./receipts";
import type { Invitation } from "./invitation";
import { errorText } from "./linkErrors";
import { t as tNow } from "@/i18n/i18n";
import { normalizeSelection, type MobileSelection } from "./selection";
import { forgetMonoCreation } from "@/features/workspace/monoCreation";

export type Catalog = {
  projects: Project[];
  monos: Mono[];
  sessions: SessionSummary[];
  addresses?: Desktop["addresses"];
  /** The desktop answers Mono profiles, editing, reset, delete and create;
   *  the older desktop app sends no such flag. */
  monoTools?: boolean;
  /** The desktop sends this phone push notifications once it registers;
   *  the older desktop app doesn't, and the phone posts its own. */
  push?: boolean;
  /** The desktop reads and saves a Mono's soul and memory for the phone. */
  monoFiles?: boolean;
};
const EMPTY: Catalog = { projects: [], monos: [], sessions: [] };
/** The active computer, as earlier versions kept their only pairing. */
const PAIRING = "natsu.mobile.pairing";
/** Every paired computer (desktops and hosts), and which one is active. */
const PAIRINGS = "natsu.mobile.pairings";
const ACTIVE = "natsu.mobile.activePairing";
const key = (fingerprint: string, kind: string) =>
  `natsu.mobile.${fingerprint}.${kind}`;
type ConnectionState = {
  restoring: boolean;
  /** The computer the app shows; one connection is active at a time. */
  pairing: Pairing | null;
  /** Every paired computer, the active one included. */
  pairings: Desktop[];
  /** Pairing another computer while one is paired: the connect screen is up. */
  adding: boolean;
  selection: MobileSelection | null;
  connected: boolean;
  working: boolean;
  error: string | null;
};
type ConnectionActions = {
  pair: (text: string) => Promise<void>;
  refresh: () => Promise<void>;
  confirmMono: (pairing: Pairing, monoId: string) => Promise<boolean>;
  currentPairing: (fingerprint: string) => Pairing | undefined;
  freshCatalog: (pairing: Pairing) => Promise<Catalog | undefined>;
  isCurrent: (pairing: Pairing) => boolean;
  select: (selection: MobileSelection) => Promise<void>;
  /** Forgets the active computer and switches to another paired one, if any. */
  disconnect: () => Promise<void>;
  switchTo: (fingerprint: string) => Promise<void>;
  forget: (fingerprint: string) => Promise<void>;
  setAdding: (adding: boolean) => void;
  command: <T>(method: string, params?: object, id?: string) => Promise<T>;
};
export type CatalogCapabilities = {
  monoTools: boolean;
  monoFiles: boolean;
  push: boolean;
};
type Connection = ConnectionState & ConnectionActions & { catalog: Catalog };
const ConnectionActionsContext = createContext<ConnectionActions | null>(null);
const ConnectionStateContext = createContext<ConnectionState | null>(null);
const CatalogCapabilitiesContext = createContext<CatalogCapabilities | null>(null);
const CatalogContext = createContext<Catalog | null>(null);

// Only the open status panel needs a new timestamp for an unchanged poll.
// A cached snapshot says nothing about a new connection's last success.
const synchronized = new WeakMap<Pairing, number>();
const syncListeners = new Set<() => void>();
function subscribeSync(listener: () => void) {
  syncListeners.add(listener);
  return () => { syncListeners.delete(listener); };
}
export function useCatalogSyncTime() {
  const { pairing } = useConnectionState();
  return useSyncExternalStore(subscribeSync, () => pairing ? synchronized.get(pairing) : undefined);
}
export function ConnectionProvider({ children }: { children: ReactNode }) {
  const [restoring, setRestoring] = useState(true);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [pairings, setPairings] = useState<Desktop[]>([]);
  const [adding, showAdding] = useState(false);
  const [pairError, setPairError] = useState<string | null>(null);
  const setAdding = useCallback((next: boolean) => {
    setPairError(null);
    showAdding(next);
  }, []);
  const saved = useRef<Desktop[]>([]);
  const identityRef = useRef<Identity | null>(null);
  const [catalog, setCatalog] = useState<Catalog>(EMPTY);
  // Undefined while reading this computer's choice. Null means the picker
  // really is needed. Never render the previous computer's selection here.
  const [selection, setSelection] = useState<MobileSelection | null | undefined>(null);
  const [connected, setConnected] = useState(false);
  const [working, setWorking] = useState(false);
  const [connectionError, setError] = useState<string | null>(null);
  // Polls from the current computer may finish while the user is pairing
  // another one. Show each error only on the screen where it can be fixed.
  const error = adding ? pairError : pairing ? connectionError : pairError ?? connectionError;
  const active = useRef<Pairing | null>(null);
  // Only the same pairing shares a poll. An old, unreachable computer can
  // take many seconds to time out while the new one is already available.
  const refreshing = useRef<{ pairing: Pairing; result: Promise<Catalog | undefined> } | null>(null);
  const isCurrent = useCallback((target: Pairing) => active.current === target, []);
  const currentPairing = useCallback((fingerprint: string) => {
    const value = active.current;
    return value?.desktop.fingerprint === fingerprint &&
      saved.current.some((entry) => entry.fingerprint === fingerprint) ? value : undefined;
  }, []);
  const writes = useRef(new Map<string, Promise<void>>());
  const retryCatalogSave = useRef(false);
  const lastCatalog = useRef<string | null>(null);
  const pairingNow = useRef(false);
  const generation = useRef(0);
  /** Shows `desktop`: its saved catalog and choice at once, then fresh ones. */
  const activate = useCallback(async (
    desktop: Desktop | undefined,
    restored?: { active: string | null; pairing: string | null },
  ) => {
    generation.current++;
    lastCatalog.current = null;
    retryCatalogSave.current = false;
    const identity = identityRef.current;
    if (!desktop || !identity) {
      active.current = null;
      setPairing(null);
      setConnected(false);
      setCatalog(EMPTY);
      setSelection(null);
      await Promise.all([Storage.removeItem(ACTIVE), Storage.removeItem(PAIRING)]);
      return;
    }
    const value = { desktop, identity };
    active.current = value;
    setPairing(value);
    setConnected(false);
    setError(null);
    setCatalog(EMPTY);
    setSelection(undefined);
    // A cached catalog may paint first but never after a successful poll.
    // Do not hold restoration or connecting to a different computer on it.
    void Storage.getItem(key(desktop.fingerprint, "catalog")).then((raw) => {
      if (!raw || active.current !== value || lastCatalog.current !== null) return;
      const cached = JSON.parse(raw) as Catalog;
      if (Array.isArray(cached?.projects) && Array.isArray(cached.monos) && Array.isArray(cached.sessions))
        setCatalog(cached);
    }).catch(() => {});
    // Loading the saved choice is independent of the compatibility writes.
    // A failed write must not turn a returning user into a first-time user.
    const loadSelection = async () => {
      let choice: MobileSelection | null = null;
      try {
        const raw = await Storage.getItem(key(desktop.fingerprint, "selection"));
        if (raw) choice = normalizeSelection(JSON.parse(raw));
      } finally {
        if (active.current === value) setSelection(choice);
      }
    };
    const serialized = JSON.stringify(desktop);
    await Promise.all([
      loadSelection(),
      restored?.active === desktop.fingerprint ? undefined : Storage.setItem(ACTIVE, desktop.fingerprint),
      restored?.pairing === serialized ? undefined : Storage.setItem(PAIRING, serialized),
    ]);
  }, []);
  /** Saves the list with `desktop` added or updated in place. */
  const savePairing = useCallback(async (desktop: Desktop) => {
    const list = saved.current.some((entry) => entry.fingerprint === desktop.fingerprint)
      ? saved.current.map((entry) => (entry.fingerprint === desktop.fingerprint ? desktop : entry))
      : [...saved.current, desktop];
    saved.current = list;
    setPairings(list);
    await Storage.setItem(PAIRINGS, JSON.stringify(list));
  }, []);
  useEffect(() => {
    let disposed = false;
    void (async () => {
      try {
        const [legacy, list, chosenActive, identity] = await Promise.all([
          Storage.getItem(PAIRING),
          Storage.getItem(PAIRINGS),
          Storage.getItem(ACTIVE),
          storedIdentity(),
        ]);
        if (disposed) return;
        // Earlier versions kept one pairing; it becomes the first of the list.
        const desktops: Desktop[] = list
          ? JSON.parse(list)
          : legacy
            ? [JSON.parse(legacy)]
            : [];
        migrateModelDefaults(desktops);
        if (!identity) return;
        if (!list && legacy) await Storage.setItem(PAIRINGS, JSON.stringify(desktops));
        const desktop =
          desktops.find((entry) => entry.fingerprint === chosenActive) ?? desktops[0];
        identityRef.current = identity;
        saved.current = desktops;
        void resumeReceipts(desktops.map((desktop) => ({ desktop, identity })));
        setPairings(desktops);
        if (disposed || !desktop) return;
        await activate(desktop, { active: chosenActive, pairing: legacy });
      } catch {
        if (!disposed)
          setError(tNow("workspace.connectionProvider.restoreFailed"));
      } finally {
        if (!disposed) setRestoring(false);
      }
    })();
    return () => {
      disposed = true;
    };
  }, [activate]);
  const fetchCatalog = useCallback(async (value: Pairing) => {
    const version = generation.current;
    try {
      const next = await request<Catalog>(value, "workspace.list");
      if (active.current !== value || version !== generation.current) return;
      if (
        !Array.isArray(next.projects) ||
        !Array.isArray(next.monos) ||
        !Array.isArray(next.sessions)
      )
        throw new Error(tNow("workspace.connectionProvider.invalidWorkspace"));
      if (
        next.addresses?.length &&
        !sameAddresses(value.desktop.addresses, next.addresses)
      ) {
        const previous = value.desktop.addresses;
        value.desktop.addresses = next.addresses;
        try {
          // The list first: it must learn the addresses even when the user
          // switches computers meanwhile, as later polls see no change.
          await savePairing(value.desktop);
          if (active.current !== value || version !== generation.current) return;
          await Storage.setItem(PAIRING, JSON.stringify(value.desktop));
        } catch (reason) {
          // Not saved, so the next poll has to see the change again.
          value.desktop.addresses = previous;
          throw reason;
        }
        if (active.current !== value || version !== generation.current) return;
      }
      // The poll repeats every few seconds; only a changed workspace is saved
      // and re-rendered.
      const { addresses: _, ...workspace } = next;
      const serialized = JSON.stringify(workspace);
      const changed = serialized !== lastCatalog.current;
      if (changed) {
        lastCatalog.current = serialized;
        setCatalog((previous) => withUnchanged(previous, next));
      }
      if (changed || retryCatalogSave.current) {
        // Display first. Serialize writes per computer so an older one cannot
        // finish last, and drop queued snapshots that have already changed.
        retryCatalogSave.current = false;
        const fingerprint = value.desktop.fingerprint;
        const prior = writes.current.get(fingerprint) ?? Promise.resolve();
        const write = prior.then(async () => {
          if (active.current !== value || lastCatalog.current !== serialized) return;
          await Storage.setItem(key(fingerprint, "catalog"), serialized);
        }).catch(() => {
          if (active.current === value && lastCatalog.current === serialized)
            retryCatalogSave.current = true;
        }).finally(() => {
          if (writes.current.get(fingerprint) === write) writes.current.delete(fingerprint);
        });
        writes.current.set(fingerprint, write);
      }
      synchronized.set(value, Date.now());
      syncListeners.forEach((notify) => notify());
      setConnected(true);
      setError(null);
      return next;
    } catch (reason) {
      if (active.current === value) {
        setConnected(false);
        setError(explainFailure(reason, value.desktop));
      }
    }
  }, [savePairing]);
  const pollCatalog = useCallback((value: Pairing) => {
    const result = fetchCatalog(value).finally(() => {
      if (refreshing.current?.result === result) refreshing.current = null;
    });
    refreshing.current = { pairing: value, result };
    return result;
  }, [fetchCatalog]);
  const refresh = useCallback(async () => {
    const value = active.current;
    if (value && refreshing.current?.pairing !== value) await pollCatalog(value);
  }, [pollCatalog]);
  // A poll started before creation or a notification tap cannot confirm it.
  const freshCatalog = useCallback(async (target: Pairing) => {
    if (refreshing.current?.pairing === target) await refreshing.current.result;
    if (active.current !== target) return;
    // Other callers waiting on the same poll may already have started
    // the next one. It is fresh for all of us.
    const next = await (refreshing.current?.pairing === target
      ? refreshing.current.result : pollCatalog(target));
    if (active.current === target) return next;
  }, [pollCatalog]);
  const confirmMono = useCallback(async (target: Pairing, monoId: string) => {
    const next = await freshCatalog(target);
    return active.current === target && !!next?.monos.some((mono) => mono.id === monoId);
  }, [freshCatalog]);
  useEffect(() => {
    if (!pairing) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      if (AppState.currentState === "active") await refresh();
      if (!disposed) timer = setTimeout(() => void poll(), 5000);
    };
    void poll();
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "active") void refresh();
    });
    return () => {
      disposed = true;
      clearTimeout(timer);
      subscription.remove();
    };
  }, [pairing, refresh]);
  const pair = useCallback(async (text: string) => {
    if (pairingNow.current) return;
    pairingNow.current = true;
    setWorking(true);
    setPairError(null);
    if (!active.current) setError(null);
    let invited: Invitation | undefined;
    try {
      const invitation = parseInvitation(text);
      invited = invitation;
      const fingerprint = await nativeCall<string>({
        operation: "fingerprint",
        identity: invitation.identity,
      });
      const { identity, proof } = await proveIdentity(fingerprint);
      const desktop = await nativeCall<Desktop>({
        operation: "exchange",
        identity: invitation.identity,
        pin: invitation.fingerprint,
        addresses: invitation.addresses,
        request: {
          version: 1,
          id: "enroll",
          method: "device.enroll",
          params: {
            certificate: identity.certificate,
            proof,
            name: deviceName(),
          },
        },
      });
      identityRef.current = identity;
      await savePairing(desktop);
      await activate(desktop);
      setAdding(false);
      await refresh();
    } catch (reason) {
      setPairError(invited ? explainFailure(reason, invited, true) : errorText(reason));
    } finally {
      pairingNow.current = false;
      setWorking(false);
    }
  }, [activate, refresh, savePairing, setAdding]);
  const select = useCallback(async (value: MobileSelection) => {
    const pairing = active.current;
    if (!pairing) return;
    await Storage.setItem(
      key(pairing.desktop.fingerprint, "selection"),
      JSON.stringify(value),
    );
    if (active.current === pairing) setSelection((previous) => {
      if (!previous) return value;
      const projectIds = sameIds(previous.projectIds, value.projectIds);
      const monoIds = sameIds(previous.monoIds, value.monoIds);
      return projectIds === previous.projectIds && monoIds === previous.monoIds
        ? previous : { projectIds, monoIds };
    });
  }, []);
  const switchTo = useCallback(
    async (fingerprint: string) => {
      const desktop = saved.current.find((entry) => entry.fingerprint === fingerprint);
      if (!desktop || active.current?.desktop.fingerprint === fingerprint) return;
      await activate(desktop);
      await refresh();
    },
    [activate, refresh],
  );
  /** Unpairs one computer. The active one gives way to the next paired one. */
  const forget = useCallback(
    async (fingerprint: string) => {
      const desktop = saved.current.find((entry) => entry.fingerprint === fingerprint);
      const identity = identityRef.current;
      if (!desktop) return;
      abandonReceipts(fingerprint);
      forgetMonoCreation(fingerprint);
      const list = saved.current.filter((entry) => entry.fingerprint !== fingerprint);
      saved.current = list;
      setPairings(list);
      await Storage.setItem(PAIRINGS, JSON.stringify(list));
      if (identity) void request({ desktop, identity }, "device.leave").catch(() => {});
      // Detach the old watch and invalidate its in-flight catalog poll before
      // removing cached data, even when storage is slow or cleanup fails.
      const switching = active.current?.desktop.fingerprint === fingerprint;
      if (switching) setError(null);
      await Promise.all([
        switching ? activate(list[0]) : undefined,
        Promise.resolve(writes.current.get(fingerprint)).then(() => Storage.removeItem(key(fingerprint, "catalog"))),
        forgetCachedTurns(fingerprint),
      ]);
      if (switching && list[0]) await refresh();
      // Keep this installation's identity, so a new invitation can recover cleanly.
    },
    [activate, refresh],
  );
  const disconnect = useCallback(async () => {
    const value = active.current;
    if (value) await forget(value.desktop.fingerprint);
  }, [forget]);
  const command = useCallback(
    async <T,>(
      method: string,
      params: object = {},
      id?: string,
    ): Promise<T> => {
      const value = active.current;
      if (!value) throw new Error(tNow("workspace.connectionProvider.connectFirst"));
      return request<T>(value, method, params, id);
    },
    [],
  );
  const actions = useMemo<ConnectionActions>(
    () => ({
      pair,
      refresh,
      confirmMono,
      currentPairing,
      freshCatalog,
      isCurrent,
      select,
      disconnect,
      switchTo,
      forget,
      setAdding,
      command,
    }),
    [pair, refresh, confirmMono, currentPairing, freshCatalog, isCurrent, select, disconnect, switchTo, forget, setAdding, command],
  );
  const state = useMemo<ConnectionState>(
    () => ({
      restoring: restoring || selection === undefined,
      pairing,
      pairings,
      adding,
      selection: selection ?? null,
      connected,
      working,
      error,
    }),
    [restoring, pairing, pairings, adding, selection, connected, working, error],
  );
  const monoTools = catalog.monoTools === true;
  const monoFiles = catalog.monoFiles === true;
  const push = catalog.push === true;
  const capabilities = useMemo<CatalogCapabilities>(
    () => ({ monoTools, monoFiles, push }),
    [monoTools, monoFiles, push],
  );
  return (
    <ConnectionActionsContext value={actions}>
      <ConnectionStateContext value={state}>
        <CatalogCapabilitiesContext value={capabilities}>
          <CatalogContext value={catalog}>{children}</CatalogContext>
        </CatalogCapabilitiesContext>
      </ConnectionStateContext>
    </ConnectionActionsContext>
  );
}
/**
 * The new catalog, keeping the projects, monos and sessions that did not
 * change as they were, so rows memoized on them skip re-rendering.
 */
function withUnchanged(previous: Catalog, next: Catalog): Catalog {
  return {
    ...next,
    projects: sameItems(previous.projects, next.projects),
    monos: sameItems(previous.monos, next.monos),
    sessions: sameItems(previous.sessions, next.sessions),
  };
}
function sameIds(previous: string[], next: string[]) {
  return previous.length === next.length && previous.every((id, i) => id === next[i])
    ? previous : next;
}
function sameAddresses(previous: Address[], next: Address[]): boolean {
  return (
    previous.length === next.length &&
    previous.every(
      (address, index) =>
        address.host === next[index].host && address.port === next[index].port,
    )
  );
}
function sameItems<T extends { id: string }>(previous: T[], next: T[]): T[] {
  const known = new Map(previous.map((item) => [item.id, item]));
  const merged = next.map((item) => {
    const before = known.get(item.id);
    return before && JSON.stringify(before) === JSON.stringify(item) ? before : item;
  });
  return merged.length === previous.length && merged.every((item, i) => item === previous[i])
    ? previous
    : merged;
}
export function useConnectionActions() {
  const value = use(ConnectionActionsContext);
  if (!value) throw new Error("ConnectionProvider is missing");
  return value;
}
export function useConnectionState() {
  const value = use(ConnectionStateContext);
  if (!value) throw new Error("ConnectionProvider is missing");
  return value;
}
export function useCatalogCapabilities() {
  const value = use(CatalogCapabilitiesContext);
  if (!value) throw new Error("ConnectionProvider is missing");
  return value;
}
export function useCatalog() {
  const value = use(CatalogContext);
  if (!value) throw new Error("ConnectionProvider is missing");
  return value;
}
export function useConnection(): Connection {
  const state = useConnectionState();
  const actions = useConnectionActions();
  const catalog = useCatalog();
  return useMemo(() => ({ ...state, ...actions, catalog }), [state, actions, catalog]);
}
export type Conversation = ConversationProgress & {
  id: string;
  messages: Message[];
  older?: boolean;
  /** Missing from desktops that predate turn-shaped transcripts. */
  turns?: Turn[];
  busy: boolean;
  /** What the agent waits on the user to answer; absent from an older desktop. */
  question?: QuestionPrompt | null;
  /** Every request waiting to be allowed; absent from a computer that can't
   *  take the decision from the phone. */
  approvals?: ApprovalPrompt[];
  /** The turn at work, or null for none; absent from an older computer. */
  runId?: string | null;
  followUp?: FollowUp | null;
  usageLimit?: UsageLimitState | null;
};

/** What the desktop lists this phone as, e.g. "Nick's iPhone". */
function deviceName() {
  return (
    Constants.deviceName?.trim() || (Platform.OS === "ios" ? "iPhone" : "Phone")
  );
}

/** Whether the desktop can show and change a Mono's profile, reset or delete
 *  it, and make new ones; where it can't, the phone leaves them out. */
export function useMonoTools() {
  return useCatalogCapabilities().monoTools;
}

/** Whether the desktop lets the phone edit a Mono's soul and memory. */
export function useMonoFiles() {
  return useCatalogCapabilities().monoFiles;
}

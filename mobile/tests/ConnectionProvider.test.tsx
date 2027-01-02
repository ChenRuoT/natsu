import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  ConnectionProvider,
  useCatalog,
  useCatalogSyncTime,
  useConnection,
  useConnectionActions,
  useConnectionState,
  useMonoFiles,
  useMonoTools,
  type Catalog,
} from "@/features/connection/ConnectionProvider";
import type { Address, Desktop, Identity } from "@/features/connection/nativeLink";

import {
  WorkspaceProvider,
  useWorkspaceActions,
  useWorkspaceMonos,
  useWorkspaceProjects,
  useWorkspaceSessions,
} from "@/features/workspace/WorkspaceProvider";

vi.mock("@/features/sessions/attachments", () => ({ toWire: vi.fn() }));

const PAIRING_KEY = "natsu.mobile.pairing";
const PAIRINGS_KEY = "natsu.mobile.pairings";
const ACTIVE_KEY = "natsu.mobile.activePairing";

const mocks = vi.hoisted(() => {
  const storage = new Map<string, string>();
  const setItem = vi.fn(async (key: string, value: string) => {
    storage.set(key, value);
  });
  const getItem = vi.fn(async (key: string) => storage.get(key) ?? null);
  const removeItem = vi.fn(async (key: string) => {
    storage.delete(key);
  });
  return {
    storage,
    setItem,
    getItem,
    removeItem,
    request: vi.fn(),
    nativeCall: vi.fn(),
    parseInvitation: vi.fn(),
    storedIdentity: vi.fn(),
    proveIdentity: vi.fn(),
    resumeReceipts: vi.fn(),
    abandonReceipts: vi.fn(),
  };
});

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: () => ({ remove() {} }),
  },
  Platform: { OS: "ios" },
}));

vi.mock("expo-constants", () => ({
  default: { deviceName: "Test iPhone" },
}));

vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItem: mocks.getItem,
    setItem: mocks.setItem,
    removeItem: mocks.removeItem,
    getAllKeys: async () => [...mocks.storage.keys()],
  },
}));

vi.mock("@/features/connection/nativeLink", () => ({
  hasNativeTranscript: false,
  nativeCall: mocks.nativeCall,
  parseInvitation: mocks.parseInvitation,
  request: mocks.request,
}));

vi.mock("@/features/connection/identity", () => ({
  storedIdentity: mocks.storedIdentity,
  proveIdentity: mocks.proveIdentity,
}));

vi.mock("@/features/connection/receipts", () => ({
  resumeReceipts: mocks.resumeReceipts,
  abandonReceipts: mocks.abandonReceipts,
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const IDENTITY: Identity = { certificate: "cert-1", privateKey: "key-1" };

function makeDesktop(
  fingerprint: string,
  addresses: Address[],
  name = "Desktop",
): Desktop {
  return {
    name,
    fingerprint,
    addresses,
    deviceId: `device-${fingerprint}`,
  };
}

function makeCatalog(addresses?: Address[]): Catalog {
  return {
    projects: [
      {
        id: "p1",
        name: "Natsu",
        path: "/repo",
        machine: "Desktop",
        branch: "main",
        color: "#6b9bd2",
        additions: 0,
        deletions: 0,
      },
    ],
    monos: [],
    sessions: [],
    ...(addresses !== undefined ? { addresses } : {}),
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("ConnectionProvider polling address updates", () => {
  let root: ReturnType<typeof createRoot>;
  let connection!: ReturnType<typeof useConnection>;
  let consumerRenders = 0;
  let synced: number | undefined;
  function Status() {
    synced = useCatalogSyncTime();
    return null;
  }

  function Consumer() {
    connection = useConnection();
    consumerRenders++;
    return null;
  }

  async function mountProvider(desktops: Desktop[], activeFingerprint = desktops[0].fingerprint) {
    mocks.storage.set(PAIRINGS_KEY, JSON.stringify(desktops));
    mocks.storage.set(ACTIVE_KEY, activeFingerprint);
    mocks.storage.set(
      PAIRING_KEY,
      JSON.stringify(desktops.find((d) => d.fingerprint === activeFingerprint) ?? desktops[0]),
    );

    await act(async () => {
      root.render(
        <ConnectionProvider>
          <Consumer />
          <Status />
        </ConnectionProvider>,
      );
      await Promise.resolve();
    });
    // Flush restore + initial poll microtasks.
    for (let i = 0; i < 6; i++) {
      await act(async () => {
        await Promise.resolve();
      });
    }
  }

  beforeEach(() => {
    vi.clearAllMocks();
    vi.useFakeTimers();
    mocks.storage.clear();
    mocks.setItem.mockImplementation(async (key: string, value: string) => {
      mocks.storage.set(key, value);
    });
    mocks.getItem.mockImplementation(async (key: string) => mocks.storage.get(key) ?? null);
    mocks.removeItem.mockImplementation(async (key: string) => {
      mocks.storage.delete(key);
    });
    mocks.storedIdentity.mockResolvedValue(IDENTITY);
    consumerRenders = 0;
    root = createRoot(document.createElement("div"));
  });

  afterEach(() => {
    act(() => root.unmount());
    vi.useRealTimers();
  });

  it("requires a fresh catalog with the new Mono and refuses a previous computer", async () => {
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", []), makeDesktop("b", [])]);
    const pairing = connection.pairing!;
    await act(async () => {
      expect(await connection.confirmMono(pairing, "m")).toBe(false);
    });
    mocks.request.mockRejectedValueOnce(new Error("offline"));
    await act(async () => {
      expect(await connection.confirmMono(pairing, "m")).toBe(false);
    });
    let release!: (list: Catalog) => void;
    mocks.request.mockReturnValueOnce(new Promise<Catalog>((done) => { release = done; }))
      .mockResolvedValueOnce({ ...makeCatalog(), monos: [{ id: "m" }] });
    await act(async () => {
      const older = connection.refresh();
      const created = connection.confirmMono(pairing, "m");
      release(makeCatalog());
      await older;
      expect(await created).toBe(true);
    });
    await act(async () => connection.switchTo("b"));
    expect(await connection.confirmMono(pairing, "m")).toBe(false);
  });

  it("shares the follow-up poll across fresh reads queued behind the same request", async () => {
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", [])]);
    mocks.request.mockClear();
    const pending = deferred<Catalog>();
    mocks.request.mockReturnValueOnce(pending.promise);
    const target = connection.pairing!;
    await act(async () => {
      const poll = connection.refresh();
      const first = connection.freshCatalog(target);
      const second = connection.freshCatalog(target);
      pending.resolve(makeCatalog());
      await Promise.all([poll, first, second]);
    });
    expect(mocks.request).toHaveBeenCalledTimes(2);
  });

  it("keeps a second pairing error separate from successful and failed active polls", async () => {
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", [])]);
    act(() => connection.setAdding(true));
    mocks.parseInvitation.mockImplementationOnce(() => { throw new Error("Invalid pairing code"); });
    await act(async () => connection.pair("invalid"));
    expect(connection.error).toBe("Invalid pairing code");
    await act(async () => connection.refresh());
    expect(connection.error).toBe("Invalid pairing code");
    mocks.request.mockRejectedValueOnce(new Error("Old desktop went away"));
    await act(async () => connection.refresh());
    expect(connection.error).toBe("Invalid pairing code");
    act(() => connection.setAdding(false));
    expect(connection.error).toBeTruthy();
    expect(connection.error).not.toBe("Invalid pairing code");
    act(() => connection.setAdding(true));
    expect(connection.error).toBeNull();
    expect(connection.pairing?.desktop.fingerprint).toBe("a");
    expect(mocks.nativeCall).not.toHaveBeenCalled();
  });

  it("can switch and refresh immediately while a previous pairing is still waiting", async () => {
    const a = makeDesktop("a", []);
    const b = makeDesktop("b", []);
    const blocked = deferred<Catalog>();
    const fromB = { ...makeCatalog(), projects: [{ ...makeCatalog().projects[0], name: "Computer B" }] };
    mocks.request.mockImplementation((pairing: { desktop: Desktop }) =>
      pairing.desktop.fingerprint === "a" ? blocked.promise : Promise.resolve(fromB));
    await mountProvider([a, b]);
    await act(async () => connection.switchTo("b"));
    expect(connection.connected).toBe(true);
    expect(connection.catalog.projects[0].name).toBe("Computer B");
    await act(async () => { blocked.resolve(makeCatalog()); });
    expect(connection.catalog.projects[0].name).toBe("Computer B");
  });

  it("restores a saved selection without rewriting an unchanged pairing on cold start", async () => {
    const selected = { projectIds: ["p1"], monoIds: ["m"] };
    mocks.storage.set("natsu.mobile.a.selection", JSON.stringify(selected));
    mocks.request.mockResolvedValue(makeCatalog());
    mocks.setItem.mockImplementation(async (key, value) => {
      if (key === PAIRING_KEY || key === ACTIVE_KEY) throw new Error("disk full");
      mocks.storage.set(key, value);
    });
    await mountProvider([makeDesktop("a", [])]);
    expect(connection.selection).toEqual(selected);
    expect(connection.restoring).toBe(false);
    const keys = mocks.setItem.mock.calls.map(([key]) => key);
    expect(keys).not.toContain(ACTIVE_KEY);
    expect(keys).not.toContain(PAIRING_KEY);
  });

  it("does not show first-run setup while waiting for a switched computer's choice", async () => {
    const b = deferred<string | null>();
    const selected = { projectIds: ["b-project"], monoIds: [] };
    mocks.getItem.mockImplementation(async (key) =>
      key === "natsu.mobile.b.selection" ? b.promise : mocks.storage.get(key) ?? null);
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", []), makeDesktop("b", [])]);
    let changed!: Promise<void>;
    await act(async () => { changed = connection.switchTo("b"); });
    expect(connection.pairing?.desktop.fingerprint).toBe("b");
    expect(connection.restoring).toBe(true);
    await act(async () => { b.resolve(JSON.stringify(selected)); await changed; });
    expect(connection.restoring).toBe(false);
    expect(connection.selection).toEqual(selected);
  });

  it("keeps a switched computer's choice even when recording the active computer fails", async () => {
    const selected = { projectIds: ["b-project"], monoIds: [] };
    mocks.storage.set("natsu.mobile.b.selection", JSON.stringify(selected));
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", []), makeDesktop("b", [])]);
    mocks.setItem.mockImplementation(async (key, value) => {
      if (key === ACTIVE_KEY) throw new Error("disk full");
      mocks.storage.set(key, value);
    });
    await act(async () => { await expect(connection.switchTo("b")).rejects.toThrow("disk full"); });
    expect(connection.selection).toEqual(selected);
    expect(connection.restoring).toBe(false);
  });

  it("ignores a delayed choice from a previous computer while preserving actual first-run setup", async () => {
    const b = deferred<string | null>();
    mocks.getItem.mockImplementation(async (key) =>
      key === "natsu.mobile.b.selection" ? b.promise : mocks.storage.get(key) ?? null);
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider(["a", "b", "c"].map((id) => makeDesktop(id, [])));
    let changed!: Promise<void>;
    await act(async () => { changed = connection.switchTo("b"); });
    await act(async () => connection.switchTo("c"));
    await act(async () => { b.resolve(JSON.stringify({ projectIds: ["b"], monoIds: [] })); await changed; });
    expect(connection.pairing?.desktop.fingerprint).toBe("c");
    expect(connection.restoring).toBe(false);
    expect(connection.selection).toBeNull();
  });

  it("a late catalog cache cannot hold restoration or overwrite a fresh snapshot", async () => {
    const slow = deferred<string | null>();
    mocks.getItem.mockImplementation(async (key) =>
      key.endsWith(".catalog") ? slow.promise : mocks.storage.get(key) ?? null);
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", [])]);
    expect(connection.restoring).toBe(false);
    expect(connection.catalog.projects[0].name).toBe("Natsu");
    await act(async () => { slow.resolve(JSON.stringify({ ...makeCatalog(), projects: [] })); });
    expect(connection.catalog.projects[0].name).toBe("Natsu");
  });

  it("keeps polling and showing changes while the catalog writer is blocked, then forgets the final write", async () => {
    const gate = deferred<void>();
    const cache = "natsu.mobile.a.catalog";
    mocks.setItem.mockImplementation(async (key, value) => {
      if (key === cache) await gate.promise;
      mocks.storage.set(key, value);
    });
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("a", [])]);
    expect(connection.connected).toBe(true);
    expect(connection.catalog.projects).toHaveLength(1);
    mocks.request.mockResolvedValue({ ...makeCatalog(), projects: [] });
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(connection.catalog.projects).toEqual([]);
    await act(async () => {
      const forgetting = connection.forget("a");
      await Promise.resolve();
      gate.resolve();
      await forgetting;
    });
    expect(mocks.storage.has(cache)).toBe(false);
    expect(connection.pairing).toBeNull();
  });

  it("treats catalog storage as optional and retries a failed save without another render", async () => {
    let failures = 0;
    mocks.setItem.mockImplementation(async (key, value) => {
      if (key.endsWith(".catalog") && failures++ === 0) throw new Error("disk full");
      mocks.storage.set(key, value);
    });
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("disk", [])]);
    expect(connection.connected).toBe(true);
    expect(connection.error).toBeNull();
    const before = consumerRenders;
    await act(async () => { await vi.advanceTimersByTimeAsync(5_100); });
    expect(consumerRenders).toBe(before);
    expect(mocks.storage.has("natsu.mobile.disk.catalog")).toBe(true);
  });

  it("clears forgotten transcript pages, including orphans, without touching other pairings", async () => {
    mocks.request.mockResolvedValue(makeCatalog());
    await mountProvider([makeDesktop("fp", [])]);
    mocks.storage.set("natsu.mobile.fp.turns", "[]");
    mocks.storage.set("natsu.mobile.fp.turns.old", "stale");
    mocks.storage.set("natsu.mobile.fp-2.turns.old", "other");
    await act(async () => connection.forget("fp"));
    expect(mocks.storage.has("natsu.mobile.fp.turns")).toBe(false);
    expect(mocks.storage.has("natsu.mobile.fp.turns.old")).toBe(false);
    expect(mocks.storage.get("natsu.mobile.fp-2.turns.old")).toBe("other");
  });

  it("performs zero SQLite writes and zero extra consumer renders on unchanged idle polls", async () => {
    const addresses: Address[] = [
      { host: "192.168.1.10", port: 38416 },
      { host: "100.64.0.2", port: 38416 },
    ];
    const desktop = makeDesktop("fp-1", addresses);
    mocks.request.mockImplementation(async () =>
      makeCatalog([
        { host: "192.168.1.10", port: 38416 },
        { host: "100.64.0.2", port: 38416 },
      ]),
    );

    await mountProvider([desktop]);
    expect(connection.connected).toBe(true);
    expect(mocks.request).toHaveBeenCalledTimes(1);

    mocks.setItem.mockClear();
    const rendersBeforeIdlePolls = consumerRenders;
    const start = synced!;
    expect(start).toBe(Date.now());
    const pairingBefore = connection.pairing;
    const pairingsBefore = connection.pairings;

    // Run 3 consecutive 5-second idle polls with identical addresses and catalog.
    for (let poll = 0; poll < 3; poll++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
    }

    expect(mocks.request).toHaveBeenCalledTimes(4);
    expect(mocks.setItem).toHaveBeenCalledTimes(0);
    expect(consumerRenders - rendersBeforeIdlePolls).toBe(0);
    expect(synced).toBe(start + 15_000);
    expect(connection.pairing).toBe(pairingBefore);
    expect(connection.pairings).toBe(pairingsBefore);
  });

  it.each<{
    label: string;
    initial: Address[];
    next: Address[];
  }>([
    {
      label: "adding an address",
      initial: [{ host: "192.168.1.10", port: 38416 }],
      next: [
        { host: "192.168.1.10", port: 38416 },
        { host: "100.64.0.2", port: 38416 },
      ],
    },
    {
      label: "removing an address",
      initial: [
        { host: "192.168.1.10", port: 38416 },
        { host: "100.64.0.2", port: 38416 },
      ],
      next: [{ host: "192.168.1.10", port: 38416 }],
    },
    {
      label: "changing host",
      initial: [{ host: "192.168.1.10", port: 38416 }],
      next: [{ host: "192.168.1.20", port: 38416 }],
    },
    {
      label: "changing port",
      initial: [{ host: "192.168.1.10", port: 38416 }],
      next: [{ host: "192.168.1.10", port: 39000 }],
    },
    {
      label: "reordering addresses",
      initial: [
        { host: "192.168.1.10", port: 38416 },
        { host: "100.64.0.2", port: 38416 },
      ],
      next: [
        { host: "100.64.0.2", port: 38416 },
        { host: "192.168.1.10", port: 38416 },
      ],
    },
  ])("updates desktop addresses, storage, and pairings state when $label", async ({ initial, next }) => {
    const desktop = makeDesktop("fp-1", initial);
    let currentAddresses = initial;
    mocks.request.mockImplementation(async () => makeCatalog(currentAddresses));

    await mountProvider([desktop]);
    const pairingBefore = connection.pairing;
    mocks.setItem.mockClear();

    currentAddresses = next;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });

    // Pairing object reference stays stable so the polling effect does not restart,
    // while desktop.addresses, PAIRING, PAIRINGS, and pairings state all update.
    expect(connection.pairing).toBe(pairingBefore);
    expect(connection.pairing?.desktop.addresses).toEqual(next);
    expect(connection.pairings[0].addresses).toEqual(next);

    const writtenKeys = mocks.setItem.mock.calls.map(([k]) => k);
    expect(writtenKeys).toEqual([PAIRINGS_KEY, PAIRING_KEY]);
    expect(JSON.parse(mocks.storage.get(PAIRING_KEY)!).addresses).toEqual(next);
    expect(JSON.parse(mocks.storage.get(PAIRINGS_KEY)!)[0].addresses).toEqual(next);
  });

  it("treats missing or empty addresses as a no-op without wiping stored endpoints", async () => {
    const initial: Address[] = [{ host: "192.168.1.10", port: 38416 }];
    const desktop = makeDesktop("fp-1", initial);
    let returnedAddresses: Address[] | undefined = initial;
    mocks.request.mockImplementation(async () => makeCatalog(returnedAddresses));

    await mountProvider([desktop]);
    mocks.setItem.mockClear();
    const rendersBefore = consumerRenders;

    returnedAddresses = [];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });

    returnedAddresses = undefined;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });

    expect(mocks.setItem).toHaveBeenCalledTimes(0);
    expect(consumerRenders - rendersBefore).toBe(0);
    expect(connection.pairing?.desktop.addresses).toEqual(initial);
    expect(connection.pairings[0].addresses).toEqual(initial);
  });

  it("saves the list but not PAIRING if the active desktop switches while the list is being written", async () => {
    const desktopA = makeDesktop("fp-a", [{ host: "10.0.0.1", port: 38416 }], "Desktop A");
    const desktopB = makeDesktop("fp-b", [{ host: "10.0.0.2", port: 38416 }], "Desktop B");
    let desktopAAddresses: Address[] = desktopA.addresses;

    mocks.request.mockImplementation(async (pairing: { desktop: Desktop }) => {
      if (pairing.desktop.fingerprint === "fp-a") {
        return makeCatalog(desktopAAddresses);
      }
      return makeCatalog(desktopB.addresses);
    });

    await mountProvider([desktopA, desktopB], "fp-a");
    mocks.setItem.mockClear();

    const pendingListWrite = deferred<void>();
    let intercepted = false;
    mocks.setItem.mockImplementation(async (key: string, value: string) => {
      if (!intercepted && key === PAIRINGS_KEY) {
        intercepted = true;
        await pendingListWrite.promise;
        mocks.storage.set(key, value);
        return;
      }
      mocks.storage.set(key, value);
    });

    desktopAAddresses = [{ host: "10.0.0.99", port: 38416 }];
    const refreshPromise = connection.refresh();
    // Allow request() to resolve and hit Storage.setItem(PAIRINGS, ...).
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(intercepted).toBe(true);

    // Switch to Desktop B while Desktop A's list write is still pending.
    await act(async () => {
      await connection.switchTo("fp-b");
    });
    expect(connection.pairing?.desktop.fingerprint).toBe("fp-b");

    // Resolve the list write from Desktop A's refresh.
    await act(async () => {
      pendingListWrite.resolve();
      await refreshPromise;
    });

    expect(JSON.parse(mocks.storage.get(PAIRINGS_KEY)!)[0].addresses).toEqual(desktopAAddresses);
    expect(JSON.parse(mocks.storage.get(PAIRING_KEY)!).fingerprint).toBe("fp-b");
    expect(connection.pairing?.desktop.fingerprint).toBe("fp-b");
  });

  it.each([PAIRINGS_KEY, PAIRING_KEY])("retries on the next poll when writing %s fails", async (failing) => {
    const initial: Address[] = [{ host: "10.0.0.1", port: 38416 }];
    const next: Address[] = [{ host: "10.0.0.99", port: 38416 }];
    let returned = initial;
    mocks.request.mockImplementation(async () => makeCatalog(returned));
    await mountProvider([makeDesktop("fp-1", initial)]);

    let failed = false;
    mocks.setItem.mockImplementation(async (key: string, value: string) => {
      if (!failed && key === failing) {
        failed = true;
        throw new Error("disk full");
      }
      mocks.storage.set(key, value);
    });
    returned = next;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(failed).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });

    expect(connection.connected).toBe(true);
    expect(JSON.parse(mocks.storage.get(PAIRING_KEY)!).addresses).toEqual(next);
    expect(JSON.parse(mocks.storage.get(PAIRINGS_KEY)!)[0].addresses).toEqual(next);
  });

  it("does not re-render non-catalog subscribers when a poll updates only a session", async () => {
    const baseSession = {
      id: "s1",
      projectId: "p1",
      title: "Build",
      harness: "codex" as const,
      model: "test",
      branch: "main",
      busy: false,
      updatedAt: 100,
    };
    let session = baseSession;
    let monoName = "Momo";
    mocks.request.mockImplementation(async () => ({
      ...makeCatalog(),
      monoTools: true,
      monoFiles: true,
      sessions: [session],
      monos: [{ id: "m", name: monoName }],
    }));

    const counts = {
      actions: 0, state: 0, monoTools: 0, monoFiles: 0, catalog: 0,
      workspaceActions: 0, projects: 0, monos: 0, sessions: 0,
    };
    let actions!: ReturnType<typeof useWorkspaceActions>;
    let rows!: Catalog["sessions"];
    let roster!: Catalog["monos"];
    function WorkspaceActionsProbe() {
      actions = useWorkspaceActions();
      counts.workspaceActions++;
      return null;
    }
    function ProjectsProbe() {
      useWorkspaceProjects();
      counts.projects++;
      return null;
    }
    function MonosProbe() {
      roster = useWorkspaceMonos().monos;
      counts.monos++;
      return null;
    }
    function SessionsProbe() {
      rows = useWorkspaceSessions().sessions;
      counts.sessions++;
      return null;
    }
    let latestCatalog!: Catalog;

    function ActionsProbe() {
      useConnectionActions();
      counts.actions++;
      return null;
    }
    function StateProbe() {
      useConnectionState();
      counts.state++;
      return null;
    }
    function MonoToolsProbe() {
      useMonoTools();
      counts.monoTools++;
      return null;
    }
    function MonoFilesProbe() {
      useMonoFiles();
      counts.monoFiles++;
      return null;
    }
    function CatalogProbe() {
      latestCatalog = useCatalog();
      counts.catalog++;
      return null;
    }

    const desktop = makeDesktop("fp-1", []);
    mocks.storage.set(PAIRINGS_KEY, JSON.stringify([desktop]));
    mocks.storage.set(ACTIVE_KEY, desktop.fingerprint);
    mocks.storage.set(PAIRING_KEY, JSON.stringify(desktop));

    await act(async () => {
      root.render(
        <ConnectionProvider>
          <Consumer />
          <WorkspaceProvider>
            <WorkspaceActionsProbe />
            <ProjectsProbe />
            <MonosProbe />
            <SessionsProbe />
          </WorkspaceProvider>
          <ActionsProbe />
          <StateProbe />
          <MonoToolsProbe />
          <MonoFilesProbe />
          <CatalogProbe />
        </ConnectionProvider>,
      );
      await Promise.resolve();
    });
    for (let i = 0; i < 6; i++) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    await act(() => connection.select({ projectIds: ["p1"], monoIds: ["m"] }));
    expect(rows[0]?.busy).toBe(false);
    expect(latestCatalog.sessions[0]?.busy).toBe(false);
    const before = { ...counts };

    session = { ...baseSession, busy: true, updatedAt: 200 };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });

    expect(counts).toEqual({ ...before, catalog: before.catalog + 1, sessions: before.sessions + 1 });
    expect(connection.catalog).toBe(latestCatalog);
    expect(rows[0]).toBe(latestCatalog.sessions[0]);
    expect(rows[0]?.busy).toBe(true);
    expect(latestCatalog.sessions[0]?.busy).toBe(true);
    expect(latestCatalog.sessions[0]?.updatedAt).toBe(200);

    const afterSession = { ...counts };
    await act(() => vi.advanceTimersByTimeAsync(5000));
    expect(counts).toEqual(afterSession);
    monoName = "Mo";
    await act(() => vi.advanceTimersByTimeAsync(5000));
    expect(roster[0]?.name).toBe("Mo");
    expect(counts).toEqual({ ...afterSession, catalog: afterSession.catalog + 1, monos: afterSession.monos + 1 });

    const older = { ...rows[0], id: "older" };
    await act(() => actions.rememberSession(older));
    expect(rows.map((row) => row.id)).toEqual(["s1", "older"]);
    await act(() => actions.rememberSession({ ...older, title: "New title" }));
    expect(rows[1]?.title).toBe("New title");
    const previousRoster = roster;
    await act(() => connection.select({ projectIds: [], monoIds: ["m"] }));
    expect(rows).toEqual([]);
    expect(roster).toBe(previousRoster);
    await act(() => connection.select({ projectIds: ["p1"], monoIds: ["m"] }));
    expect(rows.map((row) => row.id)).toEqual(["s1", "older"]);
  });

  it("throws ConnectionProvider is missing when useConnection is called outside ConnectionProvider", () => {
    function Outside() {
      useConnection();
      return null;
    }
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      expect(() => {
        act(() => {
          root.render(<Outside />);
        });
      }).toThrow("ConnectionProvider is missing");
    } finally {
      spy.mockRestore();
    }
  });
});

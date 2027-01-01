import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  useConversation,
  useConversationTurns,
  useNativeTranscript,
  useWorkspace,
  useWorkspaceActions,
  useWorkspaceMonos,
  useWorkspaceProjects,
  useWorkspaceSessions,
  WorkspaceProvider,
} from "@/features/workspace/WorkspaceProvider";
import { abandonReceipts, dismissUnsettled, receiptScope, resumeReceipts, useUnsettled } from "@/features/connection/receipts";
import type { Turn } from "@/features/workspace/types";

const link = vi.hoisted(() => ({
  pairing: { desktop: { fingerprint: "desktop", name: "Tower" } },
  projects: [{ id: "project" }] as object[],
  selection: { projectIds: ["project"], monoIds: [] as string[] },
  sessions: [] as object[],
  monos: [] as object[],
  request: vi.fn(),
  command: vi.fn(),
  refresh: vi.fn(),
  openWatch: vi.fn(),
  nextUpdates: vi.fn(),
  closeWatch: vi.fn(),
  storage: new Map<string, string>(),
  readCache: vi.fn(),
  stateChange: undefined as undefined | ((state: string) => void),
  nativeTranscript: false,
}));
vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: (_: string, handler: (state: string) => void) => {
      link.stateChange = handler;
      return { remove: () => { link.stateChange = undefined; } };
    },
  },
}));
vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItem: link.readCache,
    setItem: async (key: string, value: string) => void link.storage.set(key, value),
    removeItem: async (key: string) => void link.storage.delete(key),
  },
}));
vi.mock("@/features/connection/ConnectionProvider", () => {
  const catalog = () => ({ projects: link.projects, monos: link.monos, sessions: link.sessions });
  const value = () => ({
    pairing: link.pairing,
    isCurrent: (pairing: unknown) => pairing === link.pairing,
    catalog: catalog(),
    selection: link.selection,
    command: link.command,
    refresh: link.refresh,
  });
  return {
    useConnection: value,
    useConnectionState: value,
    useConnectionActions: value,
    useCatalog: catalog,
  };
});
vi.mock("@/features/connection/nativeLink", () => ({
  get hasNativeTranscript() { return link.nativeTranscript; },
  makeCommandId: () => "request-id",
  request: link.request,
  openWatch: link.openWatch,
  nextUpdates: link.nextUpdates,
  closeWatch: link.closeWatch,
}));
vi.mock("@/features/sessions/attachments", () => ({
  toWire: (attachments: { name: string; mimeType: string; data: string }[]) =>
    attachments.map(({ name, mimeType, data }) => ({ name, mimeType, data })),
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

describe("starting mobile sessions", () => {
  let root: ReturnType<typeof createRoot>;
  let workspace: ReturnType<typeof useWorkspace>;
  let conversation: ReturnType<typeof useConversation> &
    ReturnType<typeof useConversationTurns>;
  let update: ReturnType<typeof deferred<object[]>>;
  function Probe({ id }: { id: string | null }) {
    workspace = useWorkspace();
    conversation = { ...useConversation(id), ...useConversationTurns(id) };
    return <output>{conversation.turns.flatMap((turn) => turn.items).map((item) =>
      item.type === "user" ? item.text : "",
    )}</output>;
  }
  const render = (id: string | null = null) => act(() => root.render(
    <WorkspaceProvider><Probe id={id} /></WorkspaceProvider>,
  ));
  const frame = (value: object[]) => act(async () => {
    update.resolve(value);
    await Promise.resolve();
  });

  beforeEach(() => {
    vi.clearAllMocks();
    link.nativeTranscript = false;
    link.projects = [{ id: "project" }];
    link.selection = { projectIds: ["project"], monoIds: [] };
    link.sessions = [];
    link.monos = [];
    link.command.mockReset();
    link.storage.clear();
    link.readCache.mockImplementation(async (key: string) => link.storage.get(key) ?? null);
    // Its own each time: an unpaired one is never asked again.
    link.pairing = { desktop: { fingerprint: "desktop", name: "Tower" } };
    vi.stubGlobal("__DEV__", false);
    link.openWatch.mockResolvedValue(1);
    link.nextUpdates.mockImplementation(() => {
      update = deferred<object[]>();
      return update.promise;
    });
    link.closeWatch.mockResolvedValue(undefined);
    root = createRoot(document.createElement("div"));
  });
  afterEach(() => {
    act(() => root.unmount());
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("passes the chosen account and model to the desktop when starting a session", async () => {
    link.command.mockResolvedValue({ sessionId: "session" });
    render();
    await act(async () => {
      await workspace.startSession("project", "Hello", {
        harness: "codex", model: "codex:gpt", providerAccountId: "account-work",
      });
    });
    expect(link.command).toHaveBeenCalledWith("session.start", {
      projectId: "project", text: "Hello", harness: "codex", model: "codex:gpt",
      providerAccountId: "account-work",
    }, "request-id");
  });

  it("shows the first prompt without waiting for the catalog or first watch frame", async () => {
    const catalog = deferred<void>();
    link.refresh.mockReturnValue(catalog.promise);
    link.command.mockResolvedValue({ sessionId: "session" });
    render();
    let started: string | undefined;
    await act(async () => {
      void workspace.startSession("project", "Hello").then((id) => { started = id; });
      await Promise.resolve();
    });
    expect(started).toBe("session");

    await act(async () => { render("session"); });
    expect(conversation.turns).toHaveLength(1);
    expect(conversation.turns[0].items[0]).toMatchObject({ type: "user", text: "Hello" });
    expect(conversation.busy).toBe(true);
    // A local pending ID must never be sent as the watch's desktop history cursor.
    expect(link.openWatch).toHaveBeenCalledWith(expect.anything(), "conversation.watch", {
      conversationId: "session", tail: 3, incremental: true,
    });

    await frame([{ order: [], turns: [], busy: true }]);
    expect(conversation.turns[0].items[0]).toMatchObject({ type: "user", text: "Hello" });

    const confirmed: Turn = {
      id: "confirmed",
      items: [{ type: "user", id: "confirmed", text: "Hello" }],
    };
    await frame([{ order: [confirmed.id], turns: [confirmed], busy: false }]);
    expect(conversation.turns).toEqual([confirmed]);
    expect(conversation.busy).toBe(false);
  });

  it("leaves streaming to native and retires a send only after its native echo", async () => {
    link.nativeTranscript = true;
    link.command.mockResolvedValue(undefined);
    render("session");
    expect(link.openWatch).not.toHaveBeenCalled();
    const status = { busy: false, error: null, hasTurns: true, userCount: 3, pendingId: null };
    act(() => workspace.nativeTranscriptStatus("session", status));
    await act(async () => { await workspace.sendMessage("session", "Next prompt"); });
    expect(link.command).toHaveBeenCalledTimes(1);
    expect(link.command).toHaveBeenCalledWith("conversation.send", expect.objectContaining({ text: "Next prompt" }), "request-id");
    expect(conversation.turns[0].items[0]).toMatchObject({ type: "user", text: "Next prompt" });
    act(() => workspace.nativeTranscriptStatus("session", { ...status, busy: true }));
    expect(conversation.turns).toHaveLength(1);
    expect(conversation.busy).toBe(true);
    act(() => workspace.nativeTranscriptStatus("session", { ...status, userCount: 4 }));
    expect(conversation.turns).toEqual([]); // Confirmed turns remain native.
  });

  it("keeps a new native session busy during its temporary routing error", async () => {
    link.nativeTranscript = true;
    link.command.mockResolvedValue({ sessionId: "session" });
    render();
    await act(async () => { await workspace.startSession("project", "Hello"); });
    render("session");
    act(() => workspace.nativeTranscriptStatus("session", {
      ready: false, busy: false, error: "This workspace item is no longer available",
      hasTurns: true, userCount: 0, pendingId: conversation.turns[0].id,
    }));
    expect(conversation.busy).toBe(true);
    expect(conversation.error).toBeNull();
    expect(conversation.turns[0].items[0]).toMatchObject({ text: "Hello" });
  });

  it("does not create a pending conversation when starting fails", async () => {
    link.command.mockRejectedValue(new Error("Desktop could not start this session"));
    link.refresh.mockResolvedValue(undefined);
    render();
    await act(async () => {
      await expect(workspace.startSession("project", "Hello")).rejects.toThrow("could not start");
    });
    expect(link.refresh).not.toHaveBeenCalled();
    render("session");
    expect(conversation.turns).toEqual([]);
  });

  it("retries a new session's temporary routing error without showing the label", async () => {
    vi.useFakeTimers();
    const unavailable = "This workspace item is no longer available";
    link.refresh.mockResolvedValue(undefined);
    link.command.mockImplementation(async (method: string) => {
      if (method === "session.start") return { sessionId: "session" };
      throw new Error(unavailable);
    });
    link.openWatch.mockRejectedValueOnce(new Error(unavailable));
    render();
    await act(async () => { await workspace.startSession("project", "Hello"); });
    await act(async () => { render("session"); });
    expect(link.command).toHaveBeenCalledWith("conversation.read", { conversationId: "session", tail: 3 });
    expect(conversation.error).toBeNull();
    expect(conversation.turns[0].items[0]).toMatchObject({ type: "user", text: "Hello" });

    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    await frame([{ error: unavailable }]);
    expect(conversation.error).toBeNull();

    // A real failure is still reported if the desktop never makes the session available.
    vi.setSystemTime(Date.now() + 5_001);
    await frame([{ error: unavailable }]);
    expect(conversation.error).toBe(unavailable);
  });

  it("reports unavailability immediately for an existing conversation", async () => {
    await act(async () => { render("existing"); });
    await frame([{ error: "This workspace item is no longer available" }]);
    expect(conversation.error).toBe("This workspace item is no longer available");
  });

  it("reports other startup errors immediately", async () => {
    link.command.mockResolvedValue({ sessionId: "session" });
    link.refresh.mockResolvedValue(undefined);
    render();
    await act(async () => { await workspace.startSession("project", "Hello"); });
    await act(async () => { render("session"); });
    await frame([{ error: "Update Natsu on both devices" }]);
    expect(conversation.error).toBe("Update Natsu on both devices");
  });

  it("shows a conversation's cached turns at once and keeps the latest for next time", async () => {
    const cached: Turn = { id: "old", items: [{ type: "user", id: "old", text: "Before" }] };
    link.storage.set("natsu.mobile.desktop.turns.existing", JSON.stringify([cached]));
    await act(async () => { render("existing"); });
    expect(conversation.turns).toEqual([cached]);
    // Possibly long out of date, so the watch opens on the latest turns.
    expect(link.openWatch).toHaveBeenCalledWith(expect.anything(), "conversation.watch", {
      conversationId: "existing", tail: 3, incremental: true,
    });

    const latest: Turn = { id: "new", items: [{ type: "user", id: "new", text: "After" }] };
    await frame([{ order: [latest.id], turns: [latest], busy: false }]);
    expect(conversation.turns).toEqual([latest]);
    await act(async () => { render(null); });
    expect(JSON.parse(link.storage.get("natsu.mobile.desktop.turns.existing")!)).toEqual([latest]);
    expect(JSON.parse(link.storage.get("natsu.mobile.desktop.turns")!)).toEqual(["existing"]);
  });

  const beforeTurn: Turn = { id: "t1", items: [{ id: "u1", type: "user", text: "Before" }] };
  const afterTurn: Turn = { id: "t2", items: [{ id: "u2", type: "user", text: "After" }] };
  const cacheKey = "natsu.mobile.desktop.turns.mono:a";

  const advance = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  const idle = (rev: number) => ({ id: "a", lastActiveAt: rev, lastMessage: rev === 1 ? "Before" : "After", status: "idle" });
  const snap = (turn: Turn) => ({ order: [turn.id], turns: [turn], busy: false });

  it("restores the height of the paging control from disk, without paging from an unconfirmed anchor", async () => {
    await act(async () => { render("mono:a"); });
    await frame([{ ...snap(beforeTurn), older: true, busy: true }]);
    await frame([{ busy: false }]);
    await act(async () => { root.render(null); });
    await act(async () => { render("mono:a"); });
    expect(conversation.turns).toEqual([beforeTurn]);
    expect(conversation.sync).toBe("checking");
    expect(conversation.hasOlder).toBe("cached");
    await frame([{ older: true, busy: false }]);
    expect(conversation.hasOlder).toBe("cached");
    await act(async () => { await conversation.loadOlder(); });
    expect(link.command).not.toHaveBeenCalled();
    await frame([{ ...snap(beforeTurn), older: true }]);
    expect(conversation.hasOlder).toBe(true);
    link.command.mockResolvedValue({ turns: [], older: false });
    await act(async () => { await conversation.loadOlder(); });
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it.each([false, undefined])("drops a disk paging hint on a new snapshot with older=%s", async (older) => {
    link.storage.set(cacheKey, JSON.stringify({ turns: [beforeTurn], older: true }));
    await act(async () => { render("mono:a"); });
    expect(conversation.hasOlder).toBe("cached");
    await frame([{ ...snap(afterTurn), older }]);
    expect(conversation.hasOlder).toBe(false);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual([afterTurn]);
  });

  it("saves only the accepted streaming window when an older patch baseline precedes the idle frame", async () => {
    await act(async () => { render("mono:a"); });
    await frame([{ ...snap(afterTurn), older: true, busy: true, revision: 12 }]);
    await frame([{ ...snap(beforeTurn), older: false, busy: true, revision: 11 }]);
    await frame([{ busy: false }]);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual({ turns: [afterTurn], older: true });
  });

  it("persists a trimmed streaming tail with the paging hint when the last reader leaves", async () => {
    const turns = [1, 2, 3, 4].map((i) => ({ ...beforeTurn, id: "t" + i }));
    await act(async () => { render("mono:a"); });
    await frame([{ order: turns.map((turn) => turn.id), turns, busy: true, older: false }]);
    await act(async () => { render(null); });
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual({ turns: turns.slice(-3), older: true });
  });

  it("never flushes a streaming page over a later repair after switching away", async () => {
    vi.useFakeTimers();
    await act(async () => { render("mono:a"); });
    await frame([{ ...snap(beforeTurn), older: true, busy: true, revision: 1 }]);
    link.command.mockResolvedValueOnce({ messages: [], turns: [afterTurn], older: false, busy: false, revision: 2 });
    await act(async () => { conversation.retry(); });
    await advance(5);
    expect(conversation.turns).toEqual([afterTurn]);
    await act(async () => { render(null); });
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual([afterTurn]);
  });

  it("recovers a cached open even while native next() is still waiting and ignores that stream later", async () => {
    vi.useFakeTimers();
    link.storage.set(cacheKey, JSON.stringify([beforeTurn]));
    link.command.mockResolvedValue({ messages: [], turns: [afterTurn], busy: false });
    await act(async () => { render("mono:a"); });
    const old = update;
    expect(conversation.sync).toBe("checking");
    expect(conversation.turns).toEqual([beforeTurn]);
    await advance(1_999);
    expect(link.command).not.toHaveBeenCalled();
    await advance(2);
    expect(link.command).toHaveBeenCalledWith("conversation.read", { conversationId: "mono:a", tail: 3 });
    expect(conversation.turns).toEqual([afterTurn]);
    expect(conversation.sync).toBe("current");
    expect(link.closeWatch).toHaveBeenCalledTimes(1);
    await act(async () => { old.resolve([snap(beforeTurn)]); });
    await advance(60_000);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it("recovers a silent subscription when the drawer advances but leaves a current idle stream alone", async () => {
    vi.useFakeTimers();
    link.monos = [idle(1)];
    link.command.mockResolvedValue({ messages: [], turns: [afterTurn], busy: false });
    await act(async () => { render("mono:a"); });
    await frame([snap(beforeTurn)]);
    await frame([]);
    await advance(30_000);
    expect(link.command).not.toHaveBeenCalled();
    link.monos = [idle(2)];
    await act(async () => { render("mono:a"); });
    expect(conversation.sync).toBe("checking");
    await advance(1_000);
    expect(conversation.turns).toEqual([afterTurn]);
    await frame([]);
    await advance(30_000);
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it("confirms the first live frame when an older Mono preview catches up without an extra read", async () => {
    vi.useFakeTimers();
    link.monos = [idle(1)];
    await act(async () => { render("mono:a"); });
    await frame([snap(afterTurn)]);
    expect(conversation.sync).toBe("checking");
    await advance(80);
    link.monos = [idle(2)];
    await act(async () => { render("mono:a"); });
    expect(conversation.sync).toBe("current");
    await advance(30_000);
    expect(link.command).not.toHaveBeenCalled();
    expect(link.openWatch).toHaveBeenCalledTimes(1);
  });

  it("reopens a failed watch even if the catalog agrees with its final frame during repair", async () => {
    vi.useFakeTimers();
    const repair = deferred<object>();
    link.command.mockReturnValueOnce(repair.promise).mockResolvedValue({ messages: [], ...snap(afterTurn) });
    link.monos = [idle(1)];
    await act(async () => { render("mono:a"); });
    link.nextUpdates.mockRejectedValueOnce(new Error("Watch ended"));
    await frame([snap(beforeTurn)]);
    expect(link.closeWatch).toHaveBeenCalledOnce();
    link.monos = [{ ...idle(1), lastActiveAt: 2 }];
    await act(async () => { render("mono:a"); });
    expect(conversation.sync).toBe("checking");
    await act(async () => { repair.resolve({ messages: [], ...snap(beforeTurn) }); });
    await advance(5_000);
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    await frame([snap(afterTurn)]);
    expect(conversation.sync).toBe("current");
    expect(conversation.turns).toEqual([afterTurn]);
  });

  it("replaces a closed watch once when a post-send snapshot wins the race with repair", async () => {
    vi.useFakeTimers();
    const slow = deferred<object>();
    link.command.mockReturnValueOnce(slow.promise)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ messages: [], ...snap(afterTurn) });
    await act(async () => { render("mono:a"); });
    link.nextUpdates.mockRejectedValueOnce(new Error("Watch ended"));
    await frame([snap(beforeTurn)]);
    await act(async () => { await workspace.sendMessage("mono:a", "After"); });
    await advance(1_100);
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    expect(conversation.sync).toBe("current");
    await act(async () => { slow.resolve({ messages: [], ...snap(beforeTurn) }); });
    await advance(30_000);
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    expect(conversation.turns).toEqual([afterTurn]);
  });

  it("matches a Mono which already streamed the drawer preview and cancels a late recovery", async () => {
    vi.useFakeTimers();
    link.monos = [idle(1)];
    const late = deferred<object>();
    link.command.mockReturnValueOnce(late.promise);
    await act(async () => { render("mono:a"); });
    await frame([snap(beforeTurn)]);
    link.monos = [idle(2)];
    await act(async () => { render("mono:a"); });
    await advance(910);
    expect(link.command).toHaveBeenCalledTimes(1);
    await frame([snap(afterTurn)]);
    expect(conversation.sync).toBe("current");
    await act(async () => { late.resolve({ messages: [], turns: [beforeTurn], busy: false }); });
    link.monos = [idle(3)];
    await act(async () => { render("mono:a"); });
    await advance(30_000);
    expect(link.command).toHaveBeenCalledTimes(1);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(link.openWatch).toHaveBeenCalledTimes(1);
  });

  it("leaves the watch alone when it advances twice ahead of a cached drawer preview", async () => {
    vi.useFakeTimers();
    link.monos = [idle(1)];
    await act(async () => { render("mono:a"); });
    await frame([snap({ id: "mid", items: [{ id: "u", type: "user", text: "Middle" }] })]);
    await frame([snap(afterTurn)]);
    await advance(5_000);
    link.monos = [idle(2)];
    await act(async () => { render("mono:a"); });
    await advance(30_000);
    expect(link.command).not.toHaveBeenCalled();
    expect(link.openWatch).toHaveBeenCalledTimes(1);
    expect(conversation.sync).toBe("current");
  });

  it("matches an already streamed revision even if the catalog polls land out of order", async () => {
    vi.useFakeTimers();
    const session = (revision: number) => ({ id: "s", title: "Session", projectId: "project", updatedAt: 12, revision });
    link.sessions = [session(5)];
    await act(async () => { render("s"); });
    await frame([{ ...snap(beforeTurn), revision: 5 }]);
    await frame([{ ...snap(afterTurn), revision: 7 }]);
    for (const revision of [6, 7]) {
      link.sessions = [session(revision)];
      await act(async () => { render("s"); });
      expect(conversation.sync).toBe("current");
      await advance(5_500);
    }
    expect(link.command).not.toHaveBeenCalled();
    link.sessions = [session(8)];
    link.command.mockResolvedValue({ messages: [], turns: [], revision: 8, busy: false });
    await act(async () => { render("s"); });
    expect(conversation.sync).toBe("checking");
    await advance(1_000);
    expect(conversation.turns).toEqual([]);
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it("uses a GPUI timestamp as an equality hint but checks a waiting transition at that timestamp", async () => {
    vi.useFakeTimers();
    const entry = { id: "s", projectId: "project", updatedAt: 400 };
    link.sessions = [entry];
    await act(async () => { render("s"); });
    await frame([{ ...snap(afterTurn), updatedAt: 410 }]);
    link.sessions = [{ ...entry, updatedAt: 410 }];
    await act(async () => { render("s"); });
    await advance(4_000);
    expect(link.command).not.toHaveBeenCalled();
    link.sessions = [{ ...entry, updatedAt: 410, waiting: "question" }];
    link.command.mockResolvedValue({ messages: [], turns: [afterTurn], updatedAt: 410, busy: true });
    await act(async () => { render("s"); });
    await advance(910);
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it("keeps an older read and a restarted watch from rolling back the latest turn or its controls", async () => {
    vi.useFakeTimers();
    link.sessions = [{ id: "s", title: "Session", projectId: "project", updatedAt: 10, revision: 10 }];
    const stale = { ...snap(beforeTurn), revision: 9, busy: true, runId: "previous" };
    link.command.mockResolvedValueOnce({ messages: [], ...stale })
      .mockResolvedValue({ messages: [], turns: [afterTurn], busy: false, runId: null, revision: 10 });
    await act(async () => { render("s"); });
    await frame([stale]);
    await advance(2_100);
    expect(conversation.turns).toEqual([]);
    expect(conversation.sync).toBe("stale");
    await advance(3_100);
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    expect(conversation.sync).toBe("current");
    await frame([stale]);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(conversation.busy).toBe(false);
    await advance(60_000);
    expect(link.command).toHaveBeenCalledTimes(2);
    await frame([{ ...snap(beforeTurn), revision: 11 }]);
    expect(conversation.turns).toEqual([beforeTurn]);
  });

  it.each([true, false])("bounds a legacy 30-turn repair and keeps its hidden prefix pageable (older=%s)", async (older) => {
    vi.useFakeTimers();
    const turns = Array.from({ length: 30 }, (_, i) => ({ ...beforeTurn, id: "t" + (i + 1) }));
    link.command.mockResolvedValueOnce({ id: "s", messages: [], turns, older, busy: false });
    await act(async () => { render("s"); });
    await advance(2_001);
    expect(conversation.sync).toBe("current");
    expect(conversation.turns.map((turn) => turn.id)).toEqual(["t28", "t29", "t30"]);
    expect(conversation.hasOlder).toBe(true);
    link.command.mockResolvedValueOnce({ turns: turns.slice(7, 27), older: true });
    await act(async () => { await conversation.loadOlder(); });
    expect(link.command).toHaveBeenLastCalledWith("conversation.older", { conversationId: "s", before: "t28", limit: 20 });
    expect(conversation.turns).toEqual(turns.slice(7));
    link.command.mockResolvedValueOnce({ turns: turns.slice(0, 7), older });
    await act(async () => { await conversation.loadOlder(); });
    expect(conversation.turns).toEqual(turns);
    expect(conversation.hasOlder).toBe(older);
  });

  it("does not drop messages from a computer with no turn paging support", async () => {
    vi.useFakeTimers();
    const messages = Array.from({ length: 5 }, (_, i) => ({ id: "u" + i, role: "user", text: String(i) }));
    link.command.mockResolvedValueOnce({ id: "s", messages, busy: false });
    await act(async () => { render("s"); });
    await advance(2_001);
    expect(conversation.turns.map((turn) => turn.id)).toEqual(messages.map((message) => message.id));
    expect(conversation.hasOlder).toBe(false);
  });

  it("reopens a closed Android transcript from a small tail, without mounting all 43 retained rows", async () => {
    const make = (n: number) => ({ ...beforeTurn, id: "t" + n });
    const window = [make(41), make(42), make(43)];
    await act(async () => { render("s"); });
    await frame([{ order: window.map((t) => t.id), turns: window, busy: false, older: true }]);
    for (const first of [21, 1]) {
      link.command.mockResolvedValueOnce({ turns: Array.from({ length: 20 }, (_, i) => make(i + first)), older: first > 1 });
      await act(async () => { await conversation.loadOlder(); });
    }
    expect(conversation.turns).toHaveLength(43);
    expect(conversation.hasOlder).toBe(false);
    // Putting the app away leaves the reader and its position intact.
    await act(async () => { link.stateChange?.("background"); });
    await act(async () => { link.stateChange?.("active"); });
    expect(conversation.turns).toHaveLength(43);
    await act(async () => { render(null); });
    await act(async () => { render("s"); });
    expect(conversation.turns).toEqual(window);
    expect(conversation.hasOlder).toBe(true);
    link.command.mockResolvedValueOnce({ turns: [make(40)], older: true });
    await act(async () => { await conversation.loadOlder(); });
    expect(link.command).toHaveBeenLastCalledWith("conversation.older", { conversationId: "s", before: "t41", limit: 20 });
    expect(conversation.turns).toEqual([make(40), ...window]);
  });

  it("keeps the loaded window until the last mounted reader leaves, even under a child route", async () => {
    function Parent() {
      useConversationTurns("s");
      return null;
    }
    const show = (parent: boolean, id: string) => root.render(
      <WorkspaceProvider>{parent ? <Parent /> : null}<Probe id={id} /></WorkspaceProvider>,
    );
    await act(async () => { show(true, "s"); });
    await frame([{ ...snap(afterTurn), older: true }]);
    link.command.mockResolvedValueOnce({ turns: [beforeTurn], older: false });
    await act(async () => { await conversation.loadOlder(); });
    await act(async () => { show(true, "child"); });
    await act(async () => { show(true, "s"); });
    expect(conversation.turns).toEqual([beforeTurn, afterTurn]);
    await act(async () => { show(false, "s"); });
    expect(conversation.turns).toEqual([beforeTurn, afterTurn]);
    await act(async () => { show(false, "child"); });
    await act(async () => { show(false, "s"); });
    expect(conversation.turns).toEqual([afterTurn]);
    expect(conversation.hasOlder).toBe(true);
  });

  it("lets a reopened reader page immediately and ignores the earlier reader's late page", async () => {
    await act(async () => { render("s"); });
    await frame([{ ...snap(afterTurn), older: true }]);
    const slow = deferred<object>();
    link.command.mockReturnValueOnce(slow.promise);
    let old!: Promise<void>;
    act(() => { old = conversation.loadOlder(); });
    await act(async () => { render(null); });
    await act(async () => { render("s"); });
    link.command.mockResolvedValueOnce({ turns: [beforeTurn], older: false });
    await act(async () => { await conversation.loadOlder(); });
    expect(conversation.turns).toEqual([beforeTurn, afterTurn]);
    await act(async () => {
      slow.resolve({ turns: [{ ...beforeTurn, id: "old-page" }], older: false });
      await old;
    });
    expect(conversation.turns).toEqual([beforeTurn, afterTurn]);
  });

  it("keeps only three recent turns of a growing stream after the last transcript unmounts", async () => {
    const turns = Array.from({ length: 8 }, (_, n) => ({ ...beforeTurn, id: "t" + n }));
    await act(async () => { render("s"); });
    await frame([{ turns, order: turns.map((t) => t.id), busy: false, older: false }]);
    expect(conversation.turns).toHaveLength(8);
    await act(async () => { render("other"); });
    await act(async () => { render("s"); });
    expect(conversation.turns).toEqual(turns.slice(-3));
    expect(conversation.hasOlder).toBe(true);
  });

  it("evicts old inactive windows while keeping the most recent chats warm", async () => {
    for (let n = 0; n < 13; n++) {
      await act(async () => { render("s" + n); });
      await frame([snap({ ...afterTurn, id: "turn" + n })]);
    }
    await act(async () => { render(null); });
    // Simulate a device on which storage is unavailable.
    link.readCache.mockResolvedValue(null);
    await act(async () => { render("s1"); });
    expect(conversation.turns[0]?.id).toBe("turn1");
    await act(async () => { render("s0"); });
    expect(conversation.turns).toEqual([]);
  });

  it("keeps joined older pages when a compact read moves forward and drops them after a gap or reset", async () => {
    vi.useFakeTimers();
    const turn = (n: number) => ({ ...beforeTurn, id: "turn-" + n });
    const initial = [turn(3), turn(4), turn(5)];
    await act(async () => { render("s"); });
    await frame([{ order: initial.map((t) => t.id), turns: initial, busy: false, older: true }]);
    link.command.mockResolvedValueOnce({ turns: [turn(1), turn(2)], older: false });
    await act(async () => { await conversation.loadOlder(); });
    expect(conversation.turns.map((t) => t.id)).toEqual([1, 2, 3, 4, 5].map((n) => turn(n).id));
    const repair = async (turns: Turn[], older: boolean) => {
      link.command.mockResolvedValueOnce({ turns, messages: [], older, busy: false });
      await act(async () => { conversation.retry(); });
      await advance(5);
    };
    await repair([turn(4), turn(5), turn(6)], true);
    expect(conversation.turns.map((t) => t.id)).toEqual([1, 2, 3, 4, 5, 6].map((n) => turn(n).id));
    expect(conversation.hasOlder).toBe(false);
    await repair([turn(9)], true);
    expect(conversation.turns).toEqual([turn(9)]);
    expect(conversation.hasOlder).toBe(true);
    link.command.mockResolvedValueOnce({ turns: [turn(8)], older: true });
    await act(async () => { await conversation.loadOlder(); });
    await repair([], false);
    expect(conversation.turns).toEqual([]);
    expect(conversation.hasOlder).toBe(false);
  });

  it("coalesces catalog advances during a read and does not publish the superseded response", async () => {
    vi.useFakeTimers();
    const slow = deferred<object>();
    link.sessions = [{ id: "s", title: "Session", updatedAt: 1, projectId: "project" }];
    link.command.mockReturnValueOnce(slow.promise).mockResolvedValue({ messages: [], turns: [afterTurn], busy: false });
    await act(async () => { render("s"); });
    await frame([snap(beforeTurn)]);
    for (const updatedAt of [2, 3, 4]) {
      link.sessions = [{ id: "s", title: "Session", updatedAt, projectId: "project" }];
      await act(async () => { render("s"); });
      await advance(1_000);
    }
    expect(link.command).toHaveBeenCalledTimes(1);
    await act(async () => { slow.resolve({ messages: [], turns: [], busy: false }); });
    expect(conversation.turns).toEqual([beforeTurn]);
    await advance(1_000);
    expect(link.command).toHaveBeenCalledTimes(2);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(conversation.sync).toBe("current");
  });

  it("bounds failed reads and allows a manual retry without repeating any mutation", async () => {
    vi.useFakeTimers();
    link.command.mockRejectedValue(new Error("timed out"));
    await act(async () => { render("mono:a"); });
    await advance(90_000);
    expect(link.command).toHaveBeenCalledTimes(3);
    expect(conversation.sync).toBe("stale");
    link.command.mockResolvedValue({ messages: [], turns: [afterTurn], busy: false });
    await act(async () => { conversation.retry(); conversation.retry(); });
    expect(link.command.mock.calls.map(([method]) => method)).toEqual(Array(4).fill("conversation.read"));
    expect(conversation.sync).toBe("current");
    expect(link.request).not.toHaveBeenCalled();
  });

  it("does not start a read off screen or accept one for an earlier visit to the same chat", async () => {
    vi.useFakeTimers();
    const slow = deferred<object>();
    link.command.mockReturnValueOnce(slow.promise);
    await act(async () => { render("one"); });
    await advance(2_100);
    await act(async () => { render("two"); });
    await act(async () => { render("one"); });
    await act(async () => { slow.resolve({ messages: [], turns: [beforeTurn], busy: false }); });
    expect(conversation.turns).toEqual([]);
    await act(async () => { link.stateChange?.("background"); });
    await advance(60_000);
    expect(link.command).toHaveBeenCalledTimes(1);
  });

  it("keeps an accepted echo across a failed read and retires it as a bounded window rolls", async () => {
    vi.useFakeTimers();
    link.command.mockImplementation(async (method: string) => {
      if (method === "conversation.read") throw new Error("timed out");
      return {};
    });
    await act(async () => { render("one"); });
    await frame([snap(beforeTurn)]);
    await act(async () => { await workspace.sendMessage("one", "After"); });
    expect(conversation.turns.at(-1)?.id).toMatch(/^pending:/);
    await frame([snap(afterTurn)]);
    expect(conversation.turns).toEqual([afterTurn]);
    expect(link.command.mock.calls.filter(([method]) => method === "conversation.send")).toHaveLength(1);
  });

  it("refuses to stop a different turn while only the disk preview is on screen", async () => {
    link.storage.set(cacheKey, JSON.stringify([beforeTurn]));
    link.command.mockResolvedValue({ messages: [], turns: [afterTurn], busy: true, runId: "new-run" });
    await act(async () => { render("mono:a"); });
    await act(async () => { await expect(workspace.stop("mono:a")).rejects.toThrow(); });
    expect(link.command.mock.calls.map(([method]) => method)).toEqual(["conversation.read"]);
  });

  it("restores the mounted parent when a launched session closes and ignores the old stream", async () => {
    const stack = (...ids: string[]) => act(async () => root.render(
      <WorkspaceProvider>{ids.map(id => <Probe key={id} id={id} />)}</WorkspaceProvider>,
    ));
    link.openWatch.mockResolvedValueOnce(1).mockResolvedValueOnce(2).mockResolvedValueOnce(3);
    await stack("mono:a");
    await frame([{ order: ["t1"], turns: [beforeTurn] }]);
    const first = update;
    await stack("mono:a", "child");
    await stack("mono:a");
    expect(link.openWatch.mock.calls.map(call => call[2].conversationId)).toEqual(["mono:a", "child", "mono:a"]);
    expect(link.closeWatch.mock.calls).toEqual([[1], [2]]);
    expect(link.openWatch.mock.lastCall?.[2]).toEqual({ conversationId: "mono:a", tail: 3, incremental: true });
    await frame([{ order: ["t2"], turns: [afterTurn] }]);
    await act(async () => first.resolve([{ order: ["t1"], turns: [beforeTurn] }]));
    expect(conversation.turns).toEqual([afterTurn]);
  });

  it("closes a native watch that finishes opening after the screen leaves", async () => {
    const opening = deferred<number>();
    link.openWatch.mockReturnValueOnce(opening.promise);
    await act(async () => render("mono:a"));
    await act(async () => render(null));
    await act(async () => opening.resolve(19));
    expect(link.closeWatch.mock.calls).toEqual([[19]]);
    expect(link.nextUpdates).not.toHaveBeenCalled();
  });

  it("does not wait for a cold cache or let a late cache replace the live snapshot", async () => {
    const slow = deferred<string>();
    link.readCache.mockReturnValueOnce(slow.promise);
    await act(async () => render("mono:a"));
    expect(link.openWatch).toHaveBeenCalledOnce();
    await frame([{ order: ["t2"], turns: [afterTurn], busy: false }]);
    await act(async () => slow.resolve(JSON.stringify([beforeTurn])));
    expect(conversation.turns).toEqual([afterTurn]);
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual([afterTurn]);
  });

  it("forgets a confirmed empty page but keeps the cache through empty polls", async () => {
    link.storage.set(cacheKey, JSON.stringify([beforeTurn]));
    await act(async () => render("mono:a"));
    await frame([]);
    expect(conversation.turns).toEqual([beforeTurn]);
    expect(link.storage.has(cacheKey)).toBe(true);
    await frame([{ order: [], turns: [], busy: false }]);
    expect(conversation.turns).toEqual([]);
    expect(link.storage.has(cacheKey)).toBe(false);
    await act(async () => render(null));
    expect(link.storage.has(cacheKey)).toBe(false);
  });

  it("refreshes after returning within one idle poll and saves the streaming window", async () => {
    await act(async () => render("mono:a"));
    await frame([{ order: ["t1"], turns: [beforeTurn], busy: true }]);
    expect(link.storage.has(cacheKey)).toBe(false);
    await act(async () => link.stateChange?.("background"));
    expect(link.closeWatch).toHaveBeenCalledOnce();
    expect(JSON.parse(link.storage.get(cacheKey)!)).toEqual([beforeTurn]);
    await act(async () => link.stateChange?.("active"));
    expect(link.openWatch).toHaveBeenCalledTimes(2);
  });

  it("invalidates the old stream and cached page after an acknowledged reset", async () => {
    link.command.mockResolvedValue({});
    await act(async () => render("mono:a"));
    await frame([{ order: ["t1"], turns: [beforeTurn], busy: false }]);
    const stale = update;
    await act(async () => workspace.clearMono("mono.reset", "a"));
    expect(link.command).toHaveBeenCalledWith("mono.reset", { monoId: "a" });
    expect(link.openWatch).toHaveBeenCalledTimes(2);
    await act(async () => stale.resolve([{ order: ["t1"], turns: [beforeTurn] }]));
    expect(conversation.turns).toEqual([]);
    expect(link.storage.has(cacheKey)).toBe(false);
  });

  const question = (requestId: number) => ({
    requestId,
    questions: [{ id: "q", prompt: "Which?", multiSelect: false, allowCustom: false, options: [{ id: "a", label: "A" }] }],
  });
  const reply = { kind: "answered" as const, answers: { q: ["a"] } };

  it.each([false, true])("shows a reused ID after a clear (batched: %s)", async (batched) => {
    link.command.mockResolvedValue({ sessionId: "existing" });
    await act(async () => { render("existing"); });
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    expect(conversation.question).toMatchObject(question(1));

    await act(async () => { await workspace.answerQuestion("existing", 1, reply); });
    expect(link.command).toHaveBeenCalledWith("session.answerQuestion", {
      conversationId: "existing", requestId: 1, reply,
    }, "request-id");
    expect(conversation.question).toBeNull();
    // Sent before the desktop took the answer.
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    expect(conversation.question).toBeNull();

    const clear = { order: [], turns: [], busy: true, question: null };
    const replacement = { order: [], turns: [], busy: true, question: question(1) };
    if (batched) await frame([clear, replacement]);
    else {
      await frame([clear]);
      await frame([replacement]);
    }
    expect(conversation.question).toMatchObject(question(1));
  });

  it("does not hide a reused ID when the desktop's clear lands before the answer's reply", async () => {
    const answered = deferred<unknown>();
    link.command.mockReturnValue(answered.promise);
    await act(async () => { render("existing"); });
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    let done: Promise<void> | undefined;
    act(() => { done = workspace.answerQuestion("existing", 1, reply); });
    await frame([{ order: [], turns: [], busy: true, question: null }]);
    await act(async () => {
      answered.resolve({ sessionId: "existing" });
      await done;
    });
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    expect(conversation.question).toMatchObject(question(1));
  });

  it("does not hide a question reusing the ID that appears before the answer's reply", async () => {
    const answered = deferred<unknown>();
    link.command.mockReturnValue(answered.promise);
    await act(async () => { render("existing"); });
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    let done: Promise<void> | undefined;
    act(() => { done = workspace.answerQuestion("existing", 1, reply); });
    await frame([
      { order: [], turns: [], busy: true, question: null },
      { order: [], turns: [], busy: true, question: question(1) },
    ]);
    await act(async () => {
      answered.resolve({ sessionId: "existing" });
      await done;
    });
    expect(conversation.question).toMatchObject(question(1));
  });

  it("keeps a question that failed to send", async () => {
    link.command.mockRejectedValue(new Error("This question was already answered"));
    await act(async () => { render("existing"); });
    await frame([{ order: [], turns: [], busy: true, question: question(1) }]);
    await act(async () => {
      await expect(workspace.answerQuestion("existing", 1, reply)).rejects.toThrow("already answered");
    });
    expect(conversation.question).toMatchObject(question(1));
  });

  it("reports a failed keep-open request so the card can retry", async () => {
    link.command.mockRejectedValueOnce(new Error("Connection lost"));
    render();
    await expect(workspace.keepQuestionOpen("existing", 1)).rejects.toThrow("Connection lost");
    link.command.mockResolvedValueOnce(undefined);
    await workspace.keepQuestionOpen("existing", 1);
    expect(link.command).toHaveBeenLastCalledWith("session.keepQuestionOpen", {
      conversationId: "existing", requestId: 1,
    }, "request-id");
  });

  it.each([
    [undefined, false], [undefined, true], [3, false], [3, true],
  ] as const)("preserves native display on baseline adoption (%s, answered: %s)", async (initialGeneration, answered) => {
    link.nativeTranscript = true;
    link.command.mockResolvedValue(undefined);
    render("session");
    const status = { busy: true, error: null, hasTurns: true, userCount: 1, pendingId: null, question: question(7) };
    act(() => workspace.nativeTranscriptStatus("session", { ...status, questionGeneration: initialGeneration }));
    const displayId = conversation.question!.displayId;
    if (answered) {
      await act(async () => { await workspace.answerQuestion("session", 7, reply); });
      expect(conversation.question).toBeNull();
    }
    act(() => workspace.nativeTranscriptStatus("session", { ...status, questionGeneration: 1 }));
    if (answered) expect(conversation.question).toBeNull();
    else expect(conversation.question).toEqual({ ...question(7), displayId });
    // The adopted baseline still detects the next real replacement.
    act(() => workspace.nativeTranscriptStatus("session", { ...status, questionGeneration: 3 }));
    expect(conversation.question).toMatchObject(question(7));
    expect(conversation.question!.displayId).not.toBe(displayId);
  });

  const approval = (instance: string) => ({
    instance, title: `Run ${instance}`, detail: "npm test", complete: true, allowOnce: true,
  });

  it("shows waiting approvals, and never brings a decided one back", async () => {
    render("session");
    await act(async () => {});
    await frame([{ busy: true, order: [], turns: [], approvals: [approval("a"), approval("b")] }]);
    expect(conversation.approvals.map(({ instance }) => instance)).toEqual(["a", "b"]);
    link.command.mockResolvedValue(null);
    await act(async () => { await workspace.decideApproval("session", "a", "deny"); });
    expect(link.command).toHaveBeenCalledWith(
      "session.decideApproval", { conversationId: "session", instance: "a", decision: "deny" }, "request-id",
    );
    // A frame written before the computer took the decision.
    await frame([{ approvals: [approval("a"), approval("b")] }]);
    expect(conversation.approvals.map(({ instance }) => instance)).toEqual(["b"]);
    await frame([{ approvals: [] }]);
    expect(conversation.approvals).toEqual([]);
  });

  it("keeps an approval the computer would not decide", async () => {
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], approvals: [approval("a")] }]);
    link.command.mockRejectedValue(new Error("Already denied on Tower"));
    await expect(workspace.decideApproval("session", "a", "allow")).rejects.toThrow("Already denied on Tower");
    expect(link.request).not.toHaveBeenCalled();
    expect(conversation.approvals).toHaveLength(1);
  });

  it("brings approvals beside the native transcript only while one is waiting", async () => {
    link.nativeTranscript = true;
    render("session");
    await act(async () => {});
    expect(link.openWatch).not.toHaveBeenCalled();
    link.sessions = [{ id: "session", projectId: "project", title: "Fix", waiting: "approval" }];
    await act(async () => render("session"));
    expect(link.openWatch).toHaveBeenCalledWith(expect.anything(), "conversation.watch", {
      conversationId: "session", tail: 1, incremental: true,
    });
    await frame([{ order: [], turns: [], approvals: [approval("a")] }]);
    expect(conversation.approvals).toHaveLength(1);
    link.sessions = [{ id: "session", projectId: "project", title: "Fix" }];
    await act(async () => render("session"));
    expect(conversation.approvals).toEqual([]);
    expect(link.closeWatch).toHaveBeenCalledWith(1);
  });

  it("stops asking a computer that never sends approvals", async () => {
    link.nativeTranscript = true;
    link.sessions = [{ id: "session", projectId: "project", title: "Fix", waiting: "approval" }];
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [] }]);
    expect(conversation.approvals).toEqual([]);
    expect(link.closeWatch).toHaveBeenCalledOnce();
    expect(link.openWatch).toHaveBeenCalledOnce();
  });

  const stopped = () => link.command.mock.calls.filter(([method]) => method === "session.cancel").map(([, params]) => params);

  it("binds Stop to the displayed run, even when a correction changes how follow-ups work", async () => {
    const cancelled = deferred<null>();
    link.command.mockImplementation(async (method) => method === "session.cancel" ? cancelled.promise :
      { messages: [], turns: [], busy: true, runId: "run-1", followUp: "steer" });
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], busy: true, runId: "run-1", followUp: "queue" }]);
    expect(conversation.run).toEqual({ id: "run-1", followUp: "queue", stopping: false });
    await frame([{ followUp: "steer" }]);
    expect(conversation.run?.followUp).toBe("steer");
    let pending!: Promise<void>;
    await act(async () => { pending = workspace.stop("session", "run-1"); });
    expect(conversation.run?.stopping).toBe(true);
    await act(async () => { cancelled.resolve(null); await pending; });
    // Command accepted, but the computer still has the original turn in flight.
    expect(conversation.run?.stopping).toBe(true);
    await frame([{ busy: true, runId: "run-2" }]);
    expect(conversation.run).toEqual({ id: "run-2", stopping: false });
    await expect(workspace.stop("session", "run-1")).rejects.toThrow();
    expect(stopped()).toEqual([{ conversationId: "session", runId: "run-1" }]);
    await frame([{ busy: false, runId: null, followUp: null }]);
    expect(conversation.run).toBeUndefined();
  });

  it("releases a rejected Stop and never falls back to an unnamed cancel after switching chats", async () => {
    link.command.mockRejectedValue(new Error("Stop refused"));
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], busy: true, runId: "run-1", followUp: "wait" }]);
    await act(async () => { await expect(workspace.stop("session", "run-1")).rejects.toThrow("Stop refused"); });
    expect(conversation.run?.stopping).toBe(false);
    render("other");
    await act(async () => {});
    await expect(workspace.stop("session", "run-1")).rejects.toThrow();
    await expect(workspace.stop("other", "")).rejects.toThrow();
    expect(stopped()).toEqual([{ conversationId: "session", runId: "run-1" }]);
  });

  it("stops the turn on screen, by the name its computer gave it", async () => {
    link.command.mockResolvedValue({ messages: [], turns: [], busy: false });
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], busy: true, runId: "run-1" }]);
    await act(async () => { await workspace.stop("session"); });
    await frame([{ busy: true, runId: "run-2" }]);
    await act(async () => { await workspace.stop("session"); });
    // From a list, nothing says which turn the user means.
    await act(async () => { await workspace.stop("other"); });
    expect(stopped()).toEqual([
      { conversationId: "session", runId: "run-1" },
      { conversationId: "session", runId: "run-2" },
      { conversationId: "other" },
    ]);
  });

  it("stops as before on a computer that doesn't name its turns", async () => {
    link.command.mockResolvedValue({ messages: [], turns: [], busy: false });
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], busy: true }]);
    await act(async () => { await workspace.stop("session"); });
    expect(stopped()).toEqual([{ conversationId: "session" }]);
  });

  it("forgets the turn once the conversation is closed", async () => {
    link.command.mockResolvedValue({ messages: [], turns: [], busy: false });
    render("session");
    await act(async () => {});
    await frame([{ order: [], turns: [], busy: true, runId: "run-1" }]);
    render(null);
    await act(async () => { await workspace.stop("session"); });
    expect(stopped()).toEqual([{ conversationId: "session" }]);
  });

  describe("stopping beside the native transcript", () => {
    const user = (turn: string) => ({ id: turn, items: [{ type: "user", id: "u", text: "Go" }] });
    const status = { busy: true, error: null, hasTurns: true, userCount: 1, pendingId: null };
    const answers = (latest: object) => link.command.mockImplementation(async (method: string) =>
      method === "conversation.read" ? { messages: [], turns: [user("1"), user("2")], busy: true, ...latest } : null);
    beforeEach(() => {
      link.nativeTranscript = true;
      render("session");
      act(() => workspace.nativeTranscriptStatus("session", { ...status, lastUserId: "2/u" }));
    });

    it("names the turn when it is the one on screen", async () => {
      answers({ runId: "run-2" });
      await act(async () => { await workspace.stop("session"); });
      expect(stopped()).toEqual([{ conversationId: "session", runId: "run-2" }]);
    });

    it("does not stop a turn that isn't on screen yet", async () => {
      answers({ runId: "run-3", turns: [user("2"), user("3")] });
      await expect(workspace.stop("session")).rejects.toThrow("another one started");
      expect(stopped()).toEqual([]);
    });

    it("has nothing to stop once the turn ended", async () => {
      answers({ runId: null });
      await act(async () => { await workspace.stop("session"); });
      expect(stopped()).toEqual([]);
    });

    it("stops the turn just sent from here before the transcript shows it", async () => {
      answers({ runId: "run-3", turns: [user("2"), user("3")] });
      await act(async () => { await workspace.sendMessage("session", "Go"); });
      await act(async () => { await workspace.stop("session"); });
      expect(stopped()).toEqual([{ conversationId: "session", runId: "run-3" }]);
    });

    it("does not take another device's turn for the one just sent from here", async () => {
      answers({ runId: "run-3", turns: [user("2"), user("3")] });
      await act(async () => { await workspace.sendMessage("session", "Something else"); });
      await expect(workspace.stop("session")).rejects.toThrow("another one started");
      expect(stopped()).toEqual([]);
    });

    it("stops as before on a computer that doesn't name its turns", async () => {
      answers({ turns: [user("2"), user("3")] });
      await act(async () => { await workspace.stop("session"); });
      expect(stopped()).toEqual([{ conversationId: "session" }]);
    });
  });

  describe("when a reply is lost", () => {
    const lost = () => link.command.mockRejectedValueOnce(new Error("connection lost"));
    let unsettled: ReturnType<typeof useUnsettled>;
    function Notices() {
      unsettled = useUnsettled(receiptScope("desktop", "session"));
      return null;
    }
    beforeEach(() => {
      vi.useFakeTimers();
      act(() => root.render(<WorkspaceProvider><Probe id={null} /><Notices /></WorkspaceProvider>));
    });
    const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
    const track = (promise: Promise<unknown>) => {
      const outcome = { state: "open", error: "" };
      promise.then(
        () => { outcome.state = "done"; },
        (reason: Error) => { outcome.state = "failed"; outcome.error = reason.message; },
      );
      return outcome;
    };

    it("asks that computer what became of it, and never sends it again", async () => {
      lost();
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.decideApproval("session", "x", "allow")); });
      expect(unsettled).toMatchObject([{ computer: "Tower", state: "checking" }]);
      // Still out of reach, then still working on it, then done.
      link.request
        .mockRejectedValueOnce(new Error("Cannot reach your desktop. Check that Natsu is running."))
        .mockResolvedValueOnce({ state: "running" })
        .mockResolvedValueOnce({ state: "done", result: null });
      await wait(1_000);
      expect(unsettled).toHaveLength(1);
      expect(outcome.state).toBe("open");
      await wait(4_000);
      expect(outcome.state).toBe("done");
      expect(unsettled).toEqual([]);
      expect(link.command).toHaveBeenCalledOnce();
      expect(link.request.mock.calls).toEqual(Array(3).fill(
        [link.pairing, "command.status", { commandId: "request-id" }],
      ));
    });

    it.each(["older peer", "forgotten command"])("ties a lost suggested reply to its prompt after %s", async (mode) => {
      vi.spyOn(console, "warn").mockImplementation(() => {});
      lost();
      if (mode === "older peer") link.request.mockRejectedValue(new Error("Unsupported mobile operation"));
      else link.request.mockResolvedValue({ state: "unknown" });
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.sendMessage("session", "Private reply", [], "card-1")); });
      expect(unsettled).toMatchObject([{ state: "checking", prompt: "card-1" }]);
      expect(JSON.stringify(unsettled)).not.toContain("Private reply");
      expect(link.command).toHaveBeenCalledExactlyOnceWith(
        "conversation.send", { conversationId: "session", text: "Private reply" }, "request-id",
      );
      await wait(1000);
      expect(outcome.state).toBe("failed");
      expect(unsettled).toMatchObject([{ state: "unconfirmed", prompt: "card-1" }]);
      act(() => dismissUnsettled("request-id"));
    });

    it("says when the computer never got it, and leaves trying again to the user", async () => {
      lost();
      link.request.mockResolvedValue({ state: "unknown" });
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.answerQuestion("session", 7, reply)); });
      await wait(1_000);
      expect(outcome).toEqual({ state: "failed", error: "Tower never received this. You can try again." });
      expect(link.command).toHaveBeenCalledOnce();
      expect(unsettled).toEqual([]);
    });

    it("admits it can't tell with a computer too old to ask", async () => {
      vi.spyOn(console, "warn").mockImplementation(() => {});
      lost();
      link.request.mockRejectedValue(new Error("Unsupported mobile operation"));
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.answerQuestion("session", 7, reply)); });
      await wait(1_000);
      expect(outcome.state).toBe("failed");
      expect(outcome.error).toMatch(/^Result unknown/);
      expect(link.request).toHaveBeenCalledOnce();
    });

    it("goes on asking the same computer after the user leaves it, and keeps a bad outcome for them", async () => {
      lost();
      link.request.mockResolvedValue({ state: "unknown" });
      await act(async () => { track(workspace.answerQuestion("session", 7, reply)); });
      act(() => root.render(<Notices />));
      await wait(1_000);
      expect(link.request).toHaveBeenCalledWith(link.pairing, "command.status", { commandId: "request-id" });
      expect(unsettled).toMatchObject([{ state: "notReceived" }]);
      act(() => dismissUnsettled(unsettled[0].id));
      expect(unsettled).toEqual([]);
    });

    it.each(["send", "start"])("cannot infer a safe retry after a lost %s and an unknown receipt", async (method) => {
      lost();
      link.request.mockResolvedValue({ state: "unknown" });
      let outcome!: ReturnType<typeof track>;
      await act(async () => {
        outcome = track(method === "send" ? workspace.sendMessage("session", "Private draft")
          : workspace.startSession("session", "Private draft"));
      });
      await wait(1000);
      expect(outcome.error).toMatch(/^Result unknown/);
      expect(unsettled).toMatchObject([{ state: "unconfirmed", delivery: true }]);
      expect(link.storage.get("natsu.mobile.receipts")).not.toContain("Private draft");
      expect(link.command).toHaveBeenCalledOnce();
      act(() => dismissUnsettled("request-id"));
    });

    it("does not read the replacement computer after the first one confirms a send", async () => {
      lost();
      link.request.mockResolvedValue({ state: "done", result: null });
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.sendMessage("session", "Hello")); });
      link.pairing = { desktop: { fingerprint: "other", name: "Other" } };
      await wait(1000);
      expect(outcome.state).toBe("done");
      expect(link.command).toHaveBeenCalledOnce();
      await act(async () => {
        await expect(workspace.sendMessage("session", "Late action")).rejects.toThrow();
      });
      expect(link.command).toHaveBeenCalledOnce();
    });

    it("keeps what it still has to ask across a restart, without the message", async () => {
      lost();
      link.request.mockRejectedValue(new Error("connection lost"));
      await act(async () => { track(workspace.sendMessage("session", "a secret plan")); });
      const kept = link.storage.get("natsu.mobile.receipts")!;
      expect(JSON.parse(kept)).toEqual([
        { id: "request-id", scope: "desktop\nsession", computer: "Tower", state: "checking", delivery: true },
      ]);
      // The app is gone, and with it everything but the storage.
      act(() => abandonReceipts("desktop"));
      await wait(10_000);
      link.request.mockReset().mockResolvedValue({ state: "unknown" });
      link.command.mockClear();
      link.storage.set("natsu.mobile.receipts", kept);
      const pairing = { ...link.pairing, desktop: { ...link.pairing.desktop } } as never;
      await act(async () => { await resumeReceipts([pairing]); });
      expect(unsettled).toMatchObject([{ state: "checking" }]);
      await wait(1_000);
      expect(link.request).toHaveBeenCalledExactlyOnceWith(pairing, "command.status", { commandId: "request-id" });
      expect(link.command).not.toHaveBeenCalled();
      expect(unsettled).toMatchObject([{ state: "unconfirmed", delivery: true }]);
      act(() => dismissUnsettled("request-id"));
      expect(link.storage.get("natsu.mobile.receipts")).toBe("[]");
    });

    it("takes nothing up for a computer that is no longer paired", async () => {
      link.storage.set("natsu.mobile.receipts", JSON.stringify([
        { id: "old", scope: "stranger\nsession", computer: "Old", state: "checking" },
      ]));
      await act(async () => { await resumeReceipts([link.pairing as never]); });
      await wait(10_000);
      expect(unsettled).toEqual([]);
      expect(link.request).not.toHaveBeenCalled();
    });

    it("stops asking a computer once it is unpaired", async () => {
      lost();
      link.request.mockRejectedValue(new Error("connection lost"));
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.answerQuestion("session", 7, reply)); });
      await wait(1_000);
      act(() => abandonReceipts("desktop"));
      expect(unsettled).toEqual([]);
      await wait(60_000);
      expect(link.request).toHaveBeenCalledOnce();
      expect(outcome.state).toBe("failed");
    });

    it("does not doubt a refusal", async () => {
      link.command.mockRejectedValueOnce(new Error("This session is already running"));
      let outcome!: ReturnType<typeof track>;
      await act(async () => { outcome = track(workspace.answerQuestion("session", 7, reply)); });
      expect(outcome).toEqual({ state: "failed", error: "This session is already running" });
      expect(unsettled).toEqual([]);
      expect(link.request).not.toHaveBeenCalled();
    });

    it("sends one command for the same request made twice at once", async () => {
      const answer = deferred<null>();
      link.command.mockReturnValue(answer.promise);
      const both = Promise.all([
        workspace.decideApproval("session", "y", "allow"),
        workspace.decideApproval("session", "y", "allow"),
      ]);
      expect(link.command).toHaveBeenCalledOnce();
      await act(async () => { answer.resolve(null); await both; });
    });
  });

  it("uses native generations for display identity and protects replacements from old answers", async () => {
    link.nativeTranscript = true;
    const answer = deferred<unknown>();
    link.command.mockReturnValue(answer.promise);
    render("session");
    const status = { busy: true, error: null, hasTurns: true, userCount: 1, pendingId: null };
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: question(2), questionGeneration: 1 }));
    const first = conversation.question!.displayId;
    let done!: Promise<void>;
    act(() => { done = workspace.answerQuestion("session", 2, reply); });
    act(() => workspace.nativeTranscriptStatus("session", {
      ...status, question: { ...question(2), autoResolveAt: 1234 }, questionGeneration: 1,
    }));
    expect(conversation.question!.displayId).toBe(first);
    // The clear was folded into this snapshot on native, before JS received it.
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: question(2), questionGeneration: 3 }));
    const replacement = conversation.question!.displayId;
    expect(replacement).not.toBe(first);
    await act(async () => { answer.resolve(undefined); await done; });
    expect(conversation.question).toEqual({ ...question(2), displayId: replacement });

    link.command.mockResolvedValue(undefined);
    await act(async () => { await workspace.answerQuestion("session", 2, reply); });
    expect(conversation.question).toBeNull();
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: question(2), questionGeneration: 3 }));
    expect(conversation.question).toBeNull();
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: question(2), questionGeneration: 5 }));
    expect(conversation.question).toMatchObject(question(2));
    expect(conversation.question!.displayId).not.toBe(replacement);
  });

  it("shows a native transcript's question, and clears it when the status has none", async () => {
    link.nativeTranscript = true;
    render("session");
    const status = { busy: true, error: null, hasTurns: true, userCount: 1, pendingId: null };
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: question(2) }));
    expect(conversation.question).toMatchObject(question(2));
    act(() => workspace.nativeTranscriptStatus("session", { ...status, question: null }));
    expect(conversation.question).toBeNull();
  });
  const usage = { token: "paused", resetsAt: 123456, resumeAtReset: false, canResume: true,
    canAutoResume: true, resetLabel: "Limit has reset", limitation: "Keep desktop running" };
  it("synchronizes usage preferences and resume state from JavaScript watch frames", async () => {
    link.command.mockResolvedValue({ sessionId: "existing" });
    await act(async () => { render("existing"); });
    await frame([{ order: [], turns: [], usageLimit: usage }]);
    expect(conversation.usageLimit).toEqual(usage);
    await act(async () => { await workspace.recoverUsage("existing", usage, true); });
    expect(link.command).toHaveBeenCalledWith("session.resumeUsageAtReset", { conversationId: "existing", token: usage.token, enabled: true }, "request-id");
    await frame([{ usageLimit: { ...usage, resumeAtReset: true } }]);
    expect(conversation.usageLimit?.resumeAtReset).toBe(true);
    await act(async () => { await workspace.recoverUsage("existing", usage, false); });
    expect(link.command).toHaveBeenCalledWith("session.resumeUsageAtReset", { conversationId: "existing", token: usage.token, enabled: false }, "request-id");
    await frame([{ usageLimit: null }]);
    expect(conversation.usageLimit).toBeNull();
  });
  it("passes native transcript usage state, suppresses duplicate actions, and retries a failed continuation", async () => {
    link.nativeTranscript = true;
    render("session");
    const status = { busy: false, error: null, hasTurns: true, userCount: 1, pendingId: null };
    act(() => workspace.nativeTranscriptStatus("session", { ...status, usageLimit: usage }));
    expect(conversation.usageLimit).toEqual(usage);
    const pending = deferred<object>();
    link.command.mockReturnValueOnce(pending.promise);
    let first!: Promise<void>;
    act(() => { first = workspace.recoverUsage("session", usage); });
    await workspace.recoverUsage("session", usage);
    expect(link.command).toHaveBeenCalledTimes(1);
    await act(async () => { pending.resolve({}); await first; });
    link.command.mockRejectedValueOnce(new Error("Desktop busy"));
    await act(async () => { await expect(workspace.recoverUsage("session", usage)).rejects.toThrow("Desktop busy"); });
    link.command.mockResolvedValueOnce({});
    await act(async () => { await workspace.recoverUsage("session", usage); });
    expect(link.command).toHaveBeenLastCalledWith("session.resumeUsage", { conversationId: "session", token: usage.token }, "request-id");
    act(() => workspace.nativeTranscriptStatus("session", { ...status, usageLimit: null }));
    expect(conversation.usageLimit).toBeNull();
  });

  it("keeps consecutive edits visible before and after the desktop catches up", async () => {
    link.selection = { projectIds: ["project"], monoIds: ["m"] };
    link.sessions = [{ id: "s", projectId: "project", title: "First" }];
    link.monos = [{ id: "m", name: "First" }];
    link.command.mockResolvedValue({});
    await render();
    await act(() => workspace.renameSession(workspace.sessions[0], "Second"));
    await act(() => workspace.renameSession(workspace.sessions[0], "Third"));
    expect(workspace.sessions[0].title).toBe("Third");
    await act(() => workspace.editMono(workspace.monos[0], { name: "Second" }));
    expect(workspace.monos[0].name).toBe("Second");
    link.monos = [{ id: "m", name: "Second" }];
    await render();
    await act(() => workspace.editMono(workspace.monos[0], { name: "Third" }));
    expect(workspace.monos[0].name).toBe("Third");
    link.monos = [{ id: "m", name: "Desktop" }];
    link.sessions = [{ id: "s", projectId: "project", title: "Desktop" }];
    await render();
    expect(workspace.monos[0].name).toBe("Desktop");
    expect(workspace.sessions[0].title).toBe("Desktop");
  });

  it("does not re-render non-session workspace subscribers on single-session catalog updates", async () => {
    const initialSession = {
      id: "s1",
      projectId: "project",
      title: "Alpha",
      busy: false,
      updatedAt: 100,
    };
    link.projects = [{ id: "project", name: "Natsu" }];
    link.monos = [{ id: "m1", name: "Momo" }];
    link.selection = { projectIds: ["project"], monoIds: ["m1"] };
    link.sessions = [initialSession];

    const counts = {
      actions: 0,
      projects: 0,
      monos: 0,
      sessions: 0,
      conversation: 0,
      turns: 0,
      nativeTranscript: 0,
    };
    let latestProjects!: ReturnType<typeof useWorkspaceProjects>["projects"];
    let latestMonos!: ReturnType<typeof useWorkspaceMonos>["monos"];
    let latestSessions!: ReturnType<typeof useWorkspaceSessions>["sessions"];
    let trigger!: () => void;

    function ActionsProbe() {
      useWorkspaceActions();
      counts.actions++;
      return null;
    }
    function ProjectsProbe() {
      latestProjects = useWorkspaceProjects().projects;
      counts.projects++;
      return null;
    }
    function MonosProbe() {
      latestMonos = useWorkspaceMonos().monos;
      counts.monos++;
      return null;
    }
    function SessionsProbe() {
      latestSessions = useWorkspaceSessions().sessions;
      counts.sessions++;
      return null;
    }
    function ConversationProbe() {
      useConversation("s1", false);
      counts.conversation++;
      return null;
    }
    function TurnsProbe() {
      useConversationTurns("s1");
      counts.turns++;
      return null;
    }
    function NativeTranscriptProbe() {
      useNativeTranscript("s1");
      counts.nativeTranscript++;
      return null;
    }
    function Harness({ children }: { children: ReactNode }) {
      const [, setTick] = useState(0);
      trigger = () => setTick((n) => n + 1);
      return <WorkspaceProvider>{children}</WorkspaceProvider>;
    }

    const probes = (
      <>
        <ActionsProbe />
        <ProjectsProbe />
        <MonosProbe />
        <SessionsProbe />
        <ConversationProbe />
        <TurnsProbe />
        <NativeTranscriptProbe />
      </>
    );

    await act(async () => {
      root.render(<Harness>{probes}</Harness>);
      await Promise.resolve();
    });

    const before = { ...counts };
    const initialProjectsRef = latestProjects;
    const initialMonosRef = latestMonos;
    expect(latestSessions[0]?.busy).toBe(false);

    link.sessions = [{ ...initialSession, busy: true, updatedAt: 200 }];
    await act(async () => {
      trigger();
      await Promise.resolve();
    });

    expect(counts.actions - before.actions).toBe(0);
    expect(counts.projects - before.projects).toBe(0);
    expect(counts.monos - before.monos).toBe(0);
    expect(counts.conversation - before.conversation).toBe(0);
    expect(counts.turns - before.turns).toBe(0);
    expect(counts.nativeTranscript - before.nativeTranscript).toBe(0);
    expect(latestProjects).toBe(initialProjectsRef);
    expect(latestMonos).toBe(initialMonosRef);
    expect(counts.sessions - before.sessions).toBe(1);
    expect(latestSessions[0]?.busy).toBe(true);
    expect(latestSessions[0]?.updatedAt).toBe(200);
  });

  it("throws useWorkspace must be used inside WorkspaceProvider outside WorkspaceProvider", () => {
    function Outside() {
      useWorkspace();
      return null;
    }
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      expect(() => {
        act(() => {
          root.render(<Outside />);
        });
      }).toThrow("useWorkspace must be used inside WorkspaceProvider");
    } finally {
      spy.mockRestore();
    }
  });

});

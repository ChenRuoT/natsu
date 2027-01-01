import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useSessionPages, visibleSessions } from "@/features/sessions/useSessionPages";
import type { SessionSummary } from "@/features/workspace/types";

const app = vi.hoisted(() => ({ list: vi.fn(), catalog: [] as SessionSummary[], unread: 0 }));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({
    catalog: { sessions: app.catalog, projects: [{ id: "same-project", unreadSessions: app.unread }] },
  }),
  useCatalog: () => ({
    sessions: app.catalog,
    projects: [{ id: "same-project", unreadSessions: app.unread }],
  }),
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ listSessions: app.list }),
  useWorkspaceActions: () => ({ listSessions: app.list }),
}));

const page = (ids: string[], hasMore = false) => ({
  sessions: ids.map((id) => ({ id, title: id }) as SessionSummary), hasMore,
});
let root: ReturnType<typeof createRoot>;
let list: ReturnType<typeof useSessionPages>;
function Probe({ query, active }: { query: string; active: boolean }) {
  list = useSessionPages("same-project", query, active);
  return null;
}
const render = (query = "", active = true) =>
  act(() => root.render(<Probe query={query} active={active} />));
const tick = () => act(async () => { await vi.advanceTimersByTimeAsync(260); });
const ids = () => list?.sessions.map((s) => s.id);
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  app.list = vi.fn();
  app.catalog = [];
  app.unread = 0;
  root = createRoot(document.createElement("div"));
});
afterEach(() => {
  act(() => root.unmount());
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("cannot reuse a result from a different paired computer with the same project and query", async () => {
  app.list.mockResolvedValue(page(["private-a"]));
  render();
  await tick();
  expect(ids()).toEqual(["private-a"]);
  app.list = vi.fn().mockResolvedValue(page(["b"]));
  render();
  expect(list).toBeNull();
  await tick();
  expect(ids()).toEqual(["b"]);
});

it("accepts a shorter or empty first page and retains page data only while still current", async () => {
  app.list.mockResolvedValueOnce(page(["a", "b"])).mockResolvedValueOnce(page(["a"])).mockResolvedValueOnce(page([]));
  render();
  await tick();
  expect(ids()).toEqual(["a", "b"]);
  render("", false);
  render();
  await tick();
  expect(ids()).toEqual(["a"]);
  render("", false);
  render();
  await tick();
  expect(ids()).toEqual([]);
  expect(list?.hasMore).toBe(false);
});

it("does not append a late page to a refreshed first page or request anything while hidden", async () => {
  let release!: (value: ReturnType<typeof page>) => void;
  app.list.mockResolvedValueOnce(page(["old"], true))
    .mockReturnValueOnce(new Promise((resolve) => { release = resolve; }))
    .mockResolvedValueOnce(page(["new"]));
  render();
  await tick();
  act(() => list?.loadMore());
  render("", false);
  act(() => list?.loadMore());
  expect(app.list).toHaveBeenCalledTimes(2);
  render();
  await tick();
  await act(async () => { release(page(["late"])); });
  expect(ids()).toEqual(["new"]);
  expect(list?.loadingMore).toBe(false);
});

it("keeps a bounded number of recent searches and clips only cached scrollback", async () => {
  app.list.mockResolvedValue(page(Array.from({ length: 85 }, (_, i) => String(i))));
  render("first");
  await tick();
  expect(list?.sessions).toHaveLength(85);
  act(() => root.render(null));
  render("first");
  expect(list?.sessions).toHaveLength(60);
  expect(list?.hasMore).toBe(true);
  for (let i = 1; i <= 8; i++) {
    render(String(i));
    await tick();
  }
  render("first");
  expect(list).toBeNull();
});

const summary = (id: string, extra: Partial<SessionSummary> = {}): SessionSummary => ({
  id, title: id, model: "", branch: "", harness: "codex", projectId: "same-project", updatedAt: 0, ...extra,
});

it("refreshes a visible list on catalog membership and order, not every activity tick", async () => {
  app.catalog = [summary("a"), summary("b")];
  app.list.mockResolvedValueOnce(page(["a", "b"])).mockResolvedValueOnce(page(["b", "a"]))
    .mockResolvedValueOnce(page(["new", "b"]));
  render();
  await tick();
  app.catalog = [summary("a", { revision: 8, busy: true }), summary("b"), summary("x", { projectId: "other" })];
  render();
  await tick();
  expect(app.list).toHaveBeenCalledOnce();
  app.catalog = [summary("b"), summary("a")];
  render();
  await tick();
  expect(ids()).toEqual(["b", "a"]);
  app.catalog = [summary("new"), summary("b")];
  render();
  await tick();
  expect(ids()).toEqual(["new", "b"]);
  expect(app.list).toHaveBeenCalledTimes(3);
});

it("updates matching searches on remote rename and ignores a late pre-rename page", async () => {
  let release!: (value: ReturnType<typeof page>) => void;
  app.catalog = [summary("a", { title: "old name" })];
  app.list.mockReturnValueOnce(new Promise((resolve) => { release = resolve; }))
    .mockResolvedValueOnce(page(["a"]));
  render("new");
  await tick();
  app.catalog = [summary("a", { title: "New title" })];
  render("new");
  await tick();
  await act(async () => { release(page([])); });
  expect(ids()).toEqual(["a"]);
  expect(app.list).toHaveBeenLastCalledWith("same-project", "new", 0);
});

it("reattaches loaded history at a shared boundary when newer rows move up", async () => {
  app.list.mockResolvedValueOnce(page(["a", "b", "c"], true))
    .mockResolvedValueOnce(page(["d", "e"], true))
    .mockResolvedValueOnce(page(["d", "a", "b"], true));
  render();
  await tick();
  await act(async () => list?.loadMore());
  expect(ids()).toEqual(["a", "b", "c", "d", "e"]);
  render("", false);
  render();
  await tick();
  expect(ids()).toEqual(["d", "a", "b", "c", "e"]);
});

it("does not let an old catalog cover a newer Host row or show a renamed search miss", () => {
  const newer = summary("a", { revision: 4, title: "current" });
  const older = summary("a", { revision: 3, title: "old" });
  const pages = { sessions: [newer], hasMore: false, loadMore: vi.fn(), loadingMore: false, polledIds: new Set(["a"]) };
  expect(visibleSessions(pages, [older], "", (s) => s)).toEqual([newer]);
  expect(visibleSessions(pages, [summary("a", { title: "renamed", revision: 5 })], "current", (s) => s)).toEqual([]);
});

it("reconciles reads outside the catalog and ignores the row remembered when opening the chat", async () => {
  const older = summary("old", { unreadReplyId: "r" });
  const read = { ...older, unreadReplyId: null };
  app.unread = 1;
  app.list.mockResolvedValueOnce(page(["first"], true))
    .mockResolvedValueOnce({ sessions: [older], hasMore: false })
    .mockResolvedValueOnce(page(["first"], true))
    .mockResolvedValueOnce({ sessions: [read], hasMore: false });
  render();
  await tick();
  await act(async () => list?.loadMore());
  expect(list?.sessions.at(-1)).toEqual(older);
  app.unread = 0;
  render();
  await tick();
  expect(app.list).toHaveBeenLastCalledWith("same-project", "", 1);
  expect(visibleSessions(list, [older], "", (s) => s).at(-1)).toEqual(read);
  render("", false);
  app.list.mockResolvedValueOnce(page(["first"], true));
  render();
  await tick();
  expect(app.list).toHaveBeenCalledTimes(5);
});

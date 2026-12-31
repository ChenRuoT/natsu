import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useSessionPages } from "@/features/sessions/useSessionPages";
import type { SessionSummary } from "@/features/workspace/types";

const app = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  useWorkspace: () => ({ listSessions: app.list }),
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

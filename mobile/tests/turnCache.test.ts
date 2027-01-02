import { expect, it, vi } from "vitest";
import { forgetCachedTurns, turnCache } from "@/features/workspace/turnCache";
import type { Turn } from "@/features/workspace/types";

const storage = vi.hoisted(() => new Map<string, string>());
vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItem: async (key: string) => storage.get(key) ?? null,
    setItem: async (key: string, value: string) => void storage.set(key, value),
    removeItem: async (key: string) => void storage.delete(key),
    getAllKeys: async () => [...storage.keys()],
  },
}));
const turn = (id: string, text = id): Turn => ({ id, items: [{ id, text, type: "user" }] });

it("serializes competing writes and evicts whole pages beyond the twelve most recent", async () => {
  const cache = turnCache("lru");
  await Promise.all(Array.from({ length: 15 }, (_, n) => cache.save(String(n), [turn(String(n))])));
  const ids = JSON.parse(storage.get("natsu.mobile.lru.turns")!);
  expect(ids).toHaveLength(12);
  expect(ids[0]).toBe("14");
  expect(await cache.read("2")).toBeNull();
  expect(await cache.read("3")).toEqual({ turns: [turn("3")], older: false });
});

it("keeps only complete recent turns, excluding unconfirmed echoes", async () => {
  const cache = turnCache("bounds");
  await cache.save("a", [turn("a"), turn("b"), turn("c"), turn("d"), turn("pending:1")]);
  expect(await cache.read("a")).toEqual({ turns: [turn("b"), turn("c"), turn("d")], older: false });
  await cache.save("a", [turn("a", "x".repeat(270_000)), turn("b")]);
  expect(await cache.read("a")).toEqual({ turns: [turn("b")], older: false });
  await cache.save("a", [turn("a", "x".repeat(270_000))]);
  expect(await cache.read("a")).toBeNull();
});

it("an old screen cannot write its page back after unpair and re-pair", async () => {
  const old = turnCache("repeat");
  void old.save("a", [turn("old")]);
  await forgetCachedTurns("repeat");
  const next = turnCache("repeat");
  expect(await next.read("a")).toBeNull();
  await next.save("a", [turn("new")]);
  await old.save("a", [turn("old")]);
  expect(await next.read("a")).toEqual({ turns: [turn("new")], older: false });
});

it("keeps a bounded paging hint only for a peer that can recover omitted turns", async () => {
  const cache = turnCache("paging");
  await cache.save("a", [turn("a"), turn("b"), turn("pending:1")], false);
  expect(await cache.read("a")).toEqual({ turns: [turn("a"), turn("b")], older: false });
  await cache.save("a", [turn("a", "x".repeat(265_000)), turn("b")], false);
  expect(await cache.read("a")).toEqual({ turns: [turn("b")], older: true });
  expect(storage.get("natsu.mobile.paging.turns.a")!.length).toBeLessThanOrEqual(256 * 1024);
  await cache.save("a", [turn("a"), turn("b"), turn("c"), turn("d")], false);
  expect(await cache.read("a")).toEqual({ turns: [turn("b"), turn("c"), turn("d")], older: true });
  await cache.save("a", [turn("d")], true);
  expect(await cache.read("a")).toEqual({ turns: [turn("d")], older: true });
  await cache.save("a", [], false);
  expect(await cache.read("a")).toBeNull();
});

it("rejects malformed hints and invalid turns inside a cached page", async () => {
  const cache = turnCache("malformed");
  for (const entry of [{ turns: [turn("x")], older: 1 }, { turns: [null], older: true }, { older: true }]) {
    storage.set("natsu.mobile.malformed.turns.a", JSON.stringify(entry));
    expect(await cache.read("a")).toBeNull();
  }
});

it("ignores malformed stored pages", async () => {
  const cache = turnCache("invalid");
  for (const raw of ["[", "[{}]", "null", "[null]", '[{"id":"a","items":[null]}]', '[{"id":"a","items":[{"type":"text","id":"t"}]}]']) {
    storage.set("natsu.mobile.invalid.turns.a", raw);
    expect(await cache.read("a")).toBeNull();
  }
});

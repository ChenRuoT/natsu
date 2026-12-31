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
  expect(await cache.read("3")).toEqual([turn("3")]);
});

it("keeps only complete recent turns, excluding unconfirmed echoes", async () => {
  const cache = turnCache("bounds");
  await cache.save("a", [turn("a"), turn("b"), turn("c"), turn("d"), turn("pending:1")]);
  expect(await cache.read("a")).toEqual([turn("b"), turn("c"), turn("d")]);
  await cache.save("a", [turn("a", "x".repeat(270_000)), turn("b")]);
  expect(await cache.read("a")).toEqual([turn("b")]);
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
  expect(await next.read("a")).toEqual([turn("new")]);
});

it("ignores malformed stored pages", async () => {
  const cache = turnCache("invalid");
  for (const raw of ["[", "[{}]", "null", "[null]", '[{"id":"a","items":[null]}]', '[{"id":"a","items":[{"type":"text","id":"t"}]}]']) {
    storage.set("natsu.mobile.invalid.turns.a", raw);
    expect(await cache.read("a")).toBeNull();
  }
});

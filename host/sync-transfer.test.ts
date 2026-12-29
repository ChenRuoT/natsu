import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it, vi } from "vitest";
import { HostEngine } from "./engine";
import { createHostServer } from "./server";
import type { SessionSync } from "./shared/features/connections/model/protocol";
import { HostStore } from "./store";
import { INLINE_SYNC_BYTES, SyncTransfers } from "./sync-transfer";

const sync = (text: string): SessionSync => ({
  kind: "delta",
  base: 1,
  value: {
    projectId: "project",
    revision: 2,
    status: "idle",
    updatedAt: 0,
    session: {
      id: "session",
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
      cwd: "/repo",
      title: "Session",
    },
  },
  blockIds: ["block"],
  blocks: [{ id: "block", role: "assistant", text }],
});

function read(transfers: SyncTransfers, transfer: string, length: number) {
  const pieces: string[] = [];
  for (let offset = 0; offset < length; ) {
    const { data } = transfers.chunk("session", transfer, offset);
    pieces.push(data);
    offset += data.length;
  }
  return pieces;
}

it("returns small syncs inline", () => {
  const transfers = new SyncTransfers({ inline: 1024, chunk: 256 });
  expect(transfers.respond("session", sync("short"))).toEqual(sync("short"));
});

it("splits large syncs into bounded pieces without splitting characters", () => {
  const transfers = new SyncTransfers({ inline: 1024, chunk: 256 });
  const value = sync('🚀"\u0001'.repeat(2_000));
  const response = transfers.respond("session", value);
  if (response.kind !== "chunked") throw new Error("Expected a transfer");
  const pieces = read(transfers, response.transfer, response.length);
  expect(pieces.length).toBeGreaterThan(10);
  for (const piece of pieces) {
    expect(Buffer.byteLength(JSON.stringify(piece))).toBeLessThanOrEqual(256);
    expect(piece).not.toMatch(
      /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/,
    );
  }
  expect(JSON.parse(pieces.join(""))).toEqual(value);
});

it("serves a transfer only for its session and forgets it after the last piece", () => {
  const transfers = new SyncTransfers({ inline: 64, chunk: 4096 });
  const response = transfers.respond("session", sync("x".repeat(500)));
  if (response.kind !== "chunked") throw new Error("Expected a transfer");
  expect(() => transfers.chunk("other", response.transfer, 0)).toThrow(
    "expired",
  );
  expect(() => transfers.chunk("session", response.transfer, -1)).toThrow(
    "offset",
  );
  read(transfers, response.transfer, response.length);
  expect(() => transfers.chunk("session", response.transfer, 0)).toThrow(
    "expired",
  );
});

it("serializes inline sessions.sync responses only once and chunks payloads over 4 MiB", async () => {
  const directory = mkdtempSync(join(tmpdir(), "natsu-sync-once-"));
  const store = new HostStore(join(directory, "host.db"));
  const engine = new HostEngine(store, {
    codex: {
      send: async () => {},
      stop: async () => {},
      cancel: async () => {},
      bind: () => {},
      approve: () => {},
      answer: () => {},
    },
  });
  const project = await engine.openProject(directory);
  const server = createHostServer(engine, ["codex"]);
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  try {
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/rpc`;
    const token = store.issueDevice("Laptop").token;
    const { sessionId } = await engine.command({
      type: "create",
      commandId: "create-inline",
      projectId: project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const base = store.session(sessionId);
    store.save(
      {
        ...base,
        revision: base.revision + 1,
        session: {
          ...base.session,
          blocks: [
            {
              id: "inline-block",
              role: "assistant",
              text: "inline-payload-".repeat(1_000),
            },
          ],
        },
      },
      { type: "seed" },
    );

    const requestBody = JSON.stringify({
      version: 1,
      environmentId: store.environmentId,
      method: "sessions.sync",
      params: { sessionId },
    });
    const spy = vi.spyOn(JSON, "stringify");
    const response = await fetch(url, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}` },
      body: requestBody,
    });
    const parsed = (await response.json()) as { result: SessionSync };
    const syncStringifyCalls = spy.mock.calls.filter(([arg]) => {
      if (!arg || typeof arg !== "object") return false;
      const obj = arg as { kind?: unknown; result?: { kind?: unknown } };
      return obj.kind === "snapshot" || obj.result?.kind === "snapshot";
    });
    spy.mockRestore();

    expect(parsed.result.kind).toBe("snapshot");
    expect(syncStringifyCalls).toHaveLength(1);

    // Payload exceeding INLINE_SYNC_BYTES (4 MiB) switches to chunked transfer.
    const latest = store.session(sessionId);
    store.save(
      {
        ...latest,
        revision: latest.revision + 1,
        session: {
          ...latest.session,
          blocks: [
            {
              id: "oversized-block",
              role: "assistant",
              text: "a".repeat(INLINE_SYNC_BYTES + 64 * 1024),
            },
          ],
        },
      },
      { type: "seed-large" },
    );
    const largeResponse = await fetch(url, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}` },
      body: requestBody,
    });
    const largeParsed = (await largeResponse.json()) as {
      result: { kind: string; transfer?: string; length?: number };
    };
    expect(largeParsed.result.kind).toBe("chunked");
    expect(largeParsed.result.length).toBeGreaterThan(INLINE_SYNC_BYTES);
  } finally {
    await engine.close();
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(directory, { recursive: true, force: true });
  }
});

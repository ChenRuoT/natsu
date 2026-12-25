import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";
import {
  attachmentPath,
  writeAttachmentBuffer,
  writeAttachmentChunk,
} from "./attachments";
import { HostStore } from "./store";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

it("accepts ordered chunks and an identical retry while rejecting changes", async () => {
  const directory = mkdtempSync(join(tmpdir(), "remote-upload-test-"));
  const store = new HostStore(join(directory, "host.db"));
  cleanups.push(() => {
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  const id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const chunk = (offset: number, data: string) =>
    writeAttachmentChunk(store, {
      id,
      offset,
      size: 6,
      data: Buffer.from(data).toString("base64"),
    });
  expect(await chunk(0, "abc")).toEqual({ offset: 3 });
  expect(await chunk(0, "abc")).toEqual({ offset: 3 });
  await expect(chunk(0, "xyz")).rejects.toThrow("does not match");
  await expect(chunk(4, "ef")).rejects.toThrow("out of order");
  expect(await chunk(3, "def")).toEqual({ offset: 6 });
  await expect(
    writeAttachmentChunk(store, {
      id: "../escape",
      offset: 0,
      size: 1,
      data: "YQ==",
    }),
  ).rejects.toThrow("Invalid attachment ID");
});

it("serializes concurrent chunk retries for the same attachment ID", async () => {
  const directory = mkdtempSync(join(tmpdir(), "remote-upload-concurrent-"));
  const store = new HostStore(join(directory, "host.db"));
  cleanups.push(() => {
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  const id = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
  const payload = Buffer.from("hello-concurrent-world");
  const encoded = payload.toString("base64");
  const results = await Promise.all(
    Array.from({ length: 8 }, () =>
      writeAttachmentChunk(store, {
        id,
        offset: 0,
        size: payload.length,
        data: encoded,
      }),
    ),
  );
  expect(results).toEqual(
    Array.from({ length: 8 }, () => ({ offset: payload.length })),
  );
  expect(readFileSync(attachmentPath(store, id))).toEqual(payload);
});

it("writes buffers directly with idempotent retry verification", async () => {
  const directory = mkdtempSync(join(tmpdir(), "remote-buffer-test-"));
  const store = new HostStore(join(directory, "host.db"));
  cleanups.push(() => {
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  const id = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
  const payload = Buffer.from("direct-mobile-payload");
  expect(await writeAttachmentBuffer(store, id, payload)).toEqual({
    size: payload.length,
  });
  expect(await writeAttachmentBuffer(store, id, payload)).toEqual({
    size: payload.length,
  });
  expect(readFileSync(attachmentPath(store, id))).toEqual(payload);
  await expect(
    writeAttachmentBuffer(store, id, Buffer.from("different-payload-xyz")),
  ).rejects.toThrow("does not match");
});

import { type FileHandle, mkdir, open, stat } from "node:fs/promises";
import { join } from "node:path";
import type { RemoteAttachment } from "./shared/features/connections/model/protocol";
import type { Attachment } from "./shared/features/sessions/model/session";
import type { HostStore } from "./store";

export const MAX_REMOTE_ATTACHMENT_BYTES = 20 * 1024 * 1024;
const MAX_CHUNK_BYTES = 512 * 1024;
const UUID =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

const attachmentLocks = new Map<string, Promise<void>>();

async function withAttachmentLock<T>(
  key: string,
  fn: () => Promise<T>,
): Promise<T> {
  const previous = attachmentLocks.get(key) ?? Promise.resolve();
  let release!: () => void;
  const current = new Promise<void>((resolve) => {
    release = resolve;
  });
  const tail = previous.then(() => current);
  attachmentLocks.set(key, tail);
  await previous;
  try {
    return await fn();
  } finally {
    release();
    if (attachmentLocks.get(key) === tail) {
      attachmentLocks.delete(key);
    }
  }
}

async function writeAll(
  handle: FileHandle,
  bytes: Buffer,
  position: number,
): Promise<void> {
  let written = 0;
  while (written < bytes.length) {
    const { bytesWritten } = await handle.write(
      bytes,
      written,
      bytes.length - written,
      position + written,
    );
    if (bytesWritten <= 0) break;
    written += bytesWritten;
  }
}

async function readAll(
  handle: FileHandle,
  length: number,
  position: number,
): Promise<Buffer> {
  const buffer = Buffer.alloc(length);
  let totalRead = 0;
  while (totalRead < length) {
    const { bytesRead } = await handle.read(
      buffer,
      totalRead,
      length - totalRead,
      position + totalRead,
    );
    if (bytesRead <= 0) break;
    totalRead += bytesRead;
  }
  return totalRead === length ? buffer : buffer.subarray(0, totalRead);
}

export function attachmentPath(store: HostStore, id: string): string {
  if (!UUID.test(id)) throw new Error("Invalid attachment ID");
  return join(store.attachmentDir, id);
}

/** An offset makes a repeated chunk safe when its HTTP response was lost. */
export async function writeAttachmentChunk(
  store: HostStore,
  input: Record<string, unknown>,
): Promise<{ offset: number }> {
  const path = attachmentPath(store, String(input.id ?? ""));
  const offset = input.offset;
  const size = input.size;
  const encoded = input.data;
  if (
    !Number.isSafeInteger(offset) ||
    Number(offset) < 0 ||
    !Number.isSafeInteger(size) ||
    Number(size) < 0 ||
    Number(size) > MAX_REMOTE_ATTACHMENT_BYTES ||
    typeof encoded !== "string" ||
    encoded.length > Math.ceil(MAX_CHUNK_BYTES / 3) * 4 ||
    (encoded.length > 0 &&
      (!/^[A-Za-z0-9+/]*={0,2}$/.test(encoded) || encoded.length % 4))
  )
    throw new Error("Invalid attachment chunk");
  const bytes = Buffer.from(encoded, "base64");
  const chunkOffset = Number(offset);
  if (
    bytes.length > MAX_CHUNK_BYTES ||
    chunkOffset + bytes.length > Number(size)
  )
    throw new Error("Invalid attachment chunk size");
  return withAttachmentLock(path, async () => {
    await mkdir(store.attachmentDir, { recursive: true, mode: 0o700 });
    const handle = await open(path, chunkOffset === 0 ? "a+" : "r+", 0o600);
    try {
      const { size: length } = await handle.stat();
      if (length === chunkOffset) {
        await writeAll(handle, bytes, chunkOffset);
      } else if (length >= chunkOffset + bytes.length) {
        const existing = await readAll(handle, bytes.length, chunkOffset);
        if (existing.length !== bytes.length || !existing.equals(bytes))
          throw new Error("Attachment retry does not match uploaded bytes");
      } else {
        throw new Error("Attachment chunks are out of order");
      }
      return { offset: chunkOffset + bytes.length };
    } finally {
      await handle.close();
    }
  });
}

/** Writes a decoded attachment buffer directly with idempotent retry checks. */
export async function writeAttachmentBuffer(
  store: HostStore,
  id: string,
  bytes: Buffer,
): Promise<{ size: number }> {
  const path = attachmentPath(store, id);
  if (bytes.length > MAX_REMOTE_ATTACHMENT_BYTES)
    throw new Error("Attachment is too large");
  return withAttachmentLock(path, async () => {
    await mkdir(store.attachmentDir, { recursive: true, mode: 0o700 });
    const handle = await open(path, "a+", 0o600);
    try {
      const { size: length } = await handle.stat();
      if (length === 0) {
        await writeAll(handle, bytes, 0);
      } else if (length <= bytes.length) {
        const existing = await readAll(handle, length, 0);
        if (
          existing.length !== length ||
          !existing.equals(bytes.subarray(0, length))
        )
          throw new Error("Attachment retry does not match uploaded bytes");
        if (length < bytes.length) {
          await writeAll(handle, bytes.subarray(length), length);
        }
      } else {
        throw new Error("Attachment retry does not match uploaded bytes");
      }
      return { size: bytes.length };
    } finally {
      await handle.close();
    }
  });
}

export function parseRemoteAttachments(value: unknown): RemoteAttachment[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 20)
    throw new Error("Invalid attachments");
  return value.map((entry) => {
    if (!entry || typeof entry !== "object" || Array.isArray(entry))
      throw new Error("Invalid attachment");
    const v = entry as Record<string, unknown>;
    if (
      !UUID.test(String(v.id ?? "")) ||
      typeof v.name !== "string" ||
      !v.name.trim() ||
      v.name.length > 255 ||
      typeof v.mimeType !== "string" ||
      !v.mimeType.trim() ||
      v.mimeType.length > 128 ||
      !["image", "audio", "file"].includes(String(v.kind)) ||
      !Number.isSafeInteger(v.size) ||
      Number(v.size) < 0 ||
      Number(v.size) > MAX_REMOTE_ATTACHMENT_BYTES
    )
      throw new Error("Invalid attachment");
    return {
      id: v.id as string,
      name: v.name,
      mimeType: v.mimeType,
      kind: v.kind as RemoteAttachment["kind"],
      size: v.size as number,
    };
  });
}

export async function resolveAttachments(
  store: HostStore,
  refs: RemoteAttachment[],
): Promise<Attachment[]> {
  return Promise.all(
    refs.map(async (ref) => {
      const path = attachmentPath(store, ref.id);
      if ((await stat(path)).size !== ref.size)
        throw new Error(`Attachment ${ref.name} is incomplete`);
      return { ...ref, path };
    }),
  );
}

/** Reads only an attachment already accepted into this session. Paths supplied
 * by the client are never used, and each response stays below the RPC cap. */
export async function readAttachmentChunk(
  store: HostStore,
  input: Record<string, unknown>,
) {
  const session = store.session(String(input.sessionId ?? ""));
  const attachment = session.session.blocks
    .flatMap((block) => block.attachments ?? [])
    .find((file) => file.id === input.id);
  if (!attachment || attachment.kind !== "image")
    throw new Error("Image attachment not found");
  const offset = input.offset;
  if (
    !Number.isSafeInteger(offset) ||
    Number(offset) < 0 ||
    Number(offset) > attachment.size
  )
    throw new Error("Invalid attachment offset");
  const path = attachmentPath(store, attachment.id);
  const handle = await open(path, "r");
  try {
    const { size } = await handle.stat();
    if (size !== attachment.size) throw new Error("Attachment is incomplete");
    // Non-final chunks are divisible by three, so the client can join base64.
    const bytes = Buffer.alloc(
      Math.min(
        3 * Math.floor(MAX_CHUNK_BYTES / 3),
        attachment.size - Number(offset),
      ),
    );
    const { bytesRead } = await handle.read(
      bytes,
      0,
      bytes.length,
      Number(offset),
    );
    return {
      data: bytes.subarray(0, bytesRead).toString("base64"),
      offset: Number(offset) + bytesRead,
      size: attachment.size,
    };
  } finally {
    await handle.close();
  }
}

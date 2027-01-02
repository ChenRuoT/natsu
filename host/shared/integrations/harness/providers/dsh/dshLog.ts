import { open, readdir, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import { zstdDecompress } from "node:zlib";
import type { SendTurnInput } from "../../core/types";
import { dshTurnMetrics } from "./dshProtocol";

export function dshPermissionMode(
  input: Pick<SendTurnInput, "intent" | "runtimeMode">,
) {
  if (input.intent === "plan") return "read-only";
  return input.runtimeMode === "full-access"
    ? "danger-full-access"
    : "workspace-write";
}

async function readRange(path: string, position: number, size: number) {
  const file = await open(path, "r");
  try {
    const buffer = Buffer.alloc(size);
    const { bytesRead } = await file.read(buffer, 0, size, position);
    return buffer.subarray(0, bytesRead);
  } finally {
    await file.close();
  }
}

async function logPath(binary: string, id: string) {
  if (!/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id)) return;
  let home = process.env.DSH_HOME || join(homedir(), ".dsh");
  if (/\.(?:cmd|bat)$/i.test(binary)) {
    const launcher = await readRange(binary, 0, 65536);
    const value = /^\s*@?set\s+"?DSH_HOME=([^"\r\n]+)"?\s*$/im.exec(
      launcher.toString(),
    )?.[1];
    if (value && isAbsolute(value)) home = value;
  }
  const root = join(home, "sessions");
  for (const dir of await readdir(root)) {
    const path = join(root, dir, id, "session.v4.jsonl.zstd");
    const info = await stat(path).catch(() => undefined);
    if (info?.isFile()) return { path, offset: info.size };
  }
}

// Node 24 decodes only the first frame in a buffer. bytesWritten gives the
// compressed bytes consumed, so advance one append at a time.
async function* rows(bytes: Buffer, budget: number) {
  while (bytes.length && budget > 0) {
    const frame = await new Promise<{
      buffer: Buffer;
      engine: { bytesWritten: number };
    }>((resolve, reject) => {
      zstdDecompress(
        bytes,
        { info: true, maxOutputLength: budget },
        (err, result) => {
          if (err) reject(err);
          else resolve(result as unknown as Parameters<typeof resolve>[0]);
        },
      );
    });
    const consumed = frame.engine.bytesWritten;
    if (!consumed) return;
    bytes = bytes.subarray(consumed);
    budget -= frame.buffer.length;
    for (const line of frame.buffer.toString().trim().split("\n"))
      yield JSON.parse(line);
  }
}

export async function beginDshTurn(
  binary: string,
  id: string,
  mode: ReturnType<typeof dshPermissionMode>,
  createdMode?: ReturnType<typeof dshPermissionMode>,
) {
  const cursor = await logPath(binary, id).catch(() => undefined);
  const saved =
    (cursor &&
      (await sandboxMode(cursor.path, cursor.offset).catch(() => undefined))) ??
    createdMode;
  if (
    mode !== "danger-full-access" &&
    saved !== "read-only" &&
    !(saved === "workspace-write" && mode === "workspace-write")
  ) {
    throw new Error(
      "Cannot confirm the requested restrictions for this saved dsh session. Start a new chat to restrict access.",
    );
  }
  if (!cursor) return;
  const { path, offset } = cursor;
  return async () => {
    try {
      const length = (await stat(path)).size - offset;
      if (length <= 0 || length > 64 * 1024 * 1024) return;
      const bytes = await readRange(path, offset, length);
      return await dshTurnMetrics(rows(bytes, 64 * 1024 * 1024));
    } catch {
      // Missing, incomplete or newer logs must not fail a successful turn.
      return;
    }
  };
}

async function sandboxMode(path: string, size: number) {
  const header = await readRange(path, 0, Math.min(size, 65536));
  for await (const row of rows(header, 65536)) {
    if (row.type === "sandbox/mode") return row.data.mode;
    if (row.type === "turn/start") break;
  }
}

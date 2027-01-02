import {
  appendFileSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { zstdCompressSync } from "node:zlib";
import { expect, it } from "vitest";
import { beginDshTurn, dshPermissionMode } from "./dshLog";

it("maps access before creating the session", () => {
  expect(
    dshPermissionMode({ intent: "plan", runtimeMode: "full-access" }),
  ).toBe("read-only");
  expect(
    dshPermissionMode({ intent: "default", runtimeMode: "full-access" }),
  ).toBe("danger-full-access");
  expect(dshPermissionMode({ intent: "default", runtimeMode: "auto" })).toBe(
    "workspace-write",
  );
});

it("reads only the complete appended turn across zstd frames", async () => {
  const home = mkdtempSync(join(tmpdir(), "dsh-log-"));
  try {
    const binary = join(home, "dsh.cmd");
    writeFileSync(binary, 'set "DSH_HOME=' + home + '"');
    const id = "12345678-1234-1234-1234-123456789012";
    const dir = join(home, "sessions", "key", id);
    mkdirSync(dir, { recursive: true });
    const path = join(dir, "session.v4.jsonl.zstd");
    function append(...rows: unknown[]) {
      appendFileSync(
        path,
        zstdCompressSync(
          rows.map((row) => JSON.stringify(row)).join("\n") + "\n",
        ),
      );
    }
    append({ type: "session" });
    append({ type: "sandbox/mode", data: { mode: "danger-full-access" } });
    const start = { type: "turn/start", data: { turn: 2 } };
    const message = (time: number) => ({
      type: "assistant/message",
      data: {
        turn: 2,
        usage: {
          inputTokens: 2,
          outputTokens: 50,
          cacheReadTokens: 6,
          cacheWriteTokens: 2,
        },
        message: { source: { model: "flash" } },
        stream: [
          { time, chunk: { type: "block-start" } },
          { time: time + 400, chunk: { type: "finish" } },
        ],
      },
    });
    const end = { type: "turn/end", data: { turn: 2 } };
    append(start, message(1), end);
    await expect(beginDshTurn(binary, id, "read-only")).rejects.toThrow(
      "requested restrictions",
    );
    const finish = await beginDshTurn(binary, id, "danger-full-access");
    append(start, message(2000));
    append(message(12000), end);
    expect(await finish?.()).toEqual({
      resolvedModel: "flash",
      inputTokens: 4,
      outputTokens: 100,
      cacheReadTokens: 12,
      cacheWriteTokens: 4,
      cacheHitPercent: 60,
      timedOutputMs: 800,
      timedOutputTokens: 100,
    });
    const incomplete = await beginDshTurn(binary, id, "danger-full-access");
    append(start, message(1));
    expect(await incomplete?.()).toBeUndefined();
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

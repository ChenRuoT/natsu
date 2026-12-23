// Real-endpoint integration test: drives the actual adapter against an
// installed `dsh --profile acp` over stdio and spends a few cents of DeepSeek
// quota. Skipped unless DSH_REAL=1, DEEPSEEK_API_KEY is set, and DSH_ENTRY
// points at dsh's `lib/bin.js` (run with this Node). Never part of CI.
//
//   DSH_REAL=1 DSH_ENTRY=/path/to/@deepseek-ai/dsh/lib/bin.js \
//   DEEPSEEK_API_KEY=... npx vitest run src/integrations/harness/providers/dsh/dshReal.test.ts
//
// DSH_HOME defaults to a throwaway directory so a real dsh setup is untouched.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { HarnessEvent, SendTurnInput } from "../../core/types";

const ENTRY = process.env.DSH_ENTRY ?? "";
const REAL =
  process.env.DSH_REAL === "1" &&
  Boolean(process.env.DEEPSEEK_API_KEY) &&
  ENTRY !== "" &&
  existsSync(ENTRY);
const ARGS = ["--profile", "acp"];

const live = vi.hoisted(() => ({
  children: new Map<string, import("node:child_process").ChildProcess>(),
  listeners: new Map<string, (line: string) => void>(),
  exits: new Map<string, (code: number | null) => void>(),
  sent: [] as { key: string; method?: string }[],
  home: "",
}));

vi.mock("../../core/child", async () => {
  const { spawn } = await import("node:child_process");
  const readline = await import("node:readline");
  const { mkdirSync: mkdir, writeFileSync: writeFile } = await import("node:fs");
  const { tmpdir: tmp } = await import("node:os");
  const { join: joinPath } = await import("node:path");
  return {
    resolveDshBinary: async () => ({ path: process.execPath, args: ARGS }),
    harnessScratchDir: async () => {
      const dir = joinPath(tmp(), "natsu-harness-scratch");
      mkdir(dir, { recursive: true });
      return dir;
    },
    writeHarnessAttachment: async (name: string, data: string) => {
      const dir = joinPath(tmp(), "natsu-dsh-attachments");
      mkdir(dir, { recursive: true });
      const file = joinPath(dir, name);
      writeFile(file, Buffer.from(data, "base64"));
      return file;
    },
    spawnChild: async (id: string, _command: string, args: string[], cwd: string) => {
      const child = spawn(process.execPath, [ENTRY, ...args], {
        cwd,
        env: { ...process.env, DSH_HOME: live.home },
      });
      live.children.set(id, child);
      readline
        .createInterface({ input: child.stdout! })
        .on("line", (line) => live.listeners.get(id)?.(line));
      child.on("exit", (code) => live.exits.get(id)?.(code));
    },
    killChild: async (id: string) => {
      live.children.get(id)?.kill();
      live.children.delete(id);
    },
    writeChild: async (id: string, line: string) => {
      const child = live.children.get(id);
      if (!child?.stdin) throw new Error(`no child for ${id}`);
      live.sent.push({ key: id, method: (JSON.parse(line) as { method?: string }).method });
      await new Promise<void>((resolve, reject) =>
        child.stdin!.write(line + "\n", (error) => (error ? reject(error) : resolve())),
      );
    },
    watchChild: (
      id: string,
      onLine: (line: string) => void,
      onExit?: (code: number | null) => void,
    ) => {
      live.listeners.set(id, onLine);
      if (onExit) live.exits.set(id, onExit);
    },
    unwatchChild: (id: string) => {
      live.listeners.delete(id);
      live.exits.delete(id);
    },
  };
});

const dsh = await import("./dsh");
const { refreshDshCatalog } = await import("./dshCatalog");
const { generateDshSessionTitle } = await import("./dshText");
const { modelsFor } = await import("../../../../features/sessions/model/models");

const text = (events: HarnessEvent[]) =>
  events.flatMap((event) => (event.type === "message.delta" ? [event.text] : [])).join("");

describe.skipIf(!REAL)("dsh real endpoint", () => {
  let cwd = "";
  let providerSessionId = "";
  beforeAll(() => {
    live.home = process.env.DSH_HOME ?? mkdtempSync(join(tmpdir(), "natsu-dsh-home-"));
    cwd = mkdtempSync(join(tmpdir(), "natsu-dsh-cwd-"));
    writeFileSync(join(cwd, "hello.txt"), "blue heron\n");
    mkdirSync(join(tmpdir(), "natsu-harness-scratch"), { recursive: true });
  });

  const turn = (
    events: HarnessEvent[],
    prompt: string,
    extra: Partial<SendTurnInput> = {},
  ): SendTurnInput => ({
    sessionId: "real-thread",
    cwd,
    model: "dsh:default",
    text: prompt,
    runtimeMode: "supervised",
    onEvent: (event) => {
      events.push(event);
      if (event.type === "session.providerBound") providerSessionId = event.providerSessionId;
    },
    ...extra,
  });

  it("reads the live catalog", async () => {
    await refreshDshCatalog();
    expect(modelsFor("dsh").some((model) => model.id.startsWith("dsh:deepseek-official/"))).toBe(
      true,
    );
  }, 120_000);

  it("runs a turn that reads and writes in the workspace", async () => {
    const events: HarnessEvent[] = [];
    await dsh.sendDshTurn(
      turn(
        events,
        "Read hello.txt in the current directory, then create out.txt containing exactly the word done. Reply in one short sentence.",
        { modelSettings: { effort: "low" } },
      ),
    );
    const tools = events.filter((event) => event.type === "tool.updated");
    expect(tools.some((event) => event.kind === "read")).toBe(true);
    expect(tools.some((event) => event.kind === "edit")).toBe(true);
    expect(events).toContainEqual({ type: "message.completed" });
    expect(events.some((event) => event.type === "context")).toBe(true);
    expect(readFileSync(join(cwd, "out.txt"), "utf8").trim()).toBe("done");
    expect(providerSessionId).not.toBe("");
  }, 180_000);

  it("resumes the conversation in a fresh process", async () => {
    await dsh.stopDshSession("real-thread");
    live.sent.length = 0;
    const events: HarnessEvent[] = [];
    await dsh.sendDshTurn(
      turn(
        events,
        "Without using any tool: what file did you create earlier? Answer with just the file name.",
        { modelSettings: { effort: "off" } },
      ),
    );
    expect(live.sent.some((entry) => entry.method === "session/resume")).toBe(true);
    expect(live.sent.some((entry) => entry.method === "session/new")).toBe(false);
    expect(text(events)).toContain("out.txt");
  }, 180_000);

  it("cancels a running turn", async () => {
    const events: HarnessEvent[] = [];
    const running = dsh.sendDshTurn(
      turn(events, "Write a 600-word essay about rivers. Do not use tools."),
    );
    await new Promise((resolve) => setTimeout(resolve, 4_000));
    await dsh.cancelDshTurn("real-thread");
    await running;
    expect(live.sent.some((entry) => entry.method === "session/cancel")).toBe(true);
    expect(events.some((event) => event.type === "session.error")).toBe(false);
  }, 120_000);

  it("titles a session from the scratch directory", async () => {
    const title = await generateDshSessionTitle({
      sessionId: "real-thread",
      cwd,
      message: "Fix the login redirect loop after OAuth callback",
    });
    expect(title?.title.length ?? 0).toBeGreaterThan(0);
    await dsh.forgetDshSession("real-thread");
  }, 180_000);
});

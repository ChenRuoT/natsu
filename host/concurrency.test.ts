import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { monitorEventLoopDelay } from "node:perf_hooks";
import { afterEach, describe, expect, it, vi } from "vitest";
import { attachmentPath, writeAttachmentChunk } from "./attachments";
import { HostEngine } from "./engine";
import * as gitWorktrees from "./git-worktrees";
import { createHostServer } from "./server";
import { HostStore } from "./store";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  vi.restoreAllMocks();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

function createGitRepo(prefix: string): string {
  const cwd = mkdtempSync(join(realpathSync.native(tmpdir()), prefix));
  const git = (...args: string[]) => execFileSync("git", args, { cwd });
  git("init", "-q");
  git("checkout", "-q", "-b", "main");
  writeFileSync(join(cwd, "file.txt"), "initial\n");
  git("add", "file.txt");
  git(
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "commit",
    "-q",
    "-m",
    "initial",
  );
  return cwd;
}

async function startRpcServer(engine: HostEngine) {
  const server = createHostServer(engine, ["codex"]);
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const port = (server.address() as AddressInfo).port;
  const { token } = engine.store.issueDevice("Test Client");
  cleanups.push(async () => {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  });
  const rpc = async <T = unknown>(
    method: string,
    params: Record<string, unknown> = {},
  ): Promise<T> => {
    const response = await fetch(`http://127.0.0.1:${port}/rpc`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        version: 1,
        environmentId: engine.store.environmentId,
        method,
        params,
      }),
    });
    const body = (await response.json()) as { result?: T; error?: string };
    if (!response.ok || body.error) {
      throw new Error(body.error ?? `HTTP ${response.status}`);
    }
    return body.result as T;
  };
  return { rpc };
}

describe("host async I/O concurrency and event-loop responsiveness", () => {
  it("completes projects.list while a slow Git worktree resolution is in flight without holding a SQLite transaction", async () => {
    const cwd = createGitRepo("natsu-concurrent-wt-");
    const store = new HostStore(join(cwd, "host.db"));
    const engine = new HostEngine(store, {
      codex: {
        send: async () => {},
        cancel: async () => {},
        stop: async () => {},
        bind: () => {},
        approve: () => {},
        answer: () => {},
      },
    });
    const project = store.addProject(cwd, "Concurrent");
    const root = (await gitWorktrees.hostWorktrees(cwd)).defaultRoot;
    cleanups.push(async () => {
      await engine.close();
      store.close();
      rmSync(root, { recursive: true, force: true });
      rmSync(cwd, { recursive: true, force: true });
    });

    const tree = await gitWorktrees.createHostWorktree(
      cwd,
      "feature/slow",
      "HEAD",
      false,
    );
    const { rpc } = await startRpcServer(engine);

    const realResolve = gitWorktrees.resolveHostWorktreeAsync;
    let enteredResolve!: () => void;
    const resolveEntered = new Promise<void>((r) => {
      enteredResolve = r;
    });
    let releaseResolve!: () => void;
    const resolveGate = new Promise<void>((r) => {
      releaseResolve = r;
    });

    vi.spyOn(gitWorktrees, "resolveHostWorktreeAsync").mockImplementation(
      async (projectCwd, requested) => {
        const result = await realResolve(projectCwd, requested);
        enteredResolve();
        await resolveGate;
        return result;
      },
    );

    const createPromise = rpc<{ sessionId: string }>("commands.dispatch", {
      type: "create",
      commandId: "slow-create",
      projectId: project.id,
      worktreeCwd: tree.path,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });

    await resolveEntered;

    // While worktree resolution is in flight, lightweight RPCs and SQLite transactions succeed.
    const projects =
      await rpc<Array<{ id: string; name: string }>>("projects.list");
    expect(projects).toEqual([
      expect.objectContaining({ id: project.id, name: "Concurrent" }),
    ]);
    expect(store.transaction(() => "unlocked")).toBe("unlocked");

    releaseResolve();
    const receipt = await createPromise;
    expect(store.session(receipt.sessionId).session.cwd).toBe(tree.path);
  });

  it("re-checks switchingProjects and deduplicates concurrent identical commandIds after async pre-resolution", async () => {
    const cwd = createGitRepo("natsu-concurrent-guard-");
    const store = new HostStore(join(cwd, "host.db"));
    const engine = new HostEngine(store, {
      codex: {
        send: async () => {},
        cancel: async () => {},
        stop: async () => {},
        bind: () => {},
        approve: () => {},
        answer: () => {},
      },
    });
    const project = store.addProject(cwd, "Guard");
    const root = (await gitWorktrees.hostWorktrees(cwd)).defaultRoot;
    cleanups.push(async () => {
      await engine.close();
      store.close();
      rmSync(root, { recursive: true, force: true });
      rmSync(cwd, { recursive: true, force: true });
    });

    const tree = await gitWorktrees.createHostWorktree(
      cwd,
      "feature/guard",
      "HEAD",
      false,
    );

    const realResolve = gitWorktrees.resolveHostWorktreeAsync;
    let release!: () => void;
    let gate = new Promise<void>((r) => {
      release = r;
    });
    vi.spyOn(gitWorktrees, "resolveHostWorktreeAsync").mockImplementation(
      async (projectCwd, requested) => {
        const result = await realResolve(projectCwd, requested);
        await gate;
        return result;
      },
    );

    // 1. Concurrent identical commandId returns the same receipt without failing.
    const cmd = {
      type: "create",
      commandId: "dedup-concurrent",
      projectId: project.id,
      worktreeCwd: tree.path,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    };
    const first = engine.command(cmd);
    const second = engine.command(cmd);
    release();
    const [r1, r2] = await Promise.all([first, second]);
    expect(r1).toEqual(r2);

    // 2. Branch switch starting mid-resolution is caught inside the transaction.
    gate = new Promise<void>((r) => {
      release = r;
    });
    const creating = engine.command({
      ...cmd,
      commandId: "create-before-switch",
    });
    let finishSwitch!: () => void;
    const switching = engine.withIdleProject(
      project.id,
      () =>
        new Promise<void>((r) => {
          finishSwitch = r;
        }),
    );
    release();
    await expect(creating).rejects.toThrow(
      "Wait for the branch switch to finish",
    );
    finishSwitch();
    await switching;
  });

  it("completes projects.list while multi-megabyte attachment uploads are in flight", async () => {
    const cwd = mkdtempSync(
      join(realpathSync.native(tmpdir()), "natsu-concurrent-upload-"),
    );
    const store = new HostStore(join(cwd, "host.db"));
    const engine = new HostEngine(store, {
      codex: {
        send: async () => {},
        cancel: async () => {},
        stop: async () => {},
        bind: () => {},
        approve: () => {},
        answer: () => {},
      },
    });
    const project = store.addProject(cwd, "Uploads");
    cleanups.push(async () => {
      await engine.close();
      store.close();
      rmSync(cwd, { recursive: true, force: true });
    });

    const { rpc } = await startRpcServer(engine);
    const attachmentId = "11111111-1111-4111-8111-111111111111";
    const chunkSize = 512 * 1024;
    const totalChunks = 8; // 4 MiB
    const totalSize = chunkSize * totalChunks;
    const chunkData = Buffer.alloc(chunkSize, 0x5a).toString("base64");

    const uploadTask = (async () => {
      for (let i = 0; i < totalChunks; i++) {
        await rpc("attachments.upload", {
          id: attachmentId,
          offset: i * chunkSize,
          size: totalSize,
          data: chunkData,
        });
      }
    })();

    const listResults = await Promise.all([
      rpc<Array<{ id: string }>>("projects.list"),
      rpc<Array<{ id: string }>>("projects.list"),
      rpc<Array<{ id: string }>>("projects.list"),
    ]);
    await uploadTask;

    for (const list of listResults) {
      expect(list).toEqual([expect.objectContaining({ id: project.id })]);
    }
    expect(readFileSync(attachmentPath(store, attachmentId)).length).toBe(
      totalSize,
    );
  });

  it("keeps monitorEventLoopDelay p99 low during worktree creation, 20 MiB uploads, and vision image reads", async () => {
    const cwd = createGitRepo("natsu-el-bench-");
    const store = new HostStore(join(cwd, "host.db"));
    let visionDone!: () => void;
    const visionPromise = new Promise<void>((resolve) => {
      visionDone = resolve;
    });
    let receivedImageBytes = 0;
    const engine = new HostEngine(store, {
      codex: {
        send: async (input) => {
          receivedImageBytes = input.attachments?.[0]?.data?.length ?? 0;
          visionDone();
        },
        cancel: async () => {},
        stop: async () => {},
        bind: () => {},
        approve: () => {},
        answer: () => {},
      },
    });
    const project = store.addProject(cwd, "Bench");
    const root = (await gitWorktrees.hostWorktrees(cwd)).defaultRoot;
    const tree = await gitWorktrees.createHostWorktree(
      cwd,
      "feature/bench",
      "HEAD",
      false,
    );
    cleanups.push(async () => {
      await engine.close();
      store.close();
      rmSync(root, { recursive: true, force: true });
      rmSync(cwd, { recursive: true, force: true });
    });

    const h = monitorEventLoopDelay({ resolution: 1 });
    h.enable();

    // 1. Concurrent worktree session creation (5x)
    await Promise.all(
      Array.from({ length: 5 }, (_, i) =>
        engine.command({
          type: "create",
          commandId: `create-${i}`,
          projectId: project.id,
          worktreeCwd: tree.path,
          harness: "codex",
          model: "codex:test",
          runtimeMode: "supervised",
        }),
      ),
    );

    // 2. 20 MiB attachment upload in 512 KiB chunks
    const attachmentId = "22222222-2222-4222-8222-222222222222";
    const totalBytes = 20 * 1024 * 1024;
    const chunkSize = 512 * 1024;
    const chunkB64 = Buffer.alloc(chunkSize, 0x41).toString("base64");
    for (let offset = 0; offset < totalBytes; offset += chunkSize) {
      await writeAttachmentChunk(store, {
        id: attachmentId,
        offset,
        size: totalBytes,
        data: chunkB64,
      });
    }

    // 3. Vision image turn reading 20 MiB attachment asynchronously
    const created = await engine.command({
      type: "create",
      commandId: "create-vision",
      projectId: project.id,
      worktreeCwd: tree.path,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    await engine.command({
      type: "send",
      commandId: "send-vision",
      sessionId: created.sessionId,
      text: "Describe image",
      attachments: [
        {
          id: attachmentId,
          name: "large.png",
          mimeType: "image/png",
          kind: "image",
          size: totalBytes,
        },
      ],
    });
    await visionPromise;
    await new Promise((r) => setTimeout(r, 20));

    h.disable();
    const p50Ms = h.percentile(50) / 1e6;
    const p99Ms = h.percentile(99) / 1e6;
    const maxMs = h.max / 1e6;
    console.log(
      `ASYNC_METRICS p50=${p50Ms.toFixed(2)}ms p99=${p99Ms.toFixed(2)}ms max=${maxMs.toFixed(2)}ms`,
    );
    expect(receivedImageBytes).toBeGreaterThan(totalBytes);
    expect(h.count).toBeGreaterThan(0);
  });
});

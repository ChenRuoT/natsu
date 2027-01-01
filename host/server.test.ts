import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { request } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostChildBackend } from "./child-backend";
import { HostEngine } from "./engine";
import { createHostServer } from "./server";
import type { RemoteProvider } from "./shared/features/connections/model/protocol";
import { configureChildBackend } from "./shared/integrations/harness/core/child";
import type { SendTurnInput } from "./shared/integrations/harness/core/types";
import { HostStore } from "./store";
import { HOST_CONCURRENCY, MAX_DIFF_VERSION_FILES } from "./workspace";

const modelProbe = vi.hoisted(() => vi.fn());
const claudeModelProbe = vi.hoisted(() => vi.fn());
const workspaceSpies = vi.hoisted(() => ({
  hostFileDiff: vi.fn(),
  hostGitIndex: vi.fn(),
}));
const branchSpies = vi.hoisted(() => ({
  probeGitBranch: vi.fn(),
  actualProbeGitBranch: undefined as
    | ((cwd: string) => Promise<{ branch: string; missing: boolean }>)
    | undefined,
}));
vi.mock("./shared/integrations/harness/providers/codex/codexCatalog", () => ({
  discoverCodexModels: modelProbe,
}));
vi.mock("./branch-cache", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./branch-cache")>();
  branchSpies.actualProbeGitBranch = actual.probeGitBranch;
  branchSpies.probeGitBranch.mockImplementation(actual.probeGitBranch);
  return {
    ...actual,
    probeGitBranch: (...args: Parameters<typeof actual.probeGitBranch>) =>
      branchSpies.probeGitBranch(...args),
  };
});
vi.mock("./shared/integrations/harness/providers/claude/claudeCatalog", () => ({
  discoverClaudeModels: claudeModelProbe,
}));
vi.mock("./workspace", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./workspace")>();
  workspaceSpies.hostFileDiff.mockImplementation(actual.hostFileDiff);
  workspaceSpies.hostGitIndex.mockImplementation(actual.hostGitIndex);
  return {
    ...actual,
    hostFileDiff: (...args: Parameters<typeof actual.hostFileDiff>) =>
      workspaceSpies.hostFileDiff(...args),
    hostGitIndex: (...args: Parameters<typeof actual.hostGitIndex>) =>
      workspaceSpies.hostGitIndex(...args),
  };
});
// Catalog tests point the host at a stand-in provider CLI.
const binaries: { codex?: string; claude?: string } = {};
configureChildBackend(new HostChildBackend(binaries));

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  branchSpies.probeGitBranch.mockReset();
  if (branchSpies.actualProbeGitBranch) {
    branchSpies.probeGitBranch.mockImplementation(
      branchSpies.actualProbeGitBranch,
    );
  }
  for (const cleanup of cleanups.splice(0)) await cleanup();
});

async function setup(providers: RemoteProvider[] = ["codex"]) {
  const directory = mkdtempSync(join(tmpdir(), "natsu-server-test-"));
  const store = new HostStore(join(directory, "host.db"));
  let turn: SendTurnInput | undefined;
  let finish = () => {};
  const send = vi.fn((input: SendTurnInput) => {
    turn = input;
    return new Promise<void>((resolve) => {
      finish = resolve;
    });
  });
  const engine = new HostEngine(store, {
    codex: {
      send,
      stop: async () => finish(),
      cancel: async () => finish(),
      bind: () => {},
      approve: () => {},
      answer: () => {},
    },
  });
  // Follow production's canonicalization, including Windows 8.3 paths such
  // as RUNNER~1 in the CI runner's temporary directory.
  const project = await engine.openProject(directory);
  const server = createHostServer(engine, providers);
  try {
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", resolve);
    });
  } catch (error) {
    store.close();
    rmSync(directory, { recursive: true, force: true });
    throw error;
  }
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/rpc`;
  const first = store.issueDevice("Laptop");
  const second = store.issueDevice("Other computer");
  const call = async (
    method: string,
    params: unknown = {},
    token = first.token,
    overrides: Record<string, unknown> = {},
    headers: Record<string, string> = {},
  ) => {
    const response = await fetch(url, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, ...headers },
      body: JSON.stringify({
        version: 1,
        environmentId: store.environmentId,
        method,
        params,
        ...overrides,
      }),
    });
    return {
      status: response.status,
      value: (await response.json()) as { result?: any; error?: string },
    };
  };
  cleanups.push(async () => {
    await engine.close();
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  return {
    url,
    directory,
    engine,
    store,
    project,
    call,
    first,
    second,
    send,
    turn: () => turn!,
    finish: () => finish(),
  };
}

describe("remote host API", () => {
  it("rejects a credential revoked while its request body is arriving", async () => {
    const s = await setup();
    const authenticated = vi.spyOn(s.store, "authenticated");
    const body = JSON.stringify({
      version: 1,
      environmentId: s.store.environmentId,
      method: "commands.dispatch",
      params: {
        type: "create",
        commandId: "revoked-create",
        projectId: s.project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      },
    });
    let req: ReturnType<typeof request>;
    const response = new Promise<number | undefined>((resolve, reject) => {
      req = request(
        s.url,
        {
          method: "POST",
          headers: {
            Authorization: `Bearer ${s.first.token}`,
            "Content-Length": Buffer.byteLength(body),
          },
        },
        (res) => {
          res.resume();
          res.on("end", () => resolve(res.statusCode));
        },
      );
      req.on("error", reject);
      req.write(body.slice(0, 1));
    });
    await vi.waitFor(() => expect(authenticated).toHaveBeenCalledTimes(1));
    s.store.revokeToken(s.first.token);
    req!.end(body.slice(1));
    expect(await response).toBe(401);
    expect(s.store.summaries(s.project.id)).toEqual([]);
  });

  it("uploads an authenticated attachment and sends its host path to the provider", async () => {
    const s = await setup();
    const id = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    const upload = {
      id,
      offset: 0,
      size: 5,
      data: Buffer.from("hello").toString("base64"),
    };
    expect((await s.call("attachments.upload", upload, "invalid")).status).toBe(
      401,
    );
    expect((await s.call("attachments.upload", upload)).value.result).toEqual({
      offset: 5,
    });
    const created = await s.call("commands.dispatch", {
      type: "create",
      commandId: "upload-create",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const sessionId = created.value.result.sessionId;
    const sent = await s.call("commands.dispatch", {
      type: "send",
      commandId: "upload-send",
      sessionId,
      text: "Read this",
      attachments: [
        {
          id,
          name: "notes.txt",
          mimeType: "text/plain",
          kind: "file",
          size: 5,
        },
      ],
    });
    expect(sent.status).toBe(200);
    await vi.waitFor(() => expect(s.send).toHaveBeenCalledTimes(1));
    expect(s.turn().attachments?.[0].path).toContain(id);
    s.finish();
  });
  it("accepts an exact remote read only for the owning project and shares it with other devices", async () => {
    const s = await setup();
    const projectId = s.project.id;
    const { sessionId } = await s.engine.command({
      type: "create",
      commandId: "create",
      projectId,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    await s.engine.command({
      type: "send",
      commandId: "prompt",
      sessionId,
      text: "hello",
    });
    await vi.waitFor(() => expect(s.send).toHaveBeenCalledOnce());
    s.turn().onEvent({ type: "message.delta", text: "done" });
    s.finish();
    await vi.waitFor(() =>
      expect(s.store.session(sessionId).status).toBe("idle"),
    );
    const replyId = s.store.session(sessionId).unreadReplyId;
    expect(replyId).toBeTruthy();
    const receipt = { sessionId, replyId, projectId };
    expect(
      (await s.call("sessions.markRead", { ...receipt, projectId: "other" }))
        .value.error,
    ).toBeTruthy();
    expect(
      (await s.call("sessions.markRead", receipt, s.second.token)).value.result,
    ).toEqual({ changed: true });
    expect(
      (await s.call("sessions.list", { projectId })).value.result[0]
        .unreadReplyId,
    ).toBeNull();
    expect((await s.call("sessions.markRead", receipt)).value.result).toEqual({
      changed: false,
    });
  });
  it("applies card actions to the owning project and lists their saved state", async () => {
    const s = await setup();
    const create = await s.call("commands.dispatch", {
      type: "create",
      commandId: "card-session",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const sessionId = create.value.result.sessionId;
    const changed = await s.call("sessions.update", {
      projectId: s.project.id,
      sessionId,
      title: "Codex · Card title",
      pinned: true,
    });
    expect(changed.status).toBe(200);
    expect(
      (await s.call("sessions.list", { projectId: s.project.id })).value
        .result[0],
    ).toMatchObject({
      id: sessionId,
      title: "Codex · Card title",
      pinned: true,
      model: "codex:test",
    });
    expect(
      (
        await s.call("sessions.update", {
          projectId: "wrong-project",
          sessionId,
          archived: true,
        })
      ).status,
    ).not.toBe(200);
    expect(
      (
        await s.call("sessions.delete", {
          projectId: "wrong-project",
          sessionId,
        })
      ).status,
    ).not.toBe(200);
    expect(
      (
        await s.call("sessions.delete", {
          projectId: s.project.id,
          sessionId,
        })
      ).status,
    ).toBe(200);
    expect(
      (await s.call("sessions.list", { projectId: s.project.id })).value.result,
    ).toEqual([]);
  });

  it("lists, creates, and selects registered remote worktrees through RPC", async () => {
    const s = await setup();
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: s.project.cwd });
    git("init", "-q");
    git("config", "core.autocrlf", "false");
    git("checkout", "-q", "-b", "main");
    writeFileSync(join(s.project.cwd, ".gitignore"), "host.db*\n");
    writeFileSync(join(s.project.cwd, "file.txt"), "initial\n");
    git("add", ".gitignore", "file.txt");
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

    const branch = await s.call("git.createBranch", {
      projectId: s.project.id,
      branch: "feature",
    });
    expect(branch.value.result.current).toBe("feature");
    expect(
      (await s.call("git.switch", { projectId: s.project.id, branch: "main" }))
        .value.result.current,
    ).toBe("main");
    // Prime the allowed-root cache before creating a checkout.
    expect(
      (
        await s.call("workspace.run", {
          command: "list_dir",
          args: { path: s.project.cwd },
        })
      ).status,
    ).toBe(200);
    const created = await s.call("git.worktreeCreate", {
      projectId: s.project.id,
      branch: "feature",
      base: "HEAD",
      existing: true,
    });
    expect(created.status).toBe(200);
    const tree = created.value.result;
    cleanups.push(async () =>
      rmSync(join(s.project.cwd, "..", `${s.project.name}-worktrees`), {
        recursive: true,
        force: true,
      }),
    );
    expect(tree.branch).toBe("feature");
    expect(
      (
        await s.call("workspace.run", {
          command: "read_text_file",
          args: {
            path: join(tree.path, "file.txt"),
          },
        })
      ).value.result,
    ).toBe("initial\n");
    expect(
      (await s.call("git.worktrees", { projectId: s.project.id })).value.result
        .worktrees,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ path: tree.path, branch: "feature" }),
      ]),
    );

    const opened = await s.call("commands.dispatch", {
      type: "create",
      commandId: "in-worktree",
      projectId: s.project.id,
      worktreeCwd: tree.path,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(opened.status).toBe(200);
    expect(s.store.session(opened.value.result.sessionId).session.cwd).toBe(
      tree.path,
    );
    expect(
      (await s.call("sessions.list", { projectId: s.project.id })).value
        .result[0],
    ).toMatchObject({
      id: opened.value.result.sessionId,
      branch: "feature",
      worktreeCwd: tree.path,
      repo: s.project.name,
    });
    expect(
      (
        await s.call("commands.dispatch", {
          type: "create",
          commandId: "outside-worktree",
          projectId: s.project.id,
          worktreeCwd: tmpdir(),
          harness: "codex",
          model: "codex:test",
          runtimeMode: "supervised",
        })
      ).value.error,
    ).toContain("available worktree");

    writeFileSync(join(tree.path, "file.txt"), "changed\n");
    expect(
      (await s.call("git.diff", { projectId: s.project.id, cwd: tree.path }))
        .value.result,
    ).toContain("changed");
  });
  it("retries model discovery after a provider becomes available", async () => {
    const s = await setup();
    modelProbe.mockClear();
    modelProbe.mockRejectedValueOnce(new Error("Login required"));
    modelProbe.mockResolvedValueOnce([{ id: "codex:test", name: "Test" }]);
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const first = await s.call("models.list", { projectId: s.project.id });
      expect(first.value.result.errors.codex).toBe("Login required");
      vi.setSystemTime(Date.now() + 20_000);
      const second = await s.call("models.list", { projectId: s.project.id });
      expect(second.value.result.models.codex).toEqual([
        { id: "codex:test", name: "Test" },
      ]);
      expect(modelProbe).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
  it("isolates healthy provider caches from failing providers and short-caches errors", async () => {
    const s = await setup(["codex", "claude"]);
    modelProbe.mockClear();
    claudeModelProbe.mockClear();
    modelProbe.mockResolvedValue([{ id: "codex:ok", name: "Codex OK" }]);
    claudeModelProbe
      .mockRejectedValueOnce(new Error("Claude login required"))
      .mockRejectedValueOnce(new Error("Claude still signed out"))
      .mockResolvedValueOnce([{ id: "claude:ok", name: "Claude OK" }]);
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const first = await s.call("models.list", { projectId: s.project.id });
      expect(first.value.result).toEqual({
        models: { codex: [{ id: "codex:ok", name: "Codex OK" }] },
        errors: { claude: "Claude login required" },
      });
      expect(modelProbe).toHaveBeenCalledTimes(1);
      expect(claudeModelProbe).toHaveBeenCalledTimes(1);

      // Within the negative cache window, neither healthy nor failing provider re-probes.
      vi.setSystemTime(Date.now() + 10_000);
      const second = await s.call("models.list", { projectId: s.project.id });
      expect(second.value.result).toEqual({
        models: { codex: [{ id: "codex:ok", name: "Codex OK" }] },
        errors: { claude: "Claude login required" },
      });
      expect(modelProbe).toHaveBeenCalledTimes(1);
      expect(claudeModelProbe).toHaveBeenCalledTimes(1);

      // After the negative cache TTL expires, only the failing provider re-probes.
      vi.setSystemTime(Date.now() + 10_000);
      const third = await s.call("models.list", { projectId: s.project.id });
      expect(third.value.result).toEqual({
        models: { codex: [{ id: "codex:ok", name: "Codex OK" }] },
        errors: { claude: "Claude still signed out" },
      });
      expect(modelProbe).toHaveBeenCalledTimes(1);
      expect(claudeModelProbe).toHaveBeenCalledTimes(2);

      // Once the user logs in and the short TTL expires, the provider recovers while healthy stays cached.
      vi.setSystemTime(Date.now() + 20_000);
      const fourth = await s.call("models.list", { projectId: s.project.id });
      expect(fourth.value.result).toEqual({
        models: {
          codex: [{ id: "codex:ok", name: "Codex OK" }],
          claude: [{ id: "claude:ok", name: "Claude OK" }],
        },
        errors: {},
      });
      expect(modelProbe).toHaveBeenCalledTimes(1);
      expect(claudeModelProbe).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });
  it("deduplicates concurrent in-flight probes per provider", async () => {
    const s = await setup(["codex", "claude"]);
    modelProbe.mockClear();
    claudeModelProbe.mockClear();
    let resolveCodex!: (value: Array<{ id: string; name: string }>) => void;
    modelProbe.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveCodex = resolve;
        }),
    );
    claudeModelProbe.mockResolvedValueOnce([
      { id: "claude:ok", name: "Claude OK" },
    ]);
    const first = s.call("models.list", { projectId: s.project.id });
    const second = s.call("models.list", { projectId: s.project.id });
    await vi.waitFor(() => expect(modelProbe).toHaveBeenCalledTimes(1));
    resolveCodex([{ id: "codex:shared", name: "Shared" }]);
    const [r1, r2] = await Promise.all([first, second]);
    expect(r1.value.result).toEqual(r2.value.result);
    expect(r1.value.result.models.codex).toEqual([
      { id: "codex:shared", name: "Shared" },
    ]);
    expect(modelProbe).toHaveBeenCalledTimes(1);
    expect(claudeModelProbe).toHaveBeenCalledTimes(1);
  });
  it("advertises newer providers only to desktops that request them", async () => {
    const s = await setup(["codex", "cursor"]);
    expect(
      (await s.call("environment.describe")).value.result.providers,
    ).toEqual(["codex"]);
    expect(
      (
        await s.call("environment.describe", {
          supportedProviders: ["codex", "cursor"],
        })
      ).value.result.providers,
    ).toEqual(["codex", "cursor"]);
  });
  it("re-probes models after the provider CLI is updated", async () => {
    const s = await setup();
    cleanups.push(async () => {
      delete binaries.codex;
    });
    writeFileSync(join(s.directory, "codex-1"), "");
    writeFileSync(join(s.directory, "codex-2"), "");
    binaries.codex = join(s.directory, "codex-1");
    modelProbe.mockClear();
    modelProbe.mockResolvedValueOnce([{ id: "codex:old", name: "Old" }]);
    modelProbe.mockResolvedValueOnce([{ id: "codex:new", name: "New" }]);
    const list = async () =>
      (await s.call("models.list", { projectId: s.project.id })).value.result
        .models.codex;
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      expect(await list()).toEqual([{ id: "codex:old", name: "Old" }]);
      expect(await list()).toEqual([{ id: "codex:old", name: "Old" }]);
      binaries.codex = join(s.directory, "codex-2");
      vi.setSystemTime(Date.now() + 5_000);
      expect(await list()).toEqual([{ id: "codex:new", name: "New" }]);
    } finally {
      vi.useRealTimers();
    }
    expect(modelProbe).toHaveBeenCalledTimes(2);
  });
  it("invalidates only the provider whose binary realpath or mtime changed", async () => {
    const s = await setup(["codex", "claude"]);
    cleanups.push(async () => {
      delete binaries.codex;
      delete binaries.claude;
    });
    const codex1 = join(s.directory, "codex-1");
    const codex2 = join(s.directory, "codex-2");
    const claude1 = join(s.directory, "claude-1");
    writeFileSync(codex1, "");
    writeFileSync(codex2, "");
    writeFileSync(claude1, "");
    binaries.codex = codex1;
    binaries.claude = claude1;
    modelProbe.mockClear();
    claudeModelProbe.mockClear();
    modelProbe
      .mockResolvedValueOnce([{ id: "codex:v1", name: "Codex v1" }])
      .mockResolvedValueOnce([{ id: "codex:v2", name: "Codex v2" }])
      .mockResolvedValueOnce([{ id: "codex:v3", name: "Codex v3" }]);
    claudeModelProbe.mockResolvedValueOnce([
      { id: "claude:v1", name: "Claude v1" },
    ]);
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const first = await s.call("models.list", { projectId: s.project.id });
      expect(first.value.result.models).toEqual({
        codex: [{ id: "codex:v1", name: "Codex v1" }],
        claude: [{ id: "claude:v1", name: "Claude v1" }],
      });
      expect(modelProbe).toHaveBeenCalledTimes(1);
      expect(claudeModelProbe).toHaveBeenCalledTimes(1);

      // Update only codex binary mtime -> only codex re-probes after binary check TTL.
      const futureTime = new Date(Date.now() + 60_000);
      utimesSync(codex1, futureTime, futureTime);
      vi.setSystemTime(Date.now() + 5_000);
      const second = await s.call("models.list", { projectId: s.project.id });
      expect(second.value.result.models).toEqual({
        codex: [{ id: "codex:v2", name: "Codex v2" }],
        claude: [{ id: "claude:v1", name: "Claude v1" }],
      });
      expect(modelProbe).toHaveBeenCalledTimes(2);
      expect(claudeModelProbe).toHaveBeenCalledTimes(1);

      // Update only codex binary realpath -> only codex re-probes after binary check TTL.
      binaries.codex = codex2;
      vi.setSystemTime(Date.now() + 5_000);
      const third = await s.call("models.list", { projectId: s.project.id });
      expect(third.value.result.models).toEqual({
        codex: [{ id: "codex:v3", name: "Codex v3" }],
        claude: [{ id: "claude:v1", name: "Claude v1" }],
      });
      expect(modelProbe).toHaveBeenCalledTimes(3);
      expect(claudeModelProbe).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
  it("re-probes models once the catalog is five minutes old", async () => {
    const s = await setup();
    modelProbe.mockClear();
    modelProbe.mockResolvedValueOnce([{ id: "codex:old", name: "Old" }]);
    modelProbe.mockResolvedValueOnce([{ id: "codex:new", name: "New" }]);
    const list = async () =>
      (await s.call("models.list", { projectId: s.project.id })).value.result
        .models.codex;
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      expect(await list()).toEqual([{ id: "codex:old", name: "Old" }]);
      vi.setSystemTime(Date.now() + 4 * 60_000);
      expect(await list()).toEqual([{ id: "codex:old", name: "Old" }]);
      vi.setSystemTime(Date.now() + 60_000);
      expect(await list()).toEqual([{ id: "codex:new", name: "New" }]);
    } finally {
      vi.useRealTimers();
    }
    expect(modelProbe).toHaveBeenCalledTimes(2);
  });
  it("lets an authenticated desktop browse host folders without reading files", async () => {
    const s = await setup();
    mkdirSync(join(s.directory, "checkout"));
    writeFileSync(join(s.directory, "private.txt"), "secret");
    const listed = await s.call("projects.browse", { path: s.directory });
    expect(listed.status).toBe(200);
    expect(listed.value.result.entries).toEqual([
      { name: "checkout", path: join(s.directory, "checkout") },
    ]);
    expect(
      (await s.call("projects.browse", { path: s.directory }, "invalid"))
        .status,
    ).toBe(401);
  });
  it("allows a different client to recover work completed while the laptop was disconnected", async () => {
    const s = await setup();
    const create = await s.call("commands.dispatch", {
      type: "create",
      commandId: "create",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const id = create.value.result.sessionId;
    const command = {
      type: "send",
      commandId: "send",
      sessionId: id,
      text: "Work without this client",
    };
    await s.call("commands.dispatch", command);
    await vi.waitFor(() => expect(s.send).toHaveBeenCalledTimes(1));
    s.turn().onEvent({ type: "message.delta", text: "Finished on the host" });
    s.finish();
    await vi.waitFor(() => expect(s.store.session(id).status).toBe("idle"));
    const recovered = await s.call(
      "sessions.get",
      { sessionId: id },
      s.second.token,
    );
    expect(recovered.value.result.session.blocks.at(-1).text).toBe(
      "Finished on the host",
    );
    await s.call("commands.dispatch", command, s.second.token);
    expect(s.send).toHaveBeenCalledTimes(1);
  });

  it("rejects revoked devices, browser origins, and changed host identities", async () => {
    const s = await setup();
    expect((await s.call("environment.describe", {}, "invalid")).status).toBe(
      401,
    );
    expect(
      (
        await s.call(
          "environment.describe",
          {},
          s.first.token,
          {},
          { Origin: "https://untrusted.example" },
        )
      ).status,
    ).toBe(403);
    expect(
      (
        await s.call("projects.list", {}, s.first.token, {
          environmentId: "different-host",
        })
      ).value.error,
    ).toContain("identity changed");
    s.store.db.prepare("DELETE FROM devices WHERE id=?").run(s.first.id);
    expect((await s.call("environment.describe")).status).toBe(401);
    expect(
      (await s.call("environment.describe", {}, s.second.token)).status,
    ).toBe(200);
  });

  it("lets a desktop revoke only its own credential, keeping sessions", async () => {
    const s = await setup();
    const create = await s.call("commands.dispatch", {
      type: "create",
      commandId: "create",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const id = create.value.result.sessionId;
    expect((await s.call("devices.revokeSelf")).value.result).toEqual({
      revoked: true,
    });
    expect((await s.call("environment.describe")).status).toBe(401);
    const other = await s.call(
      "sessions.sync",
      { sessionId: id },
      s.second.token,
    );
    expect(other.value.result.value.session.id).toBe(id);
  });

  it("reads host files while rejecting traversal and symlink escapes", async () => {
    const s = await setup();
    writeFileSync(join(s.directory, "hello.txt"), "from host");
    expect(
      await s.call("files.read", {
        projectId: s.project.id,
        cwd: s.project.cwd,
        path: "hello.txt",
      }),
    ).toEqual({ status: 200, value: { result: "from host" } });
    expect(
      await s.call("files.write", {
        projectId: s.project.id,
        path: "hello.txt",
        expected: "from host",
        content: "edited",
      }),
    ).toEqual({ status: 200, value: { result: null } });
    expect(
      (
        await s.call("files.read", {
          projectId: s.project.id,
          path: "hello.txt",
        })
      ).value.result,
    ).toBe("edited");
    symlinkSync(
      tmpdir(),
      join(s.directory, "outside"),
      process.platform === "win32" ? "junction" : "dir",
    );
    expect(
      (await s.call("files.read", { projectId: s.project.id, path: "outside" }))
        .value.error,
    ).toContain("outside");
    const sibling = `${s.directory}-outside.txt`;
    writeFileSync(sibling, "must not be exposed");
    try {
      expect(
        (await s.call("files.read", { projectId: s.project.id, path: sibling }))
          .value.error,
      ).toContain("outside");
    } finally {
      rmSync(sibling);
    }
    expect(
      (await s.call("files.read", { projectId: s.project.id, path: ".." }))
        .value.error,
    ).toContain("outside");
  });

  it("answers this app's file commands inside host projects only", async () => {
    const s = await setup();
    const outside = mkdtempSync(join(tmpdir(), "natsu-outside-"));
    cleanups.push(async () =>
      rmSync(outside, { recursive: true, force: true }),
    );
    const checkout = join(s.directory, "checkout");
    mkdirSync(join(checkout, "src"), { recursive: true });
    writeFileSync(join(checkout, "src", "app.ts"), "before\n");
    const project = await s.engine.openProject(checkout);
    const root = project.cwd.replace(/\\/g, "/");
    const run = async (command: string, args: Record<string, unknown>) =>
      (await s.call("workspace.run", { command, args })).value;

    expect((await run("list_dir", { path: root })).result).toEqual([
      { name: "src", path: `${root}/src`, isDir: true, ignored: false },
    ]);
    expect(
      (await run("read_text_file", { path: `${root}/src/app.ts` })).result,
    ).toBe("before\n");
    expect(
      (await run("read_binary_file", { path: `${root}/src/app.ts` })).result,
    ).toBe(Buffer.from("before\n").toString("base64"));
    await run("write_text_file", {
      path: `${root}/src/app.ts`,
      content: "after\n",
    });
    expect(
      (await run("read_text_file", { path: `${root}/src/app.ts` })).result,
    ).toBe("after\n");
    const [stat] = (
      await run("stat_files", { paths: [`${root}/src/app.ts`, `${root}/nope`] })
    ).result;
    expect(stat).toMatchObject({ path: `${root}/src/app.ts` });
    expect(typeof stat.mtimeMs).toBe("number");

    expect(
      (
        await run("create_path", {
          parent: root,
          name: "docs/a.md",
          isDir: false,
        })
      ).result,
    ).toBe(`${root}/docs/a.md`);
    expect(
      (
        await run("create_path", {
          parent: root,
          name: "docs/a.md",
          isDir: false,
        })
      ).error,
    ).toContain("already exists");
    expect(
      (await run("rename_path", { path: `${root}/docs/a.md`, name: "b.md" }))
        .result,
    ).toBe(`${root}/docs/b.md`);
    expect(
      (
        await run("copy_path", {
          from: `${root}/docs/b.md`,
          destParent: `${root}/docs`,
        })
      ).result,
    ).toBe(`${root}/docs/b copy.md`);
    expect(
      (
        await run("move_path", {
          from: `${root}/docs/b.md`,
          destParent: `${root}/src`,
        })
      ).result,
    ).toBe(`${root}/src/b.md`);
    await run("delete_path", { path: `${root}/docs` });
    expect(
      (await run("list_project_files", { cwd: root })).result
        .map((file: { relative: string }) => file.relative)
        .sort(),
    ).toEqual(["src/app.ts", "src/b.md"]);
    expect(
      (await s.call("files.index", { projectId: project.id, cwd: root })).value
        .result,
    ).toEqual(["src/app.ts", "src/b.md"]);

    const refresh = { projectId: project.id, cwd: root, refresh: true };
    writeFileSync(join(root, "fresh.ts"), "");
    expect((await s.call("files.index", refresh)).value.result).toContain(
      "fresh.ts",
    );
    rmSync(join(root, "fresh.ts"));
    expect(
      (await s.call("files.search", { ...refresh, query: "fresh" })).value
        .result,
    ).toEqual([]);
    writeFileSync(join(root, "fresh.ts"), "");
    expect(
      (await run("list_project_files", { cwd: root, refresh: true })).result,
    ).toContainEqual(expect.objectContaining({ relative: "fresh.ts" }));
    rmSync(join(root, "fresh.ts"));

    const git = (...args: string[]) => execFileSync("git", args, { cwd: root });
    git("init", "-q");
    git("config", "user.name", "Host Test");
    git("config", "user.email", "host@example.test");
    git("add", "src");
    git("commit", "-qm", "initial");
    writeFileSync(join(root, "src", "app.ts"), "changed\n");
    expect(
      (
        await run("search_project", {
          options: { cwd: root, query: "changed" },
        })
      ).result.matches,
    ).toContainEqual(
      expect.objectContaining({
        path: `${root}/src/app.ts`,
        relative: "src/app.ts",
        line: 1,
      }),
    );
    const gitIndex = (await run("git_diff_index", { cwd: root })).result;
    expect(gitIndex.files).toContainEqual(
      expect.objectContaining({
        path: "src/app.ts",
        relative: "src/app.ts",
        unstaged: true,
      }),
    );
    expect(
      (
        await run("git_file_diff", {
          cwd: root,
          relative: "src/app.ts",
          staged: false,
        })
      ).result,
    ).toMatchObject({ original: "after\n", current: "changed\n" });
    await run("git_stage_file", { cwd: root, relative: "src/app.ts" });
    expect(
      (await run("git_diff_index", { cwd: root })).result.files,
    ).toContainEqual(
      expect.objectContaining({ relative: "src/app.ts", staged: true }),
    );
    const history = (await run("git_history", { cwd: root, limit: 10 })).result;
    expect(history.commits[0]).toMatchObject({
      subject: "initial",
      head: true,
    });
    expect(history.commits[0].timestamp).toBeLessThan(10_000_000_000);
    expect(
      (await run("git_commit_files", { cwd: root, sha: history.head })).result,
    ).toContainEqual(
      expect.objectContaining({ relative: "src/app.ts", additions: 1 }),
    );
    expect(
      (
        await run("git_commit_file_diff", {
          cwd: root,
          sha: history.head,
          relative: "src/app.ts",
        })
      ).result,
    ).toMatchObject({ original: "", current: "after\n", status: "added" });
    expect(
      (await run("git_worktrees", { cwd: root })).result.worktrees,
    ).toContainEqual(
      expect.objectContaining({ path: project.cwd, isMain: true }),
    );

    for (const path of [outside, `${root}/../outside`, `${root}/.git/config`])
      expect((await run("read_text_file", { path })).error).toBeTruthy();
    expect(
      (await run("write_text_file", { path: join(outside, "x"), content: "x" }))
        .error,
    ).toContain("outside");
    expect((await run("delete_path", { path: root })).error).toBeTruthy();
    expect((await run("rm_rf", { path: root })).error).toContain("Unsupported");
  });

  it("browses and commits changes in the host checkout", async () => {
    const s = await setup();
    const checkout = join(s.directory, "checkout");
    mkdirSync(checkout);
    const project = await s.engine.openProject(checkout);
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: checkout });
    git("init", "-q");
    git("config", "user.name", "Host Test");
    git("config", "user.email", "host@example.test");
    mkdirSync(join(checkout, "src"));
    writeFileSync(join(checkout, "src", "app.ts"), "before\n");
    git("add", "--", ".");
    git("commit", "-qm", "initial");
    writeFileSync(join(checkout, "src", "app.ts"), "after\n");
    writeFileSync(join(checkout, "new.ts"), "new\n");

    const root = await s.call("files.list", {
      projectId: project.id,
      path: "",
    });
    expect(root.status).toBe(200);
    expect(root.value.result).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ name: "src", isDir: true }),
        expect.objectContaining({ name: "new.ts", isDir: false }),
      ]),
    );
    expect(
      (
        await s.call("files.search", {
          projectId: project.id,
          query: "app",
        })
      ).value.result,
    ).toEqual([expect.objectContaining({ path: "src/app.ts" })]);
    expect(
      (
        await s.call("files.searchContent", {
          projectId: project.id,
          query: "after",
        })
      ).value.result,
    ).toMatchObject({
      matches: [expect.objectContaining({ relative: "src/app.ts", line: 1 })],
      truncated: false,
    });
    expect(
      (await s.call("files.list", { projectId: project.id, path: "src" })).value
        .result[0].name,
    ).toBe("app.ts");
    expect(
      (await s.call("files.list", { projectId: project.id, path: ".." })).value
        .error,
    ).toContain("outside");
    expect(
      (
        await s.call("files.list", {
          projectId: project.id,
          cwd: s.directory,
          path: "",
        })
      ).value.error,
    ).toContain("worktree");

    const index = await s.call("git.index", { projectId: project.id });
    expect(index.value.result.files).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          relative: "src/app.ts",
          status: "modified",
          unstaged: true,
        }),
        expect.objectContaining({
          relative: "new.ts",
          status: "untracked",
          unstaged: true,
        }),
      ]),
    );
    const diff = await s.call("git.fileDiff", {
      projectId: project.id,
      path: "src/app.ts",
      staged: false,
    });
    expect(diff.value.result).toMatchObject({
      original: "before\n",
      current: "after\n",
    });
    expect(
      (
        await s.call("git.action", {
          projectId: project.id,
          action: "stage",
          path: "../escape",
        })
      ).value.error,
    ).toContain("outside");
    expect(
      (
        await s.call("git.action", {
          projectId: project.id,
          action: "stageContents",
          path: "src/app.ts",
          content: "selected\n",
        })
      ).status,
    ).toBe(200);
    expect(
      (
        await s.call("git.fileDiff", {
          projectId: project.id,
          path: "src/app.ts",
          staged: true,
        })
      ).value.result.current,
    ).toBe("selected\n");
    expect(
      (
        await s.call("git.action", {
          projectId: project.id,
          action: "stageAll",
        })
      ).status,
    ).toBe(200);
    const staged = await s.call("git.index", { projectId: project.id });
    expect(
      staged.value.result.files.every(
        (file: { staged: boolean }) => file.staged,
      ),
    ).toBe(true);
    expect(
      (
        await s.call("git.action", {
          projectId: project.id,
          action: "commit",
          message: "remote commit",
        })
      ).status,
    ).toBe(200);
    expect(
      (await s.call("git.index", { projectId: project.id })).value.result.files,
    ).toEqual([]);
  });

  it("computes git_file_diff_versions in one batch without calling hostFileDiff or hostGitIndex", async () => {
    const s = await setup();
    const checkout = join(s.directory, "versions-checkout");
    mkdirSync(checkout);
    const project = await s.engine.openProject(checkout);
    const root = project.cwd;
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: checkout });
    git("init", "-q");
    git("config", "user.name", "Host Test");
    git("config", "user.email", "host@example.test");
    writeFileSync(join(checkout, "a.txt"), "base\n");
    writeFileSync(join(checkout, "b.txt"), "base\n");
    writeFileSync(join(checkout, "del.txt"), "gone\n");
    git("add", "--", ".");
    git("commit", "-qm", "initial");

    writeFileSync(join(checkout, "a.txt"), "stage\n");
    git("add", "a.txt");
    writeFileSync(join(checkout, "a.txt"), "work1\n");
    writeFileSync(join(checkout, "b.txt"), "other\n");
    writeFileSync(join(checkout, "untracked.txt"), "new\n");
    rmSync(join(checkout, "del.txt"));

    const run = async (command: string, args: Record<string, unknown>) =>
      (await s.call("workspace.run", { command, args })).value;

    const index = (await run("git_diff_files", { cwd: root })).result;
    const snapshotFiles = index.files.map(
      (file: { relative: string; staged: boolean; unstaged: boolean }) => ({
        relative: file.relative,
        staged: file.staged,
        unstaged: file.unstaged,
      }),
    );

    workspaceSpies.hostFileDiff.mockClear();
    workspaceSpies.hostGitIndex.mockClear();

    const first = (
      await run("git_file_diff_versions", {
        cwd: root,
        head: index.head,
        files: snapshotFiles,
      })
    ).result;

    expect(workspaceSpies.hostFileDiff).not.toHaveBeenCalled();
    expect(workspaceSpies.hostGitIndex).not.toHaveBeenCalled();
    expect(first["staged:a.txt"].head).toBe(index.head);
    expect(first["staged:a.txt"].disk).toBeNull();
    expect(first["staged:a.txt"].index).toBeTruthy();
    expect(first["unstaged:a.txt"].disk).not.toBeNull();
    expect(first["unstaged:a.txt"].disk.len).toBe(6);
    expect(typeof first["unstaged:a.txt"].disk.modifiedNs).toBe("string");
    if (process.platform !== "win32") {
      expect(typeof first["unstaged:a.txt"].disk.dev).toBe("number");
      expect(typeof first["unstaged:a.txt"].disk.ino).toBe("number");
      expect(typeof first["unstaged:a.txt"].disk.ctime).toBe("number");
      expect(typeof first["unstaged:a.txt"].disk.ctimeNsec).toBe("number");
    }
    expect(first["unstaged:untracked.txt"].index).toBe("");
    expect(first["unstaged:untracked.txt"].disk).not.toBeNull();
    expect(first["unstaged:del.txt"].disk).toBeNull();
    expect(first["unstaged:del.txt"].index).toBeTruthy();

    // Equal-line-count unstaged edit invalidates only unstaged:a.txt.
    await new Promise((resolve) => setTimeout(resolve, 20));
    writeFileSync(join(checkout, "a.txt"), "work2\n");
    const edited = (
      await run("git_file_diff_versions", {
        cwd: root,
        head: index.head,
        files: snapshotFiles,
      })
    ).result;
    expect(edited["unstaged:a.txt"]).not.toEqual(first["unstaged:a.txt"]);
    expect(edited["staged:a.txt"]).toEqual(first["staged:a.txt"]);
    expect(edited["unstaged:b.txt"]).toEqual(first["unstaged:b.txt"]);

    // Staging a.txt updates the index OID, invalidating staged:a.txt and unstaged:a.txt.
    git("add", "a.txt");
    const staged = (
      await run("git_file_diff_versions", {
        cwd: root,
        head: index.head,
        files: snapshotFiles,
      })
    ).result;
    expect(staged["staged:a.txt"]).not.toEqual(edited["staged:a.txt"]);
    expect(staged["unstaged:a.txt"]).not.toEqual(edited["unstaged:a.txt"]);
    expect(staged["unstaged:b.txt"]).toEqual(edited["unstaged:b.txt"]);
    expect(workspaceSpies.hostFileDiff).not.toHaveBeenCalled();
    expect(workspaceSpies.hostGitIndex).not.toHaveBeenCalled();

    // Path traversal is rejected before stat.
    expect(
      (
        await run("git_file_diff_versions", {
          cwd: root,
          head: index.head,
          files: [{ relative: "../escape", staged: false, unstaged: true }],
        })
      ).error,
    ).toContain("outside");
    expect(
      (
        await run("git_file_diff_versions", {
          cwd: root,
          head: index.head,
          files: [{ relative: ".git/config", staged: false, unstaged: true }],
        })
      ).error,
    ).toContain("outside");
  });

  it("never looks outside the project for git_file_diff_versions", async () => {
    const s = await setup();
    const checkout = join(s.directory, "linked-checkout");
    const outside = join(s.directory, "outside");
    mkdirSync(join(checkout, "inside"), { recursive: true });
    mkdirSync(outside);
    writeFileSync(join(outside, "secret.txt"), "x".repeat(12_345));
    writeFileSync(join(checkout, "inside", "own.txt"), "own\n");
    const project = await s.engine.openProject(checkout);
    execFileSync("git", ["init", "-q"], { cwd: checkout });
    // A junction needs no extra rights on Windows; elsewhere it is a symlink.
    symlinkSync(outside, join(checkout, "external"), "junction");
    symlinkSync(join(checkout, "inside"), join(checkout, "near"), "junction");
    const versions = async (relative: string) =>
      (
        await s.call("workspace.run", {
          command: "git_file_diff_versions",
          args: {
            cwd: project.cwd,
            head: null,
            files: [{ relative, staged: false, unstaged: true }],
          },
        })
      ).value;

    // A file behind the link is refused, and a missing one looks the same.
    for (const name of ["secret.txt", "missing.txt", "no/such/folder.txt"]) {
      const refused = await versions(`external/${name}`);
      expect(refused.error).toContain("outside");
      expect(refused.result).toBeUndefined();
    }
    // The link itself belongs to the project, what it leads to does not.
    const link = (await versions("external")).result["unstaged:external"].disk;
    writeFileSync(join(outside, "another.txt"), "changes the folder\n");
    utimesSync(outside, new Date(1_000_000), new Date(1_000_000));
    expect(link).not.toBeNull();
    expect(
      (await versions("external")).result["unstaged:external"].disk,
    ).toEqual(link);
    if (process.platform !== "win32") {
      symlinkSync(join(outside, "secret.txt"), join(checkout, "file-link"));
      const file = (await versions("file-link")).result["unstaged:file-link"];
      expect(file.disk.len).not.toBe(12_345);
    }

    // Links within the project and missing files work as before.
    expect(
      (await versions("near/own.txt")).result["unstaged:near/own.txt"].disk.len,
    ).toBe(4);
    for (const name of ["gone.txt", "gone/deep/file.txt", "inside/own.txt/x"])
      expect((await versions(name)).result[`unstaged:${name}`].disk).toBeNull();
  });

  it("limits how many files one git_file_diff_versions request may name", async () => {
    const s = await setup();
    const checkout = join(s.directory, "many-files");
    mkdirSync(checkout);
    const project = await s.engine.openProject(checkout);
    execFileSync("git", ["init", "-q"], { cwd: checkout });
    const run = async (count: number) =>
      (
        await s.call("workspace.run", {
          command: "git_file_diff_versions",
          args: {
            cwd: project.cwd,
            head: null,
            files: Array.from({ length: count }, (_, i) => ({
              relative: `file-${i}.txt`,
              staged: false,
              unstaged: true,
            })),
          },
        })
      ).value;
    expect(
      Object.keys((await run(MAX_DIFF_VERSION_FILES)).result),
    ).toHaveLength(MAX_DIFF_VERSION_FILES);
    expect((await run(MAX_DIFF_VERSION_FILES + 1)).error).toContain(
      "Too many files",
    );
  });

  it("supports git_file_diff_versions on repositories with only untracked files", async () => {
    const s = await setup();
    const checkout = join(s.directory, "untracked-only");
    mkdirSync(checkout);
    const project = await s.engine.openProject(checkout);
    execFileSync("git", ["init", "-q"], { cwd: checkout });
    writeFileSync(join(checkout, "new.txt"), "hello\n");

    const res = (
      await s.call("workspace.run", {
        command: "git_file_diff_versions",
        args: {
          cwd: project.cwd,
          head: null,
          files: [{ relative: "new.txt", staged: false, unstaged: true }],
        },
      })
    ).value;
    expect(res.error).toBeUndefined();
    expect(res.result["unstaged:new.txt"]).toMatchObject({
      index: "",
      head: null,
      disk: expect.objectContaining({ len: 6 }),
    });
  });

  it("reduces RPC count from 2*F to 1 and lowers latency on 25 changed files", async () => {
    const s = await setup();
    const checkout = join(s.directory, "bench-checkout");
    mkdirSync(checkout);
    const project = await s.engine.openProject(checkout);
    const root = project.cwd;
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: checkout });
    git("init", "-q");
    git("config", "user.name", "Host Test");
    git("config", "user.email", "host@example.test");

    const fileCount = 25;
    for (let i = 0; i < fileCount; i++) {
      writeFileSync(join(checkout, `file-${i}.txt`), `base-${i}\n`);
    }
    git("add", "--", ".");
    git("commit", "-qm", "initial");

    // Modify every file on both staged and unstaged sides (2 * F = 50 diff sides).
    for (let i = 0; i < fileCount; i++) {
      writeFileSync(join(checkout, `file-${i}.txt`), `staged-${i}\n`);
    }
    git("add", "--", ".");
    for (let i = 0; i < fileCount; i++) {
      writeFileSync(join(checkout, `file-${i}.txt`), `unstaged-${i}\n`);
    }

    const index = (
      await s.call("workspace.run", {
        command: "git_diff_files",
        args: { cwd: root },
      })
    ).value.result;
    const snapshotFiles = index.files.map(
      (file: { relative: string; staged: boolean; unstaged: boolean }) => ({
        relative: file.relative,
        staged: file.staged,
        unstaged: file.unstaged,
      }),
    );

    // Before: sequential git_file_diff per changed file and side (2 * F RPCs).
    let sequentialRpcs = 0;
    const beforeStart = performance.now();
    for (const file of snapshotFiles) {
      for (const staged of [true, false]) {
        sequentialRpcs++;
        const res = await s.call("workspace.run", {
          command: "git_file_diff",
          args: { cwd: root, relative: file.relative, staged },
        });
        expect(res.status).toBe(200);
      }
    }
    const beforeMs = performance.now() - beforeStart;

    // After: single batch git_file_diff_versions RPC.
    workspaceSpies.hostFileDiff.mockClear();
    workspaceSpies.hostGitIndex.mockClear();
    let batchRpcs = 0;
    const afterStart = performance.now();
    batchRpcs++;
    const batchRes = await s.call("workspace.run", {
      command: "git_file_diff_versions",
      args: { cwd: root, head: index.head, files: snapshotFiles },
    });
    const afterMs = performance.now() - afterStart;

    expect(batchRes.status).toBe(200);
    expect(Object.keys(batchRes.value.result)).toHaveLength(fileCount * 2);
    expect(sequentialRpcs).toBe(fileCount * 2);
    expect(batchRpcs).toBe(1);
    expect(workspaceSpies.hostFileDiff).not.toHaveBeenCalled();
    expect(workspaceSpies.hostGitIndex).not.toHaveBeenCalled();
    expect(afterMs).toBeLessThan(beforeMs);
  });

  it("caches active session branches within TTL and refreshes after git.switch", async () => {
    const s = await setup();
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: s.project.cwd });
    git("init", "-q");
    git("checkout", "-q", "-b", "main");
    writeFileSync(join(s.project.cwd, ".gitignore"), "host.db*\n");
    writeFileSync(join(s.project.cwd, "file.txt"), "initial\n");
    git("add", ".gitignore", "file.txt");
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

    const created = await s.call("commands.dispatch", {
      type: "create",
      commandId: "ttl-session",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(created.status).toBe(200);

    branchSpies.probeGitBranch.mockClear();
    const first = await s.call("sessions.list", { projectId: s.project.id });
    const second = await s.call("sessions.list", { projectId: s.project.id });
    expect(first.status).toBe(200);
    expect(second.status).toBe(200);
    expect(first.value.result[0].branch).toBe("main");
    expect(second.value.result[0].branch).toBe("main");
    expect(branchSpies.probeGitBranch).toHaveBeenCalledTimes(1);

    // Switching branches via RPC invalidates the cached entry immediately.
    const createdBranch = await s.call("git.createBranch", {
      projectId: s.project.id,
      branch: "feature/cached",
    });
    expect(createdBranch.status).toBe(200);
    const afterSwitch = await s.call("sessions.list", {
      projectId: s.project.id,
    });
    expect(afterSwitch.value.result[0].branch).toBe("feature/cached");
    expect(branchSpies.probeGitBranch).toHaveBeenCalledTimes(2);
  });

  it("deduplicates concurrent in-flight branch lookups for the same cwd", async () => {
    const s = await setup();
    const created = await s.call("commands.dispatch", {
      type: "create",
      commandId: "inflight-session",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(created.status).toBe(200);

    let releaseProbe!: () => void;
    const probeGate = new Promise<void>((resolve) => {
      releaseProbe = resolve;
    });
    let startedProbe!: () => void;
    const probeStarted = new Promise<void>((resolve) => {
      startedProbe = resolve;
    });

    branchSpies.probeGitBranch.mockClear();
    branchSpies.probeGitBranch.mockImplementation(async () => {
      startedProbe();
      await probeGate;
      return { branch: "shared-branch", missing: false };
    });

    const req1 = s.call("sessions.list", { projectId: s.project.id });
    await probeStarted;
    const req2 = s.call("sessions.list", { projectId: s.project.id });
    const req3 = s.call("sessions.list", { projectId: s.project.id });
    releaseProbe();

    const [res1, res2, res3] = await Promise.all([req1, req2, req3]);
    expect(res1.value.result[0].branch).toBe("shared-branch");
    expect(res2.value.result[0].branch).toBe("shared-branch");
    expect(res3.value.result[0].branch).toBe("shared-branch");
    expect(branchSpies.probeGitBranch).toHaveBeenCalledTimes(1);
  });

  it("skips git branch probes for cwds unique to archived sessions", async () => {
    const s = await setup();
    const git = (...args: string[]) =>
      execFileSync("git", args, { cwd: s.project.cwd });
    git("init", "-q");
    git("checkout", "-q", "-b", "main");
    writeFileSync(join(s.project.cwd, ".gitignore"), "host.db*\n");
    writeFileSync(join(s.project.cwd, "file.txt"), "initial\n");
    git("add", ".gitignore", "file.txt");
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

    const wt = await s.call("git.worktreeCreate", {
      projectId: s.project.id,
      branch: "archived-only",
      base: "HEAD",
      existing: false,
    });
    expect(wt.status).toBe(200);
    const archivedTreePath = wt.value.result.path as string;
    cleanups.push(async () =>
      rmSync(join(s.project.cwd, "..", `${s.project.name}-worktrees`), {
        recursive: true,
        force: true,
      }),
    );

    const active = await s.call("commands.dispatch", {
      type: "create",
      commandId: "active-session",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    const archived = await s.call("commands.dispatch", {
      type: "create",
      commandId: "archived-session",
      projectId: s.project.id,
      worktreeCwd: archivedTreePath,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(active.status).toBe(200);
    expect(archived.status).toBe(200);

    const updated = await s.call("sessions.update", {
      projectId: s.project.id,
      sessionId: archived.value.result.sessionId,
      archived: true,
    });
    expect(updated.status).toBe(200);

    branchSpies.probeGitBranch.mockClear();
    const listed = await s.call("sessions.list", { projectId: s.project.id });
    expect(listed.status).toBe(200);

    const probedCwds = branchSpies.probeGitBranch.mock.calls.map(
      (args) => args[0],
    );
    expect(probedCwds).toEqual([s.project.cwd]);
    const activeSummary = listed.value.result.find(
      (item: { id: string }) => item.id === active.value.result.sessionId,
    );
    const archivedSummary = listed.value.result.find(
      (item: { id: string }) => item.id === archived.value.result.sessionId,
    );
    expect(activeSummary.branch).toBe("main");
    expect(archivedSummary.branch).toBeUndefined();
  });

  it("bounds concurrent git branch probes to HOST_CONCURRENCY", async () => {
    const s = await setup();
    const totalPaths = HOST_CONCURRENCY + 4;
    for (let i = 0; i < totalPaths; i++) {
      const dir = join(s.directory, `wt-${i}`);
      mkdirSync(dir);
      const created = await s.call("commands.dispatch", {
        type: "create",
        commandId: `bounded-session-${i}`,
        projectId: s.project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      });
      expect(created.status).toBe(200);
      const saved = s.store.session(created.value.result.sessionId);
      s.store.save(
        {
          ...saved,
          revision: saved.revision + 1,
          session: { ...saved.session, cwd: dir },
        },
        { type: "test" },
      );
    }

    let inFlight = 0;
    let peakInFlight = 0;
    branchSpies.probeGitBranch.mockClear();
    branchSpies.probeGitBranch.mockImplementation(async (cwd: string) => {
      inFlight++;
      peakInFlight = Math.max(peakInFlight, inFlight);
      await new Promise((resolve) => setTimeout(resolve, 25));
      inFlight--;
      return { branch: `branch-${cwd.split(/[\\/]/).at(-1)}`, missing: false };
    });

    const [first, second] = await Promise.all([
      s.call("sessions.list", { projectId: s.project.id }),
      s.call("sessions.list", { projectId: s.project.id }),
    ]);
    expect(first.status).toBe(200);
    expect(second.status).toBe(200);
    expect(first.value.result).toHaveLength(totalPaths);
    expect(peakInFlight).toBeLessThanOrEqual(HOST_CONCURRENCY);
    expect(peakInFlight).toBe(HOST_CONCURRENCY);
    expect(branchSpies.probeGitBranch).toHaveBeenCalledTimes(totalPaths);
  });

  it("negative-caches deleted worktree directories within TTL", async () => {
    const s = await setup();
    const deletedDir = join(s.directory, "deleted-worktree");
    mkdirSync(deletedDir);
    const created = await s.call("commands.dispatch", {
      type: "create",
      commandId: "deleted-wt-session",
      projectId: s.project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(created.status).toBe(200);
    const saved = s.store.session(created.value.result.sessionId);
    s.store.save(
      {
        ...saved,
        revision: saved.revision + 1,
        session: { ...saved.session, cwd: deletedDir },
      },
      { type: "test" },
    );
    rmSync(deletedDir, { recursive: true, force: true });

    branchSpies.probeGitBranch.mockClear();
    const first = await s.call("sessions.list", { projectId: s.project.id });
    const second = await s.call("sessions.list", { projectId: s.project.id });
    expect(first.status).toBe(200);
    expect(second.status).toBe(200);
    expect(first.value.result[0].branch).toBeUndefined();
    expect(second.value.result[0].branch).toBeUndefined();
    expect(branchSpies.probeGitBranch).toHaveBeenCalledTimes(1);
  });
});

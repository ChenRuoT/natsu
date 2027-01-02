import { execFileSync } from "node:child_process";
import {
  createPrivateKey,
  generateKeyPairSync,
  randomBytes,
  sign,
} from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

const execProbes = vi.hoisted(() => ({
  active: false,
  gitCalls: [] as string[][],
  ghCalls: [] as string[][],
  readFiles: [] as string[],
  ghStub: null as
    | null
    | ((args: string[]) => Promise<{ stdout: string; stderr: string }>),
}));

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  const customSymbol = Symbol.for("nodejs.util.promisify.custom");
  const record = (file: unknown, args: unknown) => {
    if (!execProbes.active || !Array.isArray(args)) return;
    if (file === "git") execProbes.gitCalls.push(args.map(String));
    if (file === "gh") execProbes.ghCalls.push(args.map(String));
  };
  const custom = (
    actual.execFile as unknown as Record<
      symbol,
      (...args: unknown[]) => unknown
    >
  )[customSymbol];
  const execFile = Object.assign(
    (...args: Parameters<typeof actual.execFile>) => {
      record(args[0], args[1]);
      return actual.execFile(...args);
    },
    {
      [customSymbol]: (...args: unknown[]) => {
        record(args[0], args[1]);
        if (args[0] === "gh" && execProbes.ghStub && Array.isArray(args[1])) {
          return execProbes.ghStub(args[1].map(String));
        }
        return custom(...args);
      },
    },
  );
  return { ...actual, execFile };
});

vi.mock("node:fs/promises", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:fs/promises")>();
  return {
    ...actual,
    readFile: ((...args: Parameters<typeof actual.readFile>) => {
      if (execProbes.active && typeof args[0] === "string") {
        execProbes.readFiles.push(args[0]);
      }
      return actual.readFile(...args);
    }) as typeof actual.readFile,
  };
});

import { HostEngine } from "./engine";
import phone from "./fixtures/mobile-phone-identity.json";
import {
  createHostWorktree,
  invalidateHostWorktreeCache,
} from "./git-worktrees";
import {
  fingerprint,
  HostMobile,
  type LinkIdentity,
  verifyProof,
} from "./mobile";
import { HostMobileAdmin } from "./mobile-admin";
import { parseAddress } from "./mobile-link";
import { lanCandidates, readTailscale } from "./mobile-network";
import { MobilePush, type PushMessage } from "./mobile-push";
import { invalidateHostPrCache } from "./pr-status";
import type { HostProvider } from "./providers";
import { createHostServer } from "./server";
import type { Block } from "./shared/features/sessions/model/session";
import { approvalRequest } from "./shared/integrations/harness/core/approvalRequest";
import type { SendTurnInput } from "./shared/integrations/harness/core/types";
import { HostStore } from "./store";
import * as workspace from "./workspace";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  execProbes.active = false;
  execProbes.gitCalls = [];
  execProbes.ghCalls = [];
  execProbes.readFiles = [];
  execProbes.ghStub = null;
  invalidateHostPrCache();
  invalidateHostWorktreeCache();
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

/** Stand-ins for the relay's identities: Node only ever hashes these. */
const fakeIdentity = (): LinkIdentity => ({
  certificate: randomBytes(48).toString("base64"),
  privateKey: randomBytes(48).toString("base64"),
});

function proof(
  invitation: string,
  key = createPrivateKey({
    key: Buffer.from(phone.privateKey, "base64"),
    format: "der",
    type: "pkcs8",
  }),
) {
  return sign("sha256", Buffer.from(`natsu-mobile-enroll/v1:${invitation}`), {
    key,
    dsaEncoding: "ieee-p1363",
  }).toString("base64");
}

async function setup() {
  const directory = realpathSync.native(
    mkdtempSync(join(tmpdir(), "natsu-mobile-test-")),
  );
  const store = new HostStore(join(directory, "host.db"));
  const project = store.addProject(directory, "Repo");
  const turns: Array<{ input: SendTurnInput; finish: () => void }> = [];
  const provider: HostProvider = {
    send: vi.fn(
      (input) =>
        new Promise<void>((resolve) => {
          turns.push({ input, finish: resolve });
        }),
    ),
    cancel: vi.fn(async () => turns.at(-1)?.finish()),
    stop: vi.fn(async () => turns.at(-1)?.finish()),
    bind: vi.fn(),
    approve: vi.fn(),
    answer: vi.fn(),
  };
  const engine = new HostEngine(store, { codex: provider });
  const identities: LinkIdentity[] = [];
  const mobile = new HostMobile(
    store,
    async () => {
      const identity = fakeIdentity();
      identities.push(identity);
      return identity;
    },
    () => "build-box",
  );
  const session = (
    await engine.command({
      type: "create",
      commandId: "create",
      projectId: project.id,
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    })
  ).sessionId;
  cleanups.push(async () => {
    mobile.close();
    await engine.close();
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  return {
    store,
    engine,
    mobile,
    project,
    session,
    turns,
    identities,
    directory,
    provider,
  };
}

const call = (method: string, params: object = {}) => ({
  version: 1,
  id: method,
  method,
  params,
});

/** Enables access, makes an invitation and pairs the fixture phone with it. */
async function pair(mobile: HostMobile) {
  await mobile.enable("127.0.0.1:38416", [{ host: "100.64.0.7", port: 38416 }]);
  const invite = await mobile.invite();
  const decoded = JSON.parse(
    Buffer.from(
      invite.url.slice("natsu://pair?i=".length),
      "base64url",
    ).toString(),
  );
  const join = fingerprint(decoded.identity.certificate);
  const enrolled = (await mobile.request(
    join,
    call("device.enroll", {
      certificate: phone.certificate,
      proof: proof(join),
      name: "Pixel",
    }),
  )) as { deviceId: string; fingerprint: string };
  return {
    invite,
    decoded,
    join,
    enrolled,
    peer: fingerprint(phone.certificate),
  };
}

describe("direct phone pairing", () => {
  it("verifies the P-256 proof the relay's identities make, and nothing else", () => {
    const join = "ab".repeat(32);
    expect(verifyProof(phone.certificate, join, proof(join))).toBe(
      fingerprint(phone.certificate),
    );
    expect(() =>
      verifyProof(phone.certificate, "cd".repeat(32), proof(join)),
    ).toThrow("Device could not prove its identity");
    const other = generateKeyPairSync("ec", {
      namedCurve: "prime256v1",
    }).privateKey;
    expect(() =>
      verifyProof(phone.certificate, join, proof(join, other)),
    ).toThrow("Device could not prove its identity");
    expect(() => verifyProof("bm90IGEgY2VydA==", join, proof(join))).toThrow(
      "Invalid device certificate",
    );
  });

  it("pairs once per invitation and admits the phone instead of the invitation", async () => {
    const { mobile } = await setup();
    const { decoded, join, enrolled, peer } = await pair(mobile);
    expect(decoded).toMatchObject({
      version: 1,
      name: "build-box",
      addresses: [{ host: "100.64.0.7", port: 38416 }],
    });
    expect(decoded.fingerprint).toBe(
      fingerprint((await mobile.identity()).certificate),
    );
    expect(enrolled.fingerprint).toBe(decoded.fingerprint);
    expect(mobile.devices()).toEqual([
      expect.objectContaining({ name: "Pixel", fingerprint: peer }),
    ]);
    expect(mobile.gate()).toEqual([{ fingerprint: peer, expires: null }]);
    await expect(
      mobile.request(
        join,
        call("device.enroll", {
          certificate: phone.certificate,
          proof: proof(join),
        }),
      ),
    ).rejects.toThrow("Invitation already used or revoked");
  });

  it("keeps one invitation at a time and refuses expired ones", async () => {
    const { mobile, store } = await setup();
    await mobile.enable("127.0.0.1:38416", [
      { host: "127.0.0.1", port: 38416 },
    ]);
    await mobile.invite();
    await mobile.invite();
    expect(mobile.gate()).toHaveLength(1);
    const [{ fingerprint: join }] = mobile.gate();
    store.db.prepare("UPDATE mobile_invitations SET expires=1").run();
    expect(mobile.gate()).toEqual([]);
    await expect(
      mobile.request(
        join,
        call("device.enroll", {
          certificate: phone.certificate,
          proof: proof(join),
        }),
      ),
    ).rejects.toThrow("Invitation expired");
  });

  it("checks the device on every request, so revoking and disabling take effect at once", async () => {
    const { mobile } = await setup();
    const { enrolled, peer } = await pair(mobile);
    await expect(
      mobile.request("ef".repeat(32), call("workspace.list")),
    ).rejects.toThrow("Device revoked or not paired");
    await expect(
      mobile.request(peer, { ...call("workspace.list"), version: 2 }),
    ).rejects.toThrow("Update Natsu on both devices");
    await expect(
      mobile.request(peer, call("conversation.send")),
    ).rejects.toThrow("Unsupported mobile operation");
    mobile.disable();
    await expect(mobile.request(peer, call("workspace.list"))).rejects.toThrow(
      "Mobile access disabled",
    );
    await mobile.enable("127.0.0.1:38416", [
      { host: "127.0.0.1", port: 38416 },
    ]);
    await expect(
      mobile.request(peer, call("workspace.list")),
    ).resolves.toBeTruthy();
    expect(mobile.revoke(enrolled.deviceId)).toBe(true);
    await expect(mobile.request(peer, call("workspace.list"))).rejects.toThrow(
      "Device revoked or not paired",
    );
    expect(mobile.gate()).toEqual([]);
  });

  it("will not replace its identity while phones are paired", async () => {
    const { mobile, store } = await setup();
    await pair(mobile);
    store.db.prepare("DELETE FROM metadata WHERE key='mobile.identity'").run();
    await expect(mobile.identity()).rejects.toThrow("Revoke paired phones");
  });
});

describe("what a directly paired phone reads", () => {
  it("keeps active sessions visible without exposing drafts as phone turns or titles", async () => {
    const { mobile, engine, session, turns } = await setup();
    const { peer } = await pair(mobile);
    await engine.command({
      type: "draft",
      commandId: "one",
      sessionId: session,
      text: "private draft",
    });
    expect(await mobile.request(peer, call("workspace.list"))).toMatchObject({
      sessions: [],
    });
    await engine.command({
      type: "send",
      commandId: "sent",
      sessionId: session,
      text: "Visible turn",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    await engine.command({
      type: "draft",
      commandId: "two",
      sessionId: session,
      text: "another private draft",
    });
    const workspace = await mobile.request(peer, call("workspace.list"));
    expect(workspace).toMatchObject({
      sessions: [{ id: session, busy: true }],
    });
    const read = await mobile.request(
      peer,
      call("conversation.read", { conversationId: session }),
    );
    expect(read).toMatchObject({ messages: [{ text: "Visible turn" }] });
    expect(JSON.stringify([read, workspace])).not.toContain("private draft");
    turns[0].finish();
  });

  it("lists the host's projects and sessions in the phone's shapes", async () => {
    const { mobile, engine, project, session, turns } = await setup();
    const { peer } = await pair(mobile);
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: session,
      text: "Fix the build",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "approval.requested",
      requestId: 1,
      title: "Run npm test?",
    });
    await vi.waitFor(() =>
      expect(
        engine.store.session(session).session.blocks.some((b) => b.approval),
      ).toBe(true),
    );
    await engine.command({
      type: "draft",
      commandId: "while-waiting",
      sessionId: session,
      text: "Remember this",
    });
    const workspace = (await mobile.request(peer, call("workspace.list"))) as {
      projects: object[];
      sessions: object[];
      monos: object[];
      push: boolean;
    };
    expect(workspace.projects).toEqual([
      expect.objectContaining({
        id: project.id,
        name: "Repo",
        machine: "build-box",
        path: project.cwd,
      }),
    ]);
    expect(workspace.monos).toEqual([]);
    expect(workspace.push).toBe(false);
    expect(workspace.sessions).toEqual([
      expect.objectContaining({
        id: session,
        projectId: project.id,
        harness: "codex",
        busy: true,
        waiting: "approval",
      }),
    ]);
    const page = await mobile.request(
      peer,
      call("sessions.list", { projectId: project.id, query: "nothing" }),
    );
    expect(page).toEqual({ sessions: [], hasMore: false });
    const read = (await mobile.request(
      peer,
      call("conversation.read", { conversationId: session }),
    )) as {
      turns: Array<{ id: string }>;
      busy: boolean;
      messages: Array<{ text: string }>;
    };
    expect(read.busy).toBe(true);
    expect(read.turns).toHaveLength(1);
    expect(read.messages[0].text).toBe("Fix the build");
    turns[0].finish();
  });

  it("answers workspace.list and sessions.list from cached summaries without loading full transcripts", async () => {
    const { mobile, engine, store, project, session, turns, directory } =
      await setup();
    const { peer } = await pair(mobile);
    mkdirSync(join(directory, "other-project"));
    const otherProject = store.addProject(
      join(directory, "other-project"),
      "Other",
    );
    const questionSession = (
      await engine.command({
        type: "create",
        commandId: "create-question",
        projectId: project.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      })
    ).sessionId;
    const otherSession = (
      await engine.command({
        type: "create",
        commandId: "create-other",
        projectId: otherProject.id,
        harness: "codex",
        model: "codex:test",
        runtimeMode: "supervised",
      })
    ).sessionId;

    // Make `session` wait for an approval (taking precedence over any question)
    await engine.command({
      type: "send",
      commandId: "send-approval",
      sessionId: session,
      text: "Approve me",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "approval.requested",
      requestId: 1,
      title: "Run npm test?",
    });
    await vi.waitFor(() =>
      expect(
        store.summaries(project.id).find((s) => s.id === session)?.waiting,
      ).toBe("approval"),
    );

    // Make `questionSession` wait for a question
    const currentQuestion = store.session(questionSession);
    store.save(
      {
        ...currentQuestion,
        revision: currentQuestion.revision + 1,
        updatedAt: currentQuestion.updatedAt + 5_000,
        status: "running",
        session: {
          ...currentQuestion.session,
          title: "Question Alpha",
          pendingQuestion: {
            requestId: 7,
            title: "Which option?",
            questions: [],
          },
        },
      },
      { type: "session.test" },
    );

    const sessionSpy = vi.spyOn(store, "session");
    const allSummariesSpy = vi.spyOn(store, "allSummaries");
    const summariesSpy = vi.spyOn(store, "summaries");
    const recentWorkspaceSpy = vi.spyOn(store, "recentWorkspaceSummaries");
    const sessionPageSpy = vi.spyOn(store, "sessionPageSummaries");
    const projectsSpy = vi.spyOn(store, "projects");

    const workspace = (await mobile.request(peer, call("workspace.list"))) as {
      sessions: Array<{ id: string; projectId: string; waiting?: string }>;
    };
    expect(sessionSpy).not.toHaveBeenCalled();
    expect(allSummariesSpy).not.toHaveBeenCalled();
    expect(summariesSpy).not.toHaveBeenCalled();
    expect(recentWorkspaceSpy).toHaveBeenCalledTimes(1);
    expect(recentWorkspaceSpy).toHaveBeenCalledWith(20);
    expect(sessionPageSpy).not.toHaveBeenCalled();
    expect(workspace.sessions.find((s) => s.id === session)?.waiting).toBe(
      "approval",
    );
    expect(
      workspace.sessions.find((s) => s.id === questionSession)?.waiting,
    ).toBe("question");
    expect(
      "waiting" in workspace.sessions.find((s) => s.id === otherSession)!,
    ).toBe(false);

    sessionSpy.mockClear();
    allSummariesSpy.mockClear();
    summariesSpy.mockClear();
    recentWorkspaceSpy.mockClear();
    sessionPageSpy.mockClear();
    projectsSpy.mockClear();

    const firstPage = (await mobile.request(
      peer,
      call("sessions.list", { projectId: project.id, limit: 1, offset: 0 }),
    )) as {
      sessions: Array<{ id: string; waiting?: string }>;
      hasMore: boolean;
    };
    expect(sessionSpy).not.toHaveBeenCalled();
    expect(allSummariesSpy).not.toHaveBeenCalled();
    expect(summariesSpy).not.toHaveBeenCalled();
    expect(recentWorkspaceSpy).not.toHaveBeenCalled();
    expect(projectsSpy).not.toHaveBeenCalled();
    expect(sessionPageSpy).toHaveBeenCalledTimes(1);
    expect(sessionPageSpy).toHaveBeenCalledWith(
      project.id,
      expect.objectContaining({ offset: 0, limit: 1, since: 0 }),
    );
    expect(firstPage.sessions).toHaveLength(1);
    expect(firstPage.sessions[0]).toMatchObject({
      id: questionSession,
      waiting: "question",
    });
    expect(firstPage.hasMore).toBe(true);

    const secondPage = (await mobile.request(
      peer,
      call("sessions.list", { projectId: project.id, limit: 1, offset: 1 }),
    )) as {
      sessions: Array<{ id: string; waiting?: string }>;
      hasMore: boolean;
    };
    expect(secondPage.sessions).toHaveLength(1);
    expect(secondPage.sessions[0]).toMatchObject({
      id: session,
      waiting: "approval",
    });
    expect(secondPage.hasMore).toBe(false);

    const searched = (await mobile.request(
      peer,
      call("sessions.list", { projectId: project.id, query: "alpha" }),
    )) as { sessions: Array<{ id: string }>; hasMore: boolean };
    expect(searched).toEqual({
      sessions: [expect.objectContaining({ id: questionSession })],
      hasMore: false,
    });

    const hidden = (await mobile.request(
      peer,
      call("sessions.list", {
        projectId: project.id,
        hiddenHarnesses: ["codex"],
      }),
    )) as { sessions: Array<{ id: string }>; hasMore: boolean };
    expect(hidden).toEqual({ sessions: [], hasMore: false });

    const sinceFuture = (await mobile.request(
      peer,
      call("sessions.list", {
        projectId: project.id,
        since: Date.now() + 60_000,
      }),
    )) as { sessions: Array<{ id: string }>; hasMore: boolean };
    expect(sinceFuture).toEqual({ sessions: [], hasMore: false });

    expect(sessionSpy).not.toHaveBeenCalled();
    turns[0].finish();
  });

  it("streams a running turn to a watch and ends it when the phone is revoked", async () => {
    const { mobile, engine, session, turns } = await setup();
    const { peer, enrolled } = await pair(mobile);
    const id = mobile.watch(peer, {
      ...call("conversation.watch", {
        conversationId: session,
        incremental: true,
      }),
      watch: true,
    });
    const first = await mobile.next(id, 0);
    expect(first.frames).toEqual([
      expect.objectContaining({ busy: false, order: [] }),
    ]);
    // Nothing changed: the poll waits, then comes back empty.
    expect((await mobile.next(id, 20)).frames).toEqual([]);
    const waiting = mobile.next(id, 5_000);
    await engine.command({
      type: "send",
      commandId: "send",
      sessionId: session,
      text: "Write docs",
    });
    const streamed = await waiting;
    expect(streamed.frames[0]).toMatchObject({ busy: true, followUp: "wait" });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "message.delta",
      text: "Drafting the README",
    });
    await vi.waitFor(async () => {
      const next = await mobile.next(id, 1_000);
      expect(JSON.stringify(next.frames)).toContain("Drafting the README");
    });
    const blocked = mobile.next(id, 5_000);
    mobile.revoke(enrolled.deviceId);
    expect((await blocked).end).toBeTruthy();
    expect(() =>
      mobile.watch(
        peer,
        call("conversation.watch", { conversationId: session }),
      ),
    ).toThrow("Device revoked or not paired");
    turns[0].finish();
  });
});

describe("continuing work from a directly paired phone", () => {
  const bound = async () => {
    const context = await setup();
    context.mobile.bind({
      engine: context.engine,
      providers: ["codex"],
      models: async () =>
        ({
          models: {
            codex: [
              {
                id: "codex:gpt-test",
                harness: "codex",
                name: "GPT Test",
                settings: [],
              },
            ],
          },
          errors: {},
        }) as never,
    });
    const paired = await pair(context.mobile);
    const send = (method: string, params: object, id = method) =>
      context.mobile.request(paired.peer, { version: 1, id, method, params });
    return { ...context, ...paired, send };
  };

  it("shares only settled replies and never lets an old read clear a newer one", async () => {
    const { send, session, store, turns, engine } = await bound();
    const workspace = () => send("workspace.list", {});
    const reply = async (text?: string) => {
      const index = turns.length;
      await send(
        "conversation.send",
        { conversationId: session, text: "work" },
        `work-${index}`,
      );
      await vi.waitFor(() => expect(turns).toHaveLength(index + 1));
      const turn = turns[index];
      const before = store.session(session).unreadReplyId;
      if (text) turn.input.onEvent({ type: "message.delta", text });
      expect(store.session(session).unreadReplyId).toBe(before);
      turn.finish();
      await vi.waitFor(() =>
        expect(store.session(session).status).toBe("idle"),
      );
      return store.session(session).unreadReplyId;
    };
    const mark = (replyId: string) =>
      send("conversation.markRead", { conversationId: session, replyId });
    expect(await workspace()).toMatchObject({
      projects: [{ unreadSessions: 0 }],
    });
    const first = await reply("same text");
    if (!first) throw new Error("Expected the first unread reply");
    expect(await reply()).toBe(first);
    const second = await reply("same text");
    if (!second) throw new Error("Expected the second unread reply");
    expect(second).not.toBe(first);
    expect(await mark(first)).toEqual({ changed: false });
    expect(await workspace()).toMatchObject({
      projects: [{ unreadSessions: 1 }],
      sessions: [{ id: session, unreadReplyId: second }],
    });
    expect(
      await send("conversation.read", { conversationId: session }),
    ).toMatchObject({
      turns: expect.arrayContaining([
        expect.objectContaining({
          items: expect.arrayContaining([
            expect.objectContaining({ type: "text", id: second }),
          ]),
        }),
      ]),
    });
    const before = store.session(session);
    expect(await mark(second)).toEqual({ changed: true });
    expect(await mark(second)).toEqual({ changed: false });
    expect(store.session(session)).toMatchObject({
      updatedAt: before.updatedAt,
      revision: before.revision + 1,
      unreadReplyId: null,
    });
    expect(store.sync(session, before.revision)).toMatchObject({
      kind: "delta",
      blocks: [],
      value: { unreadReplyId: null },
    });
    expect(await reply("   ")).toBeNull();
    const last = await reply("third");
    if (!last) throw new Error("Expected the third unread reply");
    expect(engine.markReplyRead(session, last)).toBe(true);
    expect(await workspace()).toMatchObject({
      projects: [{ unreadSessions: 0 }],
      sessions: [{ unreadReplyId: null }],
    });
  });

  it("counts unread sessions outside the recent page but excludes archives", async () => {
    const { store, project, send, session } = await bound();
    const old = store.session(session);
    store.save(
      {
        ...old,
        updatedAt: 1,
        revision: old.revision + 1,
        unreadReplyId: "past",
      },
      {},
    );
    for (let index = 0; index < 25; index++)
      store.save(
        {
          ...old,
          session: { ...old.session, id: `recent-${index}` },
          updatedAt: index + 2,
          unreadReplyId: index === 0 ? "archived" : null,
          archived: index === 0,
        },
        {},
      );
    const catalog = (await send("workspace.list", {})) as {
      sessions: { id: string }[];
    };
    expect(catalog.sessions.some((s) => s.id === session)).toBe(false);
    expect(catalog).toMatchObject({
      projects: [{ id: project.id, unreadSessions: 1 }],
    });
    expect(
      await send("sessions.list", { projectId: project.id, limit: 50 }),
    ).toMatchObject({
      sessions: expect.arrayContaining([
        expect.objectContaining({ id: session, unreadReplyId: "past" }),
      ]),
    });
  });

  it("needs a command ID for anything that changes the host", async () => {
    const { mobile, peer, session } = await bound();
    await expect(
      mobile.request(peer, {
        version: 1,
        method: "conversation.send",
        params: { conversationId: session, text: "x" },
      }),
    ).rejects.toThrow("Missing command ID");
  });

  it("sends once per command ID, even when the phone retries after a lost reply", async () => {
    const { send, session, turns, store } = await bound();
    await send(
      "conversation.send",
      { conversationId: session, text: "Run the tests" },
      "c1",
    );
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    await send(
      "conversation.send",
      { conversationId: session, text: "Run the tests" },
      "c1",
    );
    const users = store
      .session(session)
      .session.blocks.filter((block) => block.role === "user");
    expect(users).toHaveLength(1);
    expect(turns[0].input.text).toBe("Run the tests");
    turns[0].finish();
  });

  it("starts a session with the phone's pick, or the project's latest, and an attachment", async () => {
    const { send, project, turns, store } = await bound();
    const started = (await send(
      "session.start",
      {
        projectId: project.id,
        text: "Describe this",
        attachments: [
          {
            name: "note.txt",
            mimeType: "text/plain",
            data: Buffer.from("hello").toString("base64"),
          },
        ],
      },
      "s1",
    )) as { sessionId: string };
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const value = store.session(started.sessionId);
    // The project's existing session ran codex:test in supervised mode.
    expect(value.session).toMatchObject({
      harness: "codex",
      model: "codex:test",
      runtimeMode: "supervised",
    });
    expect(turns[0].input.attachments).toEqual([
      expect.objectContaining({ name: "note.txt", size: 5 }),
    ]);
    const again = (await send(
      "session.start",
      {
        projectId: project.id,
        text: "Describe this",
        attachments: [
          {
            name: "note.txt",
            mimeType: "text/plain",
            data: Buffer.from("hello").toString("base64"),
          },
        ],
      },
      "s1",
    )) as { sessionId: string };
    expect(again.sessionId).toBe(started.sessionId);
    turns[0].finish();
  });

  it("answers only the question it shows and stops only the turn that runs", async () => {
    const { send, session, turns, store, provider } = await bound();
    // Nothing runs yet: a Stop is a no-op, not an error.
    await expect(
      send("session.cancel", { conversationId: session }, "stop0"),
    ).resolves.toBeNull();
    await send(
      "conversation.send",
      { conversationId: session, text: "Pick one" },
      "c1",
    );
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "question.asked",
      requestId: 7,
      title: "Which?",
      questions: [
        {
          id: "q",
          prompt: "Which?",
          multiSelect: false,
          allowCustom: false,
          options: [{ id: "a", label: "A" }],
        },
      ],
    } as never);
    await vi.waitFor(() =>
      expect(store.session(session).session.pendingQuestion).toBeTruthy(),
    );
    await expect(
      send(
        "session.answerQuestion",
        { conversationId: session, requestId: 6, reply: { kind: "skipped" } },
        "a0",
      ),
    ).rejects.toThrow("already answered");
    await send(
      "session.answerQuestion",
      {
        conversationId: session,
        requestId: 7,
        reply: { kind: "answered", answers: { q: ["A"] } },
      },
      "a1",
    );
    expect(provider.answer).toHaveBeenCalledWith(session, 7, {
      kind: "answered",
      answers: { q: ["A"] },
    });
    const shown = (await send("conversation.read", {
      conversationId: session,
    })) as { runId: string };
    expect(shown.runId).toBe(store.session(session).runId);
    expect(shown).toMatchObject({ followUp: "wait" });
    await expect(
      send(
        "session.cancel",
        { conversationId: session, runId: "an-earlier-turn" },
        "stop1",
      ),
    ).resolves.toBeNull();
    expect(provider.cancel).not.toHaveBeenCalled();
    await send(
      "session.cancel",
      { conversationId: session, runId: shown.runId },
      "stop2",
    );
    await vi.waitFor(() => expect(provider.cancel).toHaveBeenCalled());
  });

  const ask = async (
    context: Awaited<ReturnType<typeof bound>>,
    command = "npm test",
    requestId = 7,
  ) => {
    const { send, session, turns, store } = context;
    const count = turns.length;
    await send(
      "conversation.send",
      { conversationId: session, text: "Go" },
      `turn${count}`,
    );
    await vi.waitFor(() => expect(turns).toHaveLength(count + 1));
    turns[count].input.onEvent({
      type: "approval.requested",
      requestId,
      title: "Run tests",
      kind: "execute",
      request: approvalRequest({ command }),
    });
    await vi.waitFor(() =>
      expect(context.mobile.approvals(store.session(session))).toHaveLength(1),
    );
    return context.mobile.approvals(store.session(session))[0];
  };

  it("shows an approval in full and records which phone decided it", async () => {
    const context = await bound();
    const { send, session, store, provider } = context;
    const prompt = await ask(context);
    expect(prompt).toMatchObject({
      detail: "npm test",
      complete: true,
      allowOnce: true,
    });
    const read = (await send("conversation.read", {
      conversationId: session,
    })) as { approvals: object[] };
    expect(read.approvals).toEqual([prompt]);
    const decide = {
      conversationId: session,
      instance: prompt.instance,
      decision: "allow",
    };
    await send("session.decideApproval", decide, "d1");
    // The reply was lost: the same command again is the same decision.
    await send("session.decideApproval", decide, "d1");
    expect(provider.approve).toHaveBeenCalledTimes(1);
    expect(provider.approve).toHaveBeenCalledWith(session, 7, "allow");
    const block = store
      .session(session)
      .session.blocks.find((entry) => entry.approval);
    expect(block?.approval).toMatchObject({
      decided: "allow",
      by: { device: "Pixel" },
    });
    await expect(
      send("session.decideApproval", { ...decide, decision: "deny" }, "d2"),
    ).rejects.toThrow("already allowed by Pixel");
  });

  it("keeps the first of two opposite decisions and names the desktop that made it", async () => {
    const context = await bound();
    const { send, session, store, engine, provider } = context;
    const prompt = await ask(context);
    await engine.command(
      {
        type: "approve",
        commandId: "desk",
        sessionId: session,
        runId: store.session(session).runId,
        requestId: 7,
        decision: "deny",
      },
      { device: "Work PC" },
    );
    await expect(
      send(
        "session.decideApproval",
        {
          conversationId: session,
          instance: prompt.instance,
          decision: "allow",
        },
        "d1",
      ),
    ).rejects.toThrow("already denied by Work PC");
    expect(provider.approve).toHaveBeenCalledTimes(1);
  });

  it("refuses an old card when the next turn reuses its number, even for the same command", async () => {
    const context = await bound();
    const { send, session, store, turns, provider } = context;
    const old = await ask(context);
    turns[0].finish();
    await vi.waitFor(() => expect(store.session(session).status).toBe("idle"));
    const next = await ask(context);
    expect(next.instance).not.toBe(old.instance);
    await expect(
      send(
        "session.decideApproval",
        { conversationId: session, instance: old.instance, decision: "allow" },
        "d1",
      ),
    ).rejects.toThrow("no longer waiting");
    expect(provider.approve).not.toHaveBeenCalled();
  });

  it("will not allow what it could not show, but still denies it without ending the turn", async () => {
    const context = await bound();
    const { send, session, store, provider } = context;
    const prompt = await ask(context, "x".repeat(20_000));
    expect(prompt.complete).toBe(false);
    const decide = { conversationId: session, instance: prompt.instance };
    await expect(
      send("session.decideApproval", { ...decide, decision: "allow" }, "d1"),
    ).rejects.toThrow("full request");
    expect(provider.approve).not.toHaveBeenCalled();
    await send("session.decideApproval", { ...decide, decision: "deny" }, "d2");
    expect(provider.approve).toHaveBeenCalledWith(session, 7, "deny");
    expect(store.session(session).status).toBe("running");
  });

  it("tells a phone that lost the reply what became of its command", async () => {
    const { send, session, turns, store, project } = await bound();
    const status = (commandId: string) =>
      send("command.status", { commandId }, "ask");
    expect(await status("c1")).toEqual({ state: "unknown" });
    await send(
      "conversation.send",
      { conversationId: session, text: "Go" },
      "c1",
    );
    expect(await status("c1")).toEqual({ state: "done", result: null });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const starting = send(
      "session.start",
      { projectId: project.id, text: "New" },
      "s1",
    ) as Promise<{ sessionId: string }>;
    expect(await status("s1")).toEqual({ state: "running" });
    const { sessionId } = await starting;
    expect(await status("s1")).toEqual({
      state: "done",
      result: { sessionId },
    });
    // Stopped before the outcome was noted, the engine's own receipts still tell.
    store.db.exec("DELETE FROM mobile_commands");
    expect(await status("s1")).toEqual({
      state: "done",
      result: { sessionId },
    });
    await vi.waitFor(() => expect(turns).toHaveLength(2));
    for (const turn of turns) turn.finish();
  });

  it("starts nothing for a phone revoked while the models were read", async () => {
    const { send, project, turns, mobile, store } = await bound();
    const before = store.summaries(project.id).length;
    const starting = send(
      "session.start",
      { projectId: project.id, text: "New" },
      "s1",
    );
    mobile.revoke(mobile.devices()[0].id);
    await expect(starting).rejects.toThrow("revoked");
    expect(turns).toHaveLength(0);
    expect(store.summaries(project.id)).toHaveLength(before);
  });

  it("offers the host's models and keeps a host session's provider", async () => {
    const { send, session, project } = await bound();
    const catalog = (await send("models.list", { projectId: project.id })) as {
      harnesses: Array<{ id: string }>;
      models: Array<{ id: string }>;
      current: { harness: string; model: string };
    };
    expect(catalog.harnesses.map((entry) => entry.id)).toEqual(["codex"]);
    expect(catalog.models.map((entry) => entry.id)).toEqual(["codex:gpt-test"]);
    expect(catalog.current).toMatchObject({
      harness: "codex",
      model: "codex:test",
    });
    await expect(
      send(
        "session.configure",
        { conversationId: session, harness: "claude", model: "claude:x" },
        "cfg0",
      ),
    ).rejects.toThrow("keeps its provider");
    await send(
      "session.configure",
      {
        conversationId: session,
        model: "codex:gpt-test",
        runtimeMode: "full-access",
      },
      "cfg1",
    );
  });

  it("calls the underlying models(projectId) only once per models.list request even with failing providers", async () => {
    const context = await setup();
    const models = vi.fn(async () => ({
      models: {
        codex: [
          {
            id: "codex:gpt-test",
            harness: "codex" as const,
            name: "GPT Test",
            settings: [],
          },
        ],
      },
      errors: {
        claude: "Login required",
      },
    }));
    context.mobile.bind({
      engine: context.engine,
      providers: ["codex", "claude"],
      models,
    });
    const paired = await pair(context.mobile);
    const sheet = (await context.mobile.request(paired.peer, {
      version: 1,
      id: "models.list",
      method: "models.list",
      params: { projectId: context.project.id },
    })) as {
      harnesses: Array<{ id: string }>;
      models: Array<{ id: string }>;
      current: { harness: string; model: string };
    };
    expect(models).toHaveBeenCalledTimes(1);
    expect(models).toHaveBeenCalledWith(context.project.id);
    expect(sheet.harnesses.map((entry) => entry.id)).toEqual([
      "codex",
      "claude",
    ]);
    expect(sheet.models.map((entry) => entry.id)).toEqual(["codex:gpt-test"]);
    expect(sheet.current).toMatchObject({
      harness: "codex",
      model: "codex:test",
    });
  });
});

describe("a project's pages from a directly paired phone", () => {
  const repository = async () => {
    const context = await setup();
    const { directory, engine } = context;
    const git = (...args: string[]) =>
      execFileSync("git", args, {
        cwd: directory,
        stdio: "pipe",
        encoding: "utf8",
      });
    git("init", "-q", "-b", "main");
    git("config", "user.email", "test@example.com");
    git("config", "user.name", "Test");
    git("config", "core.autocrlf", "false");
    writeFileSync(join(directory, ".gitignore"), "host.db*\n");
    mkdirSync(join(directory, "src"));
    writeFileSync(join(directory, "src", "main.ts"), "one\ntwo\n");
    git("add", ".");
    git("commit", "-q", "-m", "first");
    const mobile = new HostMobile(
      context.store,
      async () => fakeIdentity(),
      () => "box",
      50,
    );
    cleanups.push(() => mobile.close());
    mobile.bind({
      engine,
      providers: ["codex"],
      models: async () => ({ models: {}, errors: {} }),
    });
    const { peer } = await pair(mobile);
    const send = (method: string, params: object = {}, id = method) =>
      mobile.request(peer, {
        version: 1,
        id,
        method,
        params: { projectId: context.project.id, ...params },
      }) as Promise<any>;
    return { ...context, git, send };
  };

  it("refreshes search explicitly and through legacy tree reloads", async () => {
    const { send, directory } = await repository();
    const search = async (refresh?: boolean) =>
      (await send("project.search", { query: "external", refresh })).results;
    expect(await search()).toEqual([]);
    writeFileSync(join(directory, "external.ts"), "");
    expect(await search(true)).toHaveLength(1);
    rmSync(join(directory, "external.ts"));
    await send("project.files", { path: "" });
    expect(await search()).toEqual([]);
  });

  it("reads files, changes and status, and nothing outside the project", async () => {
    const { send, directory } = await repository();
    writeFileSync(join(directory, "src", "main.ts"), "one\nthree\n");
    expect((await send("project.files", { path: "" })).entries).toContainEqual({
      name: "src",
      isDir: true,
      ignored: false,
    });
    expect(
      (await send("project.files")).entries.map((entry: any) => entry.name),
    ).not.toContain(".git");
    // As a transcript writes it.
    expect(await send("project.file", { path: "main.ts:2" })).toEqual({
      path: "src/main.ts",
      text: "one\nthree\n",
      truncated: false,
    });
    expect((await send("project.search", { query: "main" })).results).toEqual([
      { path: "src/main.ts", name: "main.ts" },
    ]);
    const changesReply = await send("project.changes", {
      supportsFileDiff: true,
    });
    expect(changesReply.revision).toMatch(/^[0-9a-f]{16}$/);
    expect(changesReply.files).toMatchObject([
      {
        relative: "src/main.ts",
        status: "modified",
        staged: false,
        unstaged: true,
        hasDiff: true,
      },
    ]);
    expect("lines" in changesReply.files[0]).toBe(false);
    const diffReply = await send("project.fileDiff", { path: "src/main.ts" });
    const legacy = await send("project.changes");
    expect(legacy.files[0].lines).toEqual(diffReply.lines);
    expect(legacy.revision).toBeUndefined();
    expect(diffReply).toMatchObject({
      relative: "src/main.ts",
      status: "modified",
      binary: false,
      tooLarge: false,
    });
    expect(
      diffReply.lines
        .filter((line: any) => line.kind !== "context" && line.kind !== "hunk")
        .map((line: any) => [line.kind, line.text]),
    ).toEqual([
      ["del", "two"],
      ["add", "three"],
    ]);
    expect(await send("project.git")).toMatchObject({
      branch: "main",
      files: 1,
      remote: false,
      canGenerate: false,
    });
    for (const path of [
      "../outside.txt",
      "/etc/passwd",
      "C:\\Windows\\win.ini",
      ".git/config",
    ]) {
      await expect(send("project.file", { path })).rejects.toThrow();
      await expect(send("project.fileDiff", { path })).rejects.toThrow();
    }
    await expect(
      send("project.changes", { worktreePath: tmpdir() }),
    ).rejects.toThrow("worktree");
    await expect(
      send("project.fileDiff", { path: "src/main.ts", worktreePath: tmpdir() }),
    ).rejects.toThrow("worktree");
  });

  it("commits once however often a slow action is asked for, and waits for running turns", async () => {
    const { send, directory, git, engine, session, turns } = await repository();
    writeFileSync(join(directory, "src", "main.ts"), "changed\n");
    const until = async (params: object, id: string) => {
      for (;;) {
        const reply = await send("project.gitAction", params, id);
        if (!reply.pending) return reply;
      }
    };
    expect(
      await until({ action: "stage", paths: ["src/main.ts"] }, "g1"),
    ).toEqual({});
    const commit = { action: "commit", message: "second" };
    await until(commit, "g2");
    await until(commit, "g2");
    expect(git("log", "--format=%s").trim().split("\n")).toEqual([
      "second",
      "first",
    ]);
    // Nothing left to commit: the failure comes back, not "pending" for ever.
    await expect(until(commit, "g3")).rejects.toThrow();
    await engine.command({
      type: "send",
      commandId: "t",
      sessionId: session,
      text: "Go",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    await expect(until({ action: "stageAll" }, "g4")).rejects.toThrow(
      "running host sessions",
    );
    turns[0].finish();
  });

  it("batches multi-path stage/unstage, keeps project.changes lightweight without calling hostFileDiff, and serves on-demand project.fileDiff", async () => {
    const { send, directory, git } = await repository();
    const until = async (params: object, id: string) => {
      for (;;) {
        const reply = await send("project.gitAction", params, id);
        if (!reply.pending) return reply;
      }
    };
    mkdirSync(join(directory, "batch"), { recursive: true });
    for (let i = 0; i < 32; i++) {
      const name = `file-${String(i).padStart(2, "0")}.ts`;
      writeFileSync(join(directory, "batch", name), `before ${i}\n`);
    }
    writeFileSync(join(directory, "batch", "deleted.ts"), "gone soon\n");
    git("add", ".");
    git("commit", "-q", "-m", "seed batch");

    for (let i = 0; i < 32; i++) {
      const name = `file-${String(i).padStart(2, "0")}.ts`;
      const body =
        i === 0 || i === 1 ? `${"a".repeat(550_000)}\n` : `after ${i}\n`;
      writeFileSync(join(directory, "batch", name), body);
    }
    rmSync(join(directory, "batch", "deleted.ts"));

    const fileDiffSpy = vi.spyOn(workspace, "hostFileDiff");
    const firstReply = await send("project.changes", {
      supportsFileDiff: true,
    });
    const secondReply = await send("project.changes", {
      supportsFileDiff: true,
    });
    expect(fileDiffSpy).not.toHaveBeenCalled();
    expect(firstReply.revision).toBe(secondReply.revision);
    expect(firstReply.files).toHaveLength(33);
    expect(
      firstReply.files.every((f: any) => !("lines" in f) && !("palette" in f)),
    ).toBe(true);
    const deletedEntry = firstReply.files.find(
      (f: any) => f.relative === "batch/deleted.ts",
    );
    expect(deletedEntry).toMatchObject({ status: "deleted", hasDiff: false });
    const firstFile = firstReply.files.find(
      (f: any) => f.relative === "batch/file-00.ts",
    );
    expect(firstFile).toMatchObject({ status: "modified", hasDiff: true });

    // On-demand diff works for any file, including beyond the old 30-file cap.
    const diff31 = await send("project.fileDiff", {
      path: "batch/file-31.ts",
    });
    expect(fileDiffSpy).toHaveBeenCalledTimes(1);
    expect(diff31.lines.length).toBeGreaterThan(0);

    // Oversized file returns tooLarge protection instead of huge lines.
    writeFileSync(
      join(directory, "batch", "huge.ts"),
      `${"x".repeat(1_100_000)}\n`,
    );
    const hugeDiff = await send("project.fileDiff", {
      path: "batch/huge.ts",
    });
    expect(hugeDiff).toMatchObject({
      relative: "batch/huge.ts",
      binary: false,
      tooLarge: true,
      lines: [],
    });

    // Binary file returns binary flag instead of garbled diff lines.
    writeFileSync(
      join(directory, "batch", "bin.dat"),
      Buffer.from([0x00, 0x01, 0x02, 0x03]),
    );
    const binDiff = await send("project.fileDiff", { path: "batch/bin.dat" });
    expect(binDiff).toMatchObject({
      relative: "batch/bin.dat",
      binary: true,
      tooLarge: false,
      lines: [],
    });
    fileDiffSpy.mockRestore();

    const batchPaths = [
      "batch/file-02.ts",
      "batch/file-03.ts",
      "batch/file-04.ts",
    ];
    await expect(
      until({ action: "stage", paths: [...batchPaths, "../outside.ts"] }, "b0"),
    ).rejects.toThrow("outside");
    expect(git("diff", "--cached", "--name-only").trim()).toBe("");

    expect(await until({ action: "stage", paths: batchPaths }, "b1")).toEqual(
      {},
    );
    expect(git("diff", "--cached", "--name-only").trim().split("\n")).toEqual(
      batchPaths,
    );

    // Staged file diff compares HEAD vs index when staged is true or omitted.
    const stagedDiff = await send("project.fileDiff", {
      path: "batch/file-02.ts",
    });
    expect(
      stagedDiff.lines
        .filter((line: any) => line.kind === "add" || line.kind === "del")
        .map((line: any) => [line.kind, line.text]),
    ).toEqual([
      ["del", "before 2"],
      ["add", "after 2"],
    ]);

    // Modifying the working tree after staging allows choosing staged vs unstaged.
    writeFileSync(join(directory, "batch", "file-02.ts"), "working tree 2\n");
    const unstagedOnly = await send("project.fileDiff", {
      path: "batch/file-02.ts",
      staged: false,
    });
    expect(
      unstagedOnly.lines
        .filter((line: any) => line.kind === "add" || line.kind === "del")
        .map((line: any) => [line.kind, line.text]),
    ).toEqual([
      ["del", "after 2"],
      ["add", "working tree 2"],
    ]);
    const stagedOnly = await send("project.fileDiff", {
      path: "batch/file-02.ts",
      staged: true,
    });
    expect(
      stagedOnly.lines
        .filter((line: any) => line.kind === "add" || line.kind === "del")
        .map((line: any) => [line.kind, line.text]),
    ).toEqual([
      ["del", "before 2"],
      ["add", "after 2"],
    ]);

    expect(await until({ action: "unstage", paths: batchPaths }, "b2")).toEqual(
      {},
    );
    expect(git("diff", "--cached", "--name-only").trim()).toBe("");
  });

  it("keeps lines arrays beyond the legacy diff budget unless explicitly opted in", async () => {
    const { send, directory } = await repository();
    for (let i = 0; i < 31; i++)
      writeFileSync(join(directory, i + ".ts"), "new\n");
    const reply = await send("project.changes", { supportsFileDiff: "true" });
    expect(reply.files).toHaveLength(31);
    expect(reply.files.every((f: any) => Array.isArray(f.lines))).toBe(true);
    expect(reply.files[0].lines.length).toBeGreaterThan(0);
    expect(reply.files[30].lines).toEqual([]);
  });

  it("serves project.changes via hostGitWorkingTreeFiles and project.git via hostGitSyncStatus without calling hostGitIndex or reading untracked files", async () => {
    const { send, directory, git } = await repository();
    writeFileSync(join(directory, "src", "main.ts"), "one\nchanged\n");
    writeFileSync(join(directory, "z-untracked.ts"), "u1\nu2\n");

    const indexSpy = vi.spyOn(workspace, "hostGitIndex");
    const syncSpy = vi.spyOn(workspace, "hostGitSyncStatus");
    const treeSpy = vi.spyOn(workspace, "hostGitWorkingTreeFiles");
    const fileDiffSpy = vi.spyOn(workspace, "hostFileDiff");

    const changesReply = await send("project.changes", {
      supportsFileDiff: true,
    });
    expect(indexSpy).not.toHaveBeenCalled();
    expect(fileDiffSpy).not.toHaveBeenCalled();
    expect(treeSpy).toHaveBeenCalledTimes(1);
    expect(changesReply.repository).toBe(true);
    expect(changesReply.branch).toBe("main");
    expect(changesReply.files.map((f: any) => f.relative)).toEqual([
      "src/main.ts",
      "z-untracked.ts",
    ]);
    expect(changesReply.files[1]).toMatchObject({
      relative: "z-untracked.ts",
      status: "untracked",
      additions: 2,
      deletions: 0,
      hasDiff: true,
    });
    expect("lines" in changesReply.files[0]).toBe(false);

    // Detached HEAD returns empty string for branch without calling hostGitIndex.
    git("checkout", "-q", "--detach", "HEAD");
    const detachedChanges = await send("project.changes", {
      supportsFileDiff: true,
    });
    expect(detachedChanges.branch).toBe("");
    expect(detachedChanges.repository).toBe(true);
    expect(indexSpy).not.toHaveBeenCalled();
    expect(fileDiffSpy).not.toHaveBeenCalled();

    // project.git (status) uses lightweight hostGitSyncStatus with <= 4 git calls, 0 gh calls, and 0 untracked file reads.
    execProbes.gitCalls = [];
    execProbes.ghCalls = [];
    execProbes.readFiles = [];
    execProbes.active = true;
    const statusReply = await send("project.git");
    execProbes.active = false;

    expect(indexSpy).not.toHaveBeenCalled();
    expect(syncSpy).toHaveBeenCalledTimes(1);
    expect(execProbes.gitCalls.length).toBeLessThanOrEqual(4);
    expect(execProbes.ghCalls).toHaveLength(0);
    expect(
      execProbes.readFiles.filter((file) => file.endsWith("z-untracked.ts")),
    ).toHaveLength(0);
    expect(statusReply).toMatchObject({
      branch: "",
      files: 2,
      remote: false,
      upstream: false,
      defaultBranch: "",
      ahead: 0,
      behind: 0,
      aheadOfDefault: 0,
      canGenerate: false,
      pr: null,
    });

    indexSpy.mockRestore();
    syncSpy.mockRestore();
    treeSpy.mockRestore();
    fileDiffSpy.mockRestore();
  });

  it("caches PR status and rechecks worktree ownership on project.git, backs off on gh errors, and invalidates on sync/pr actions", async () => {
    const { send, directory, git } = await repository();
    const remote = realpathSync.native(
      mkdtempSync(join(tmpdir(), "natsu-mobile-pr-remote-")),
    );
    cleanups.push(() => rmSync(remote, { recursive: true, force: true }));
    execFileSync("git", ["init", "--bare", "-q"], { cwd: remote });
    git("remote", "add", "origin", remote);
    git("push", "-qu", "origin", "main");
    git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main");

    let ghOutcome:
      | { ok: true; stdout: string }
      | { ok: false; error: Error & Record<string, unknown> } = {
      ok: true,
      stdout: JSON.stringify({
        number: 17,
        title: "Feature PR",
        url: "https://github.com/example/repo/pull/17",
        state: "OPEN",
      }),
    };
    execProbes.ghStub = async (args) => {
      if (args[0] === "pr" && args[1] === "create") {
        return {
          stdout: "https://github.com/example/repo/pull/18\n",
          stderr: "",
        };
      }
      if (!ghOutcome.ok) throw ghOutcome.error;
      return { stdout: ghOutcome.stdout, stderr: "" };
    };

    // On default branch (main): short-circuits with 0 gh calls.
    execProbes.ghCalls = [];
    execProbes.active = true;
    const onDefault = await send("project.git");
    execProbes.active = false;
    expect(onDefault).toMatchObject({
      branch: "main",
      remote: true,
      defaultBranch: "main",
      pr: null,
    });
    expect(execProbes.ghCalls).toHaveLength(0);

    // Create linked worktree on a feature branch.
    const tree = await createHostWorktree(
      directory,
      "feat/mobile-cache",
      "HEAD",
      false,
    );
    cleanups.push(() => rmSync(tree.path, { recursive: true, force: true }));
    writeFileSync(join(tree.path, "wt-untracked.ts"), "untracked-content\n");

    // Cold poll on linked worktree: 1 gh call.
    execProbes.gitCalls = [];
    execProbes.ghCalls = [];
    execProbes.readFiles = [];
    execProbes.active = true;
    const first = await send("project.git", { worktreePath: tree.path });
    expect(first).toMatchObject({
      branch: "feat/mobile-cache",
      files: 1,
      remote: true,
      defaultBranch: "main",
      pr: { number: 17, url: "https://github.com/example/repo/pull/17" },
    });
    expect(execProbes.ghCalls).toHaveLength(1);

    // A warm PR lookup still checks ownership via pure filesystem checks (0 git worktree probes).
    execProbes.gitCalls = [];
    execProbes.ghCalls = [];
    execProbes.readFiles = [];
    const warm = await send("project.git", { worktreePath: tree.path });
    execProbes.active = false;
    expect(warm.pr).toEqual({
      number: 17,
      url: "https://github.com/example/repo/pull/17",
    });
    expect(execProbes.ghCalls).toHaveLength(0);
    expect(
      execProbes.gitCalls.filter(
        (args) => args[0] === "worktree" && args[1] === "list",
      ),
    ).toHaveLength(0);
    expect(
      execProbes.gitCalls.filter((args) => args.includes("--git-common-dir")),
    ).toHaveLength(0);
    expect(
      execProbes.gitCalls.filter(
        (args) => args[0] !== "worktree" && !args.includes("--git-common-dir"),
      ).length,
    ).toBeLessThanOrEqual(4);
    expect(
      execProbes.readFiles.filter((file) => file.endsWith("wt-untracked.ts")),
    ).toHaveLength(0);

    // Simulate gh timeout failure after invalidation -> enters backoff and skips gh on subsequent polls.
    invalidateHostPrCache(tree.path);
    ghOutcome = {
      ok: false,
      error: Object.assign(new Error("Command timed out"), {
        killed: true,
        signal: "SIGTERM",
      }),
    };
    execProbes.ghCalls = [];
    execProbes.active = true;
    expect(
      (await send("project.git", { worktreePath: tree.path })).pr,
    ).toBeNull();
    expect(execProbes.ghCalls).toHaveLength(1);
    expect(
      (await send("project.git", { worktreePath: tree.path })).pr,
    ).toBeNull();
    expect(execProbes.ghCalls).toHaveLength(1);

    // runGitAction("sync") clears PR cache and backoff immediately.
    const runAction = async (params: object, id: string) => {
      for (;;) {
        const reply = await send("project.gitAction", params, id);
        if (!reply?.pending) return reply;
      }
    };
    ghOutcome = {
      ok: true,
      stdout: JSON.stringify({
        number: 18,
        title: "Synced PR",
        url: "https://github.com/example/repo/pull/18",
        state: "OPEN",
      }),
    };
    await runAction(
      {
        action: "sync",
        worktreePath: tree.path,
      },
      "sync-1",
    );
    execProbes.ghCalls = [];
    const afterSync = await send("project.git", { worktreePath: tree.path });
    expect(afterSync.pr).toEqual({
      number: 18,
      url: "https://github.com/example/repo/pull/18",
    });
    expect(execProbes.ghCalls).toHaveLength(1);

    // runGitAction("pr") invalidates PR cache immediately.
    ghOutcome = {
      ok: true,
      stdout: JSON.stringify({
        number: 19,
        title: "Created PR",
        url: "https://github.com/example/repo/pull/19",
        state: "OPEN",
      }),
    };
    const prAction = await runAction(
      {
        action: "pr",
        worktreePath: tree.path,
      },
      "pr-1",
    );
    expect(prAction).toEqual({
      url: "https://github.com/example/repo/pull/18",
    });
    execProbes.ghCalls = [];
    const afterPr = await send("project.git", { worktreePath: tree.path });
    execProbes.active = false;
    expect(afterPr.pr).toEqual({
      number: 19,
      url: "https://github.com/example/repo/pull/19",
    });
    expect(execProbes.ghCalls).toHaveLength(1);
  });
});

describe("notifications", () => {
  const token = "ExponentPushToken[abc]";
  const subscribed = async (disabled: string[] = []) => {
    const context = await setup();
    const { engine, mobile, session, turns } = context;
    mobile.bind({
      engine,
      providers: ["codex"],
      models: async () => ({ models: {}, errors: {} }),
    });
    const paired = await pair(mobile);
    const sent: PushMessage[] = [];
    const push = new MobilePush(mobile, engine, async (messages) => {
      sent.push(...messages);
      return [];
    });
    cleanups.push(() => push.stop());
    const send = (method: string, params: object) =>
      mobile.request(paired.peer, { version: 1, id: method, method, params });
    await send("device.push", { token, disabled, locale: "en" });
    // Started by a desktop, in a session the phone never opened.
    await engine.command({
      type: "send",
      commandId: "desk",
      sessionId: session,
      text: "Deploy the secret project",
    });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const { onEvent } = turns[0].input;
    return { ...context, ...paired, sent, send, onEvent };
  };
  const approval = {
    type: "approval.requested",
    requestId: 1,
    title: "Run deploy",
    kind: "execute",
    request: approvalRequest({ command: "deploy --prod" }),
  } as const;
  const question = {
    type: "question.asked",
    requestId: 2,
    title: "Which server?",
    questions: [
      {
        id: "q",
        prompt: "Which?",
        multiSelect: false,
        allowCustom: false,
        options: [{ id: "a", label: "A" }],
      },
    ],
  } as never;

  it("tells of a question, an approval and the end once each, naming nothing", async () => {
    const { sent, send, onEvent, turns, session, project, mobile } =
      await subscribed();
    onEvent(question);
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    onEvent(approval);
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    onEvent({ type: "message.delta", text: "still here" } as never);
    turns[0].finish();
    await vi.waitFor(() => expect(sent).toHaveLength(3));
    expect(sent.map((message) => message.body)).toEqual([
      "An agent has a question for you",
      "An agent needs your approval",
      "An agent finished",
    ]);
    const wire = JSON.stringify(sent);
    for (const secret of [
      session,
      project.id,
      project.name,
      project.cwd,
      "deploy",
      "secret",
      "Which",
    ])
      expect(wire).not.toContain(secret);
    expect(sent[0].data.node).toBe(mobile.nodeFingerprint());
    expect(
      await send("notification.resolve", { ref: sent[0].data.ref }),
    ).toEqual({
      projectId: project.id,
      sessionId: session,
    });
    expect(await send("notification.resolve", { ref: "made-up" })).toBeNull();
  });

  it("follows each phone's switches, with the old one still covering both", async () => {
    const quiet = await subscribed(["agentApproval"]);
    quiet.onEvent(approval);
    quiet.onEvent(question);
    await vi.waitFor(() => expect(quiet.sent).toHaveLength(1));
    expect(quiet.sent[0].body).toContain("question");
    expect(quiet.mobile.subscriptions("agentApproval")).toEqual([]);
    await quiet.send("device.push", { token, disabled: ["agentInput"] });
    expect(quiet.mobile.subscriptions("agentQuestion")).toEqual([]);
    expect(quiet.mobile.subscriptions("agentFinished")).toHaveLength(1);
  });

  it("stops with the pairing, and stays silent about a turn the person stopped", async () => {
    const { sent, mobile, engine, store, session } = await subscribed();
    await engine.command({
      type: "cancel",
      commandId: "stop",
      sessionId: session,
      runId: store.session(session).runId,
    });
    await vi.waitFor(() => expect(store.session(session).status).toBe("idle"));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(sent).toEqual([]);
    mobile.revoke(mobile.devices()[0].id);
    expect(mobile.subscriptions("agentFinished")).toEqual([]);
    expect(
      Number(
        store.db.prepare("SELECT count(*) AS n FROM mobile_push").get()?.n,
      ),
    ).toBe(0);
  });
});

describe("a desktop managing this host's phones", () => {
  it("enables, invites, revokes and disables over the host's RPC", async () => {
    const { mobile, engine, store } = await setup();
    const sync = vi.fn(async () => {});
    const admin = new HostMobileAdmin(
      mobile,
      {
        sync,
        missing: () => undefined,
        status: () => ({ running: !!mobile.config() }),
      },
      async () => ({
        candidates: [{ host: "100.64.0.1", kind: "tailscale" }],
        tailscale: { state: "running" },
      }),
    );
    const server = createHostServer(engine, ["codex"], undefined, {
      host: mobile,
      secret: "s",
      admin,
    });
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    cleanups.push(
      () => new Promise<void>((resolve) => server.close(() => resolve())),
    );
    const { token } = store.issueDevice("Work PC");
    const rpc = async (
      method: string,
      params: object = {},
      credential = token,
    ) => {
      const response = await fetch(
        `http://127.0.0.1:${(server.address() as { port: number }).port}/rpc`,
        {
          method: "POST",
          headers: {
            Authorization: `Bearer ${credential}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify({
            version: 1,
            environmentId: store.environmentId,
            method,
            params,
          }),
        },
      );
      return {
        status: response.status,
        ...((await response.json()) as { result?: any; error?: string }),
      };
    };
    expect((await rpc("mobile.status", {}, "x".repeat(43))).status).toBe(401);
    const before = (await rpc("environment.describe")).result;
    expect(before.capabilities).toContain("mobile.access");
    expect(before.mobileAccess).toEqual({ enabled: false });
    expect((await rpc("mobile.invite")).error).toContain(
      "Enable mobile access",
    );
    expect(
      (await rpc("mobile.enable", { listen: "203.0.113.9" })).error,
    ).toContain("does not have the address");
    expect((await rpc("mobile.enable", { listen: "0.0.0.0" })).error).toContain(
      "phones should dial",
    );
    const enabled = (
      await rpc("mobile.enable", {
        listen: "127.0.0.1",
        advertise: ["box.tail.ts.net"],
      })
    ).result;
    expect(enabled).toMatchObject({
      enabled: true,
      listen: "127.0.0.1:38416",
      addresses: [{ host: "box.tail.ts.net", port: 38416 }],
      relay: { running: true },
      devices: [],
      fingerprint: mobile.nodeFingerprint(),
    });
    expect(sync).toHaveBeenCalled();
    expect((await rpc("environment.describe")).result.mobileAccess).toEqual({
      enabled: true,
    });
    expect((await rpc("mobile.invite")).result.url).toMatch(
      /^natsu:\/\/pair\?i=/,
    );
    await pair(mobile);
    const [device] = (await rpc("mobile.status")).result.devices;
    expect(
      (await rpc("mobile.revoke", { id: device.id })).result.devices,
    ).toEqual([]);
    expect((await rpc("mobile.revoke", { id: device.id })).error).toBe(
      "Phone not found",
    );
    expect((await rpc("mobile.disable")).result.enabled).toBe(false);
  });

  it("reads this machine's own Tailscale state and leaves out virtual adapters", () => {
    expect(
      readTailscale({
        BackendState: "Running",
        Self: {
          TailscaleIPs: ["100.64.0.1", "fd7a::1"],
          DNSName: "box.tail.ts.net.",
        },
        Peer: { x: { DNSName: "phone.tail.ts.net." } },
      }),
    ).toEqual({
      status: { state: "running", name: "box.tail.ts.net" },
      addresses: ["100.64.0.1", "fd7a::1"],
    });
    expect(readTailscale({ BackendState: "NeedsLogin" }).status.state).toBe(
      "signedOut",
    );
    expect(
      readTailscale({
        BackendState: "Stopped",
        Self: { TailscaleIPs: ["100.64.0.1"] },
      }).addresses,
    ).toEqual([]);
    expect(readTailscale(null).status.state).toBe("stopped");
    const entry = (address: string, internal = false) =>
      ({ address, internal, family: "IPv4" }) as never;
    expect(
      lanCandidates({
        "Wi-Fi": [entry("192.168.1.5"), entry("169.254.1.1")],
        lo: [entry("127.0.0.1", true)],
        "vEthernet (WSL)": [entry("172.20.0.1")],
        docker0: [entry("172.17.0.1")],
      }),
    ).toEqual([{ host: "192.168.1.5", kind: "lan", name: "Wi-Fi" }]);
  });
});

describe("the relay route", () => {
  it("accepts only the relay's secret and forwards peer-tagged frames", async () => {
    const { mobile, engine } = await setup();
    const { peer } = await pair(mobile);
    const server = createHostServer(engine, ["codex"], undefined, {
      host: mobile,
      secret: "relay-secret",
    });
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    cleanups.push(
      () => new Promise<void>((resolve) => server.close(() => resolve())),
    );
    const port = (server.address() as { port: number }).port;
    const post = (body: object, secret = "relay-secret") =>
      fetch(`http://127.0.0.1:${port}/mobile`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${secret}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify(body),
      });
    expect((await post({ op: "gate" }, "wrong")).status).toBe(403);
    expect(await (await post({ op: "gate" })).json()).toEqual({
      result: [{ fingerprint: peer, expires: null }],
    });
    const listed = await (
      await post({ op: "request", peer, request: call("workspace.list") })
    ).json();
    expect(listed.result.projects).toHaveLength(1);
    const refused = await post({
      op: "request",
      peer: "not-a-fingerprint",
      request: call("workspace.list"),
    });
    expect(refused.status).toBe(400);
    expect(await refused.json()).toEqual({ error: "Missing peer" });
  });
});

describe("mobile addresses", () => {
  it("parses addresses as natsu-mobile-link does", () => {
    expect(parseAddress("100.64.0.7")).toEqual({
      host: "100.64.0.7",
      port: 38416,
    });
    expect(parseAddress("box.tail1234.ts.net:4000")).toEqual({
      host: "box.tail1234.ts.net",
      port: 4000,
    });
    expect(parseAddress("[fd7a:115c::1]:5000")).toEqual({
      host: "fd7a:115c::1",
      port: 5000,
    });
    expect(parseAddress("fd7a:115c::1")).toEqual({
      host: "fd7a:115c::1",
      port: 38416,
    });
    expect(() => parseAddress("http://box")).toThrow();
    expect(() => parseAddress("box:0")).toThrow("Invalid address");
  });
});

describe("shared session view cache for mobile watches", () => {
  it("bounds recovery reads, preserves older pages and names the same revision as the watch and catalog", async () => {
    const { store, mobile, session } = await setup();
    const { peer } = await pair(mobile);
    const current = store.session(session);
    const blocks = Array.from({ length: 120 }, (_, i) => [
      {
        id: `u-${i}`,
        role: "user",
        text: `Question ${i}`,
        startedAt: 1000 * (1 + i),
      } as Block,
      {
        id: `a-${i}`,
        role: "assistant",
        text: `Answer ${i} ${"a".repeat(2048)}`,
      } as Block,
    ]).flat();
    const saved = store.save(
      {
        ...current,
        revision: current.revision + 1,
        runId: "active-run",
        status: "running",
        updatedAt: Date.now(),
        session: { ...current.session, busy: true, blocks },
      },
      { type: "seed" },
    );
    const read = (tail?: number) =>
      mobile.request(
        peer,
        call("conversation.read", {
          conversationId: session,
          ...(tail !== undefined && { tail }),
        }),
      ) as Promise<{ messages: object[]; turns: { id: string }[] }>;
    const legacy = await read();
    const latest = await read(3);
    expect(legacy.messages).toHaveLength(200);
    expect(legacy.turns).toHaveLength(30);
    expect(latest).toMatchObject({
      revision: saved.revision,
      updatedAt: saved.updatedAt,
      messages: [],
      older: true,
      busy: true,
      runId: "active-run",
      approvals: [],
      question: null,
    });
    expect(latest.turns).toEqual(legacy.turns.slice(-3));
    expect((await read(0)).turns).toHaveLength(1);
    expect((await read(300)).turns).toEqual(legacy.turns);
    expect(JSON.stringify(latest).length).toBeLessThan(
      JSON.stringify(legacy).length / 5,
    );
    expect(
      await mobile.request(
        peer,
        call("conversation.older", {
          conversationId: session,
          before: latest.turns[0].id,
          limit: 4,
        }),
      ),
    ).toMatchObject({ turns: legacy.turns.slice(-7, -3), older: true });
    expect(await mobile.request(peer, call("workspace.list"))).toMatchObject({
      sessions: [
        expect.objectContaining({
          id: session,
          revision: saved.revision,
          updatedAt: saved.updatedAt,
        }),
      ],
    });
    const watch = mobile.watch(peer, {
      ...call("conversation.watch", { conversationId: session, tail: 3 }),
      watch: true,
    });
    const first = await mobile.next(watch, 0);
    expect(first.frames[0]).toMatchObject({
      revision: saved.revision,
      updatedAt: saved.updatedAt,
      turns: latest.turns,
    });
    expect((await mobile.next(watch, 0)).frames).toEqual([]);
    mobile.closeWatch(watch);
  });

  it("shares view computation across concurrent watches and reclaims cache on close, revoke, and expire", async () => {
    const { store, mobile, session, directory } = await setup();
    const { enrolled, peer } = await pair(mobile);

    const history: Block[] = [];
    const baseAt = Date.UTC(2026, 9, 13, 9);
    for (let i = 0; i < 50; i++) {
      history.push(
        {
          id: `u-${i}`,
          role: "user",
          text: `Prompt ${i}`,
          startedAt: baseAt + i * 60_000,
          durationMs: 5_000,
        } as Block,
        {
          id: `t-${i}`,
          role: "tool",
          text: `Read src/f${i}.ts`,
          tool: {
            kind: "read",
            title: `Read src/f${i}.ts`,
            status: "completed",
          },
        } as Block,
        {
          id: `a-${i}`,
          role: "assistant",
          text: `Answer ${i}`,
        } as Block,
      );
    }

    const activeUser = {
      id: "u-live",
      role: "user",
      text: "Stream live output",
      startedAt: baseAt + 51 * 60_000,
    } as Block;
    const liveReply = {
      id: "a-live",
      role: "assistant",
      text: "Initial stable content ".repeat(100),
      streaming: true,
    } as Block;

    let current = store.session(session);
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        runId: "run-1",
        status: "running",
        updatedAt: Date.now(),
        session: {
          ...current.session,
          cwd: directory,
          busy: true,
          blocks: [...history, activeUser, liveReply],
        },
      },
      { type: "seed" },
    );

    const w1 = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: {
        conversationId: session,
        from: "u-0",
        tail: 60,
        incremental: true,
      },
    });
    const w2 = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: {
        conversationId: session,
        from: "u-0",
        tail: 60,
        incremental: true,
      },
    });
    const w3 = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: {
        conversationId: session,
        from: "u-0",
        tail: 60,
        incremental: false,
      },
    });
    const w4 = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: { conversationId: session, tail: 5, incremental: true },
    });

    // Initial frames
    for (const id of [w1, w2, w3, w4]) {
      const initial = await mobile.next(id, 0);
      expect(initial.frames).toHaveLength(1);
    }

    const sessionViews = (
      mobile as unknown as {
        sessionViews: Map<
          string,
          {
            transcript: {
              turnCache: { turnItems: (...args: unknown[]) => unknown };
            };
          }
        >;
      }
    ).sessionViews;
    expect(sessionViews.has(session)).toBe(true);

    const pendingSpy = vi.spyOn(store, "pendingApprovalBlocks");
    const turnItemsSpy = vi.spyOn(
      sessionViews.get(session)!.transcript.turnCache,
      "turnItems",
    );

    // Streaming delta: all 4 watches wake on the same revision
    const nextBlocks = current.session.blocks.slice();
    nextBlocks[nextBlocks.length - 1] = {
      ...liveReply,
      text: `${liveReply.text} +delta`,
    };
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: Date.now(),
        session: { ...current.session, blocks: nextBlocks },
      },
      { type: "delta" },
      { incremental: true },
    );

    const [f1, f2, f3, f4] = await Promise.all([
      mobile.next(w1, 0),
      mobile.next(w2, 0),
      mobile.next(w3, 0),
      mobile.next(w4, 0),
    ]);

    // Same revision computed approvals and active turn items only once across all 4 watches
    expect(pendingSpy).toHaveBeenCalledTimes(1);
    expect(turnItemsSpy).toHaveBeenCalledTimes(1);

    // Incremental watches with same window get identical patch frames
    expect(f1.frames[0]).toEqual(f2.frames[0]);
    expect(f1.frames[0]).toMatchObject({
      turns: [],
      patches: [
        {
          id: "u-live",
          edits: [
            expect.objectContaining({
              append: " +delta",
            }),
          ],
        },
      ],
    });
    // Non-incremental watch receives full active turn snapshot
    expect(f3.frames[0]).toMatchObject({
      turns: [expect.objectContaining({ id: "u-live" })],
    });
    expect(f3.frames[0]).not.toHaveProperty("patches");
    // Smaller tail watch also receives the active patch
    expect(f4.frames[0]).toMatchObject({
      turns: [],
      patches: [expect.objectContaining({ id: "u-live" })],
    });

    // Approval added -> pendingApprovalBlocks reflects it without full scan
    const approvalBlock = {
      id: "tool-approve",
      role: "tool",
      text: "Run rm",
      tool: { kind: "bash", title: "Run rm", status: "running" },
      approval: {
        requestId: 7,
        request: approvalRequest("Run rm", { detail: "rm -rf /tmp/x" }),
      },
    } as Block;
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: Date.now(),
        session: {
          ...current.session,
          blocks: [...current.session.blocks, approvalBlock],
        },
      },
      { type: "approval" },
      { incremental: true },
    );
    const approvalFrame = (await mobile.next(w1, 0)).frames[0] as {
      approvals?: unknown[];
    };
    expect(approvalFrame.approvals).toHaveLength(1);

    // Question asked -> cleared -> turn settled
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        updatedAt: Date.now(),
        session: {
          ...current.session,
          pendingQuestion: {
            requestId: 9,
            questions: [
              {
                id: "q1",
                prompt: "Proceed?",
                multiSelect: false,
                allowCustom: false,
                options: [{ id: "yes", label: "Yes" }],
              },
            ],
          },
          blocks: current.session.blocks.map((b) =>
            b.id === "tool-approve"
              ? { ...b, approval: { ...b.approval!, decided: "allow" } }
              : b,
          ),
        },
      },
      { type: "question" },
      { incremental: true },
    );
    const questionFrame = (await mobile.next(w1, 0)).frames[0] as {
      approvals?: unknown[];
      question?: { requestId: number } | null;
    };
    expect(questionFrame.approvals).toEqual([]);
    expect(questionFrame.question?.requestId).toBe(9);

    // Turn settles (busy -> false, pendingQuestion -> undefined)
    current = store.save(
      {
        ...current,
        revision: current.revision + 1,
        status: "idle",
        runId: null,
        updatedAt: Date.now(),
        session: {
          ...current.session,
          busy: false,
          pendingQuestion: undefined,
          blocks: current.session.blocks.map((b) =>
            b.id === "u-live"
              ? { ...b, durationMs: 9_000 }
              : b.id === "a-live"
                ? { ...b, streaming: false }
                : b,
          ),
        },
      },
      { type: "settled" },
      { incremental: true },
    );
    const settledFrame = (await mobile.next(w1, 0)).frames[0] as {
      busy?: boolean;
      question?: null;
    };
    expect(settledFrame.busy).toBe(false);
    expect(settledFrame.question).toBeNull();

    // Paging older turns works seamlessly with active session view cache
    const olderPage = (await mobile.request(
      peer,
      call("conversation.older", {
        conversationId: session,
        before: "u-10",
        limit: 5,
      }),
    )) as { turns: { id: string }[]; older: boolean };
    expect(olderPage.turns.map((t) => t.id)).toEqual([
      "u-5",
      "u-6",
      "u-7",
      "u-8",
      "u-9",
    ]);
    expect(olderPage.older).toBe(true);

    // Closing 3 of 4 watches retains cache; closing the last reclaims it
    mobile.closeWatch(w1);
    mobile.closeWatch(w2);
    mobile.closeWatch(w3);
    expect(sessionViews.has(session)).toBe(true);
    mobile.closeWatch(w4);
    expect(sessionViews.has(session)).toBe(false);

    // Expire reclaims cache for idle watches
    const wIdle = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: { conversationId: session, tail: 3, incremental: true },
    });
    await mobile.next(wIdle, 0);
    expect(sessionViews.has(session)).toBe(true);
    const watches = (
      mobile as unknown as { watches: Map<string, { polled: number }> }
    ).watches;
    watches.get(wIdle)!.polled = Date.now() - 120_000;
    (mobile as unknown as { expire: () => void }).expire();
    expect(sessionViews.has(session)).toBe(false);

    // Revoke (endWatches) reclaims cache
    const wRevoke = mobile.watch(peer, {
      version: 1,
      method: "conversation.watch",
      params: { conversationId: session, tail: 3, incremental: true },
    });
    await mobile.next(wRevoke, 0);
    expect(sessionViews.has(session)).toBe(true);
    mobile.revoke(enrolled.deviceId);
    expect(sessionViews.has(session)).toBe(false);
  });
});

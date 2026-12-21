import { afterEach, describe, expect, it, vi } from "vitest";
import { createPrivateKey, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { HostProvider } from "./providers";
import type { SendTurnInput } from "../src/integrations/harness/core/types";
import { HostEngine } from "./engine";
import { HostStore } from "./store";
import { HostMobile, fingerprint, verifyProof, type LinkIdentity } from "./mobile";
import { createHostServer } from "./server";
import { parseAddress } from "./mobile-link";
import phone from "./fixtures/mobile-phone-identity.json";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

/** Stand-ins for the relay's identities: Node only ever hashes these. */
const fakeIdentity = (): LinkIdentity => ({
  certificate: randomBytes(48).toString("base64"),
  privateKey: randomBytes(48).toString("base64"),
});

function proof(invitation: string, key = createPrivateKey({
  key: Buffer.from(phone.privateKey, "base64"),
  format: "der",
  type: "pkcs8",
})) {
  return sign("sha256", Buffer.from(`natsu-mobile-enroll/v1:${invitation}`), {
    key,
    dsaEncoding: "ieee-p1363",
  }).toString("base64");
}

function setup() {
  const directory = mkdtempSync(join(tmpdir(), "natsu-mobile-test-"));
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
  const session = engine.command({
    type: "create",
    commandId: "create",
    projectId: project.id,
    harness: "codex",
    model: "codex:test",
    runtimeMode: "supervised",
  }).sessionId;
  cleanups.push(async () => {
    mobile.close();
    await engine.close();
    store.close();
    rmSync(directory, { recursive: true, force: true });
  });
  return { store, engine, mobile, project, session, turns, identities, directory, provider };
}

const call = (method: string, params: object = {}) => ({ version: 1, id: method, method, params });

/** Enables access, makes an invitation and pairs the fixture phone with it. */
async function pair(mobile: HostMobile) {
  await mobile.enable("127.0.0.1:38416", [{ host: "100.64.0.7", port: 38416 }]);
  const invite = await mobile.invite();
  const decoded = JSON.parse(
    Buffer.from(invite.url.slice("natsu://pair?i=".length), "base64url").toString(),
  );
  const join = fingerprint(decoded.identity.certificate);
  const enrolled = (await mobile.request(
    join,
    call("device.enroll", { certificate: phone.certificate, proof: proof(join), name: "Pixel" }),
  )) as { deviceId: string; fingerprint: string };
  return { invite, decoded, join, enrolled, peer: fingerprint(phone.certificate) };
}

describe("direct phone pairing", () => {
  it("verifies the P-256 proof the relay's identities make, and nothing else", () => {
    const join = "ab".repeat(32);
    expect(verifyProof(phone.certificate, join, proof(join))).toBe(fingerprint(phone.certificate));
    expect(() => verifyProof(phone.certificate, "cd".repeat(32), proof(join))).toThrow(
      "Device could not prove its identity",
    );
    const other = generateKeyPairSync("ec", { namedCurve: "prime256v1" }).privateKey;
    expect(() => verifyProof(phone.certificate, join, proof(join, other))).toThrow(
      "Device could not prove its identity",
    );
    expect(() => verifyProof("bm90IGEgY2VydA==", join, proof(join))).toThrow("Invalid device certificate");
  });

  it("pairs once per invitation and admits the phone instead of the invitation", async () => {
    const { mobile } = setup();
    const { decoded, join, enrolled, peer } = await pair(mobile);
    expect(decoded).toMatchObject({
      version: 1,
      name: "build-box",
      addresses: [{ host: "100.64.0.7", port: 38416 }],
    });
    expect(decoded.fingerprint).toBe(fingerprint((await mobile.identity()).certificate));
    expect(enrolled.fingerprint).toBe(decoded.fingerprint);
    expect(mobile.devices()).toEqual([expect.objectContaining({ name: "Pixel", fingerprint: peer })]);
    expect(mobile.gate()).toEqual([{ fingerprint: peer, expires: null }]);
    await expect(
      mobile.request(join, call("device.enroll", { certificate: phone.certificate, proof: proof(join) })),
    ).rejects.toThrow("Invitation already used or revoked");
  });

  it("keeps one invitation at a time and refuses expired ones", async () => {
    const { mobile, store } = setup();
    await mobile.enable("127.0.0.1:38416", [{ host: "127.0.0.1", port: 38416 }]);
    await mobile.invite();
    await mobile.invite();
    expect(mobile.gate()).toHaveLength(1);
    const [{ fingerprint: join }] = mobile.gate();
    store.db.prepare("UPDATE mobile_invitations SET expires=1").run();
    expect(mobile.gate()).toEqual([]);
    await expect(
      mobile.request(join, call("device.enroll", { certificate: phone.certificate, proof: proof(join) })),
    ).rejects.toThrow("Invitation expired");
  });

  it("checks the device on every request, so revoking and disabling take effect at once", async () => {
    const { mobile } = setup();
    const { enrolled, peer } = await pair(mobile);
    await expect(mobile.request("ef".repeat(32), call("workspace.list"))).rejects.toThrow(
      "Device revoked or not paired",
    );
    await expect(mobile.request(peer, { ...call("workspace.list"), version: 2 })).rejects.toThrow(
      "Update Natsu on both devices",
    );
    await expect(mobile.request(peer, call("conversation.send"))).rejects.toThrow(
      "Unsupported mobile operation",
    );
    mobile.disable();
    await expect(mobile.request(peer, call("workspace.list"))).rejects.toThrow("Mobile access disabled");
    await mobile.enable("127.0.0.1:38416", [{ host: "127.0.0.1", port: 38416 }]);
    await expect(mobile.request(peer, call("workspace.list"))).resolves.toBeTruthy();
    expect(mobile.revoke(enrolled.deviceId)).toBe(true);
    await expect(mobile.request(peer, call("workspace.list"))).rejects.toThrow(
      "Device revoked or not paired",
    );
    expect(mobile.gate()).toEqual([]);
  });

  it("will not replace its identity while phones are paired", async () => {
    const { mobile, store } = setup();
    await pair(mobile);
    store.db.prepare("DELETE FROM metadata WHERE key='mobile.identity'").run();
    await expect(mobile.identity()).rejects.toThrow("Revoke paired phones");
  });
});

describe("what a directly paired phone reads", () => {
  it("lists the host's projects and sessions in the phone's shapes", async () => {
    const { mobile, engine, project, session, turns } = setup();
    const { peer } = await pair(mobile);
    engine.command({ type: "send", commandId: "send", sessionId: session, text: "Fix the build" });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({ type: "approval.requested", requestId: 1, title: "Run npm test?" });
    await vi.waitFor(() => expect(engine.store.session(session).session.blocks.some((b) => b.approval)).toBe(true));
    const workspace = (await mobile.request(peer, call("workspace.list"))) as {
      projects: object[];
      sessions: object[];
      monos: object[];
      push: boolean;
    };
    expect(workspace.projects).toEqual([
      expect.objectContaining({ id: project.id, name: "Repo", machine: "build-box", path: project.cwd }),
    ]);
    expect(workspace.monos).toEqual([]);
    expect(workspace.push).toBe(false);
    expect(workspace.sessions).toEqual([
      expect.objectContaining({ id: session, projectId: project.id, harness: "codex", busy: true, waiting: "approval" }),
    ]);
    const page = await mobile.request(peer, call("sessions.list", { projectId: project.id, query: "nothing" }));
    expect(page).toEqual({ sessions: [], hasMore: false });
    const read = (await mobile.request(peer, call("conversation.read", { conversationId: session }))) as {
      turns: Array<{ id: string }>;
      busy: boolean;
      messages: Array<{ text: string }>;
    };
    expect(read.busy).toBe(true);
    expect(read.turns).toHaveLength(1);
    expect(read.messages[0].text).toBe("Fix the build");
    turns[0].finish();
  });

  it("streams a running turn to a watch and ends it when the phone is revoked", async () => {
    const { mobile, engine, session, turns } = setup();
    const { peer, enrolled } = await pair(mobile);
    const id = mobile.watch(peer, { ...call("conversation.watch", { conversationId: session, incremental: true }), watch: true });
    const first = await mobile.next(id, 0);
    expect(first.frames).toEqual([expect.objectContaining({ busy: false, order: [] })]);
    // Nothing changed: the poll waits, then comes back empty.
    expect((await mobile.next(id, 20)).frames).toEqual([]);
    const waiting = mobile.next(id, 5_000);
    engine.command({ type: "send", commandId: "send", sessionId: session, text: "Write docs" });
    const streamed = await waiting;
    expect(streamed.frames[0]).toMatchObject({ busy: true });
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({ type: "message.delta", text: "Drafting the README" });
    await vi.waitFor(async () => {
      const next = await mobile.next(id, 1_000);
      expect(JSON.stringify(next.frames)).toContain("Drafting the README");
    });
    const blocked = mobile.next(id, 5_000);
    mobile.revoke(enrolled.deviceId);
    expect((await blocked).end).toBeTruthy();
    expect(() => mobile.watch(peer, call("conversation.watch", { conversationId: session }))).toThrow(
      "Device revoked or not paired",
    );
    turns[0].finish();
  });
});

describe("continuing work from a directly paired phone", () => {
  const bound = async () => {
    const context = setup();
    context.mobile.bind({
      engine: context.engine,
      providers: ["codex"],
      models: async () => ({
        models: { codex: [{ id: "codex:gpt-test", harness: "codex", name: "GPT Test", settings: [] }] },
        errors: {},
      }) as never,
    });
    const paired = await pair(context.mobile);
    const send = (method: string, params: object, id = method) =>
      context.mobile.request(paired.peer, { version: 1, id, method, params });
    return { ...context, ...paired, send };
  };

  it("needs a command ID for anything that changes the host", async () => {
    const { mobile, peer, session } = await bound();
    await expect(
      mobile.request(peer, { version: 1, method: "conversation.send", params: { conversationId: session, text: "x" } }),
    ).rejects.toThrow("Missing command ID");
  });

  it("sends once per command ID, even when the phone retries after a lost reply", async () => {
    const { send, session, turns, store } = await bound();
    await send("conversation.send", { conversationId: session, text: "Run the tests" }, "c1");
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    await send("conversation.send", { conversationId: session, text: "Run the tests" }, "c1");
    const users = store.session(session).session.blocks.filter((block) => block.role === "user");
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
        attachments: [{ name: "note.txt", mimeType: "text/plain", data: Buffer.from("hello").toString("base64") }],
      },
      "s1",
    )) as { sessionId: string };
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    const value = store.session(started.sessionId);
    // The project's existing session ran codex:test in supervised mode.
    expect(value.session).toMatchObject({ harness: "codex", model: "codex:test", runtimeMode: "supervised" });
    expect(turns[0].input.attachments).toEqual([expect.objectContaining({ name: "note.txt", size: 5 })]);
    const again = (await send("session.start", { projectId: project.id, text: "Describe this",
      attachments: [{ name: "note.txt", mimeType: "text/plain", data: Buffer.from("hello").toString("base64") }] }, "s1")) as { sessionId: string };
    expect(again.sessionId).toBe(started.sessionId);
    turns[0].finish();
  });

  it("answers only the question it shows and stops only the turn that runs", async () => {
    const { send, session, turns, store, provider } = await bound();
    // Nothing runs yet: a Stop is a no-op, not an error.
    await expect(send("session.cancel", { conversationId: session }, "stop0")).resolves.toBeNull();
    await send("conversation.send", { conversationId: session, text: "Pick one" }, "c1");
    await vi.waitFor(() => expect(turns).toHaveLength(1));
    turns[0].input.onEvent({
      type: "question.asked",
      requestId: 7,
      title: "Which?",
      questions: [{ id: "q", prompt: "Which?", multiSelect: false, allowCustom: false, options: [{ id: "a", label: "A" }] }],
    } as never);
    await vi.waitFor(() => expect(store.session(session).session.pendingQuestion).toBeTruthy());
    await expect(
      send("session.answerQuestion", { conversationId: session, requestId: 6, reply: { kind: "skipped" } }, "a0"),
    ).rejects.toThrow("already answered");
    await send("session.answerQuestion", { conversationId: session, requestId: 7, reply: { kind: "answered", answers: { q: ["A"] } } }, "a1");
    expect(provider.answer).toHaveBeenCalledWith(session, 7, { kind: "answered", answers: { q: ["A"] } });
    await expect(
      send("session.cancel", { conversationId: session, runId: "an-earlier-turn" }, "stop1"),
    ).resolves.toBeNull();
    expect(provider.cancel).not.toHaveBeenCalled();
    await send("session.cancel", { conversationId: session }, "stop2");
    await vi.waitFor(() => expect(provider.cancel).toHaveBeenCalled());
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
    expect(catalog.current).toMatchObject({ harness: "codex", model: "codex:test" });
    await expect(
      send("session.configure", { conversationId: session, harness: "claude", model: "claude:x" }, "cfg0"),
    ).rejects.toThrow("keeps its provider");
    await send("session.configure", { conversationId: session, model: "codex:gpt-test", runtimeMode: "full-access" }, "cfg1");
  });
});

describe("the relay route", () => {
  it("accepts only the relay's secret and forwards peer-tagged frames", async () => {
    const { mobile, engine } = setup();
    const { peer } = await pair(mobile);
    const server = createHostServer(engine, ["codex"], undefined, { host: mobile, secret: "relay-secret" });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    cleanups.push(() => new Promise<void>((resolve) => server.close(() => resolve())));
    const port = (server.address() as { port: number }).port;
    const post = (body: object, secret = "relay-secret") =>
      fetch(`http://127.0.0.1:${port}/mobile`, {
        method: "POST",
        headers: { Authorization: `Bearer ${secret}`, "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
    expect((await post({ op: "gate" }, "wrong")).status).toBe(403);
    expect(await (await post({ op: "gate" })).json()).toEqual({ result: [{ fingerprint: peer, expires: null }] });
    const listed = await (await post({ op: "request", peer, request: call("workspace.list") })).json();
    expect(listed.result.projects).toHaveLength(1);
    const refused = await post({ op: "request", peer: "not-a-fingerprint", request: call("workspace.list") });
    expect(refused.status).toBe(400);
    expect(await refused.json()).toEqual({ error: "Missing peer" });
  });
});

describe("mobile addresses", () => {
  it("parses addresses as natsu-mobile-link does", () => {
    expect(parseAddress("100.64.0.7")).toEqual({ host: "100.64.0.7", port: 38416 });
    expect(parseAddress("box.tail1234.ts.net:4000")).toEqual({ host: "box.tail1234.ts.net", port: 4000 });
    expect(parseAddress("[fd7a:115c::1]:5000")).toEqual({ host: "fd7a:115c::1", port: 5000 });
    expect(parseAddress("fd7a:115c::1")).toEqual({ host: "fd7a:115c::1", port: 38416 });
    expect(() => parseAddress("http://box")).toThrow();
    expect(() => parseAddress("box:0")).toThrow("Invalid address");
  });
});

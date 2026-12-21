import {
  X509Certificate,
  createHash,
  randomBytes,
  randomUUID,
  verify,
} from "node:crypto";
import { hostname } from "node:os";
import { statSync } from "node:fs";
import type {
  HostModelCatalog,
  HostSession,
  RemoteProvider,
} from "../src/features/connections/model/protocol";
import { mobileTranscript } from "../src/features/mobile/model/mobileTranscript";
import {
  turnsBefore,
  watchUpdate,
  watchWindow,
  type WatchBaseline,
} from "../src/features/mobile/model/mobileWatch";
import { resolveModel } from "../src/features/sessions/model/models";
import {
  HARNESS_TITLE,
  RUNTIME_MODES,
  RUNTIME_MODE_HINT,
  RUNTIME_MODE_LABEL,
  hasPendingApproval,
  sessionDisplayTitle,
  type HarnessId,
  type RuntimeMode,
} from "../src/features/sessions/model/session";
import { mobileUsageLimit } from "../src/features/sessions/model/usageLimit";
import type { HostStore } from "./store";
import type { HostEngine } from "./engine";
import { MAX_REMOTE_ATTACHMENT_BYTES, attachmentPath, writeAttachmentChunk } from "./attachments";

/** What a phone's commands run on: the host's engine and its providers. */
export type MobileRuntime = {
  engine: HostEngine;
  providers: RemoteProvider[];
  models: (projectId?: string) => Promise<HostModelCatalog>;
};
const ATTACHMENT_CHUNK = 384 * 1024;

/**
 * Direct phone access to this host (Natsu Mesh, #190). A thin Rust relay
 * (`natsu-host-link`) terminates QUIC and hands each authenticated frame to
 * {@link HostMobile.request} or the watch methods with the TLS peer's
 * certificate fingerprint. Pairing, devices, the catalog and transcripts live
 * here; every call is checked against the device table, not only the relay's
 * TLS gate, so a revocation holds even before the relay refreshes its gate.
 */

/** The phone protocol (`natsu-mobile/1`), as crates/mobile-link speaks it. */
export const MOBILE_VERSION = 1;
export const MOBILE_PORT = 38416;
/** How long an invitation's one-time identity is admitted. */
export const INVITATION_SECONDS = 15 * 60;
/** Each project's most recent sessions in the workspace poll; pages serve the rest. */
const RECENT_SESSIONS = 20;
const SESSION_PAGE_MAX = 100;
const DEFAULT_TAIL = 3;
const MAX_PAGE = 100;
const MAX_WATCHES_PER_DEVICE = 8;
/** A watch the relay stops polling for this long is dropped. */
const WATCH_IDLE_MS = 60_000;

export type LinkIdentity = { certificate: string; privateKey: string };
export type LinkAddress = { host: string; port: number };
export type MobileDevice = {
  id: string;
  name: string;
  fingerprint: string;
  createdAt: number;
};
/** Who the TLS gate admits: paired devices forever, invitations until they expire. */
export type GateEntry = { fingerprint: string; expires: number | null };

type Watch = {
  peer: string;
  sessionId: string;
  tail: number;
  from: string | null;
  incremental: boolean;
  baseline: WatchBaseline | null;
  /** Revision the last frame was built from; a frame is due when it moves. */
  revision: number | null;
  polled: number;
  wake?: () => void;
};

const now = () => Math.floor(Date.now() / 1000);

export function fingerprint(certificate: string): string {
  return createHash("sha256").update(decodeIdentity(certificate)).digest("hex");
}

function decodeIdentity(value: string): Buffer {
  if (value.length > 16_384) throw new Error("Identity is too large");
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(value))
    throw new Error("Invalid identity encoding");
  return Buffer.from(value, "base64");
}

/**
 * Checks the phone's enrollment proof: a P-256 signature, made with the key
 * of the certificate it will connect with, over the invitation it used. Same
 * message as `natsu_mobile_link::verify_proof`. Returns the certificate's
 * fingerprint, which becomes the device's identity.
 */
export function verifyProof(
  certificate: string,
  invitation: string,
  proof: string,
): string {
  let cert: X509Certificate;
  try {
    cert = new X509Certificate(decodeIdentity(certificate));
  } catch {
    throw new Error("Invalid device certificate");
  }
  const key = cert.publicKey;
  if (key.asymmetricKeyType !== "ec" || key.asymmetricKeyDetails?.namedCurve !== "prime256v1")
    throw new Error("Invalid device key");
  const signature = decodeIdentity(proof);
  const valid = verify(
    "sha256",
    Buffer.from(`natsu-mobile-enroll/v1:${invitation}`),
    { key, dsaEncoding: "ieee-p1363" },
    signature,
  );
  if (!valid) throw new Error("Device could not prove its identity");
  return fingerprint(certificate);
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function text(value: unknown, max = 256): string | undefined {
  return typeof value === "string" && value.length > 0 && value.length <= max
    ? value
    : undefined;
}

export class HostMobile {
  private watches = new Map<string, Watch>();
  private runtime?: MobileRuntime;
  private unsubscribe: () => void;

  constructor(
    readonly store: HostStore,
    /** Makes a fresh link identity; the relay does it, since Node cannot sign certificates. */
    private makeIdentity: () => Promise<LinkIdentity>,
    private name: () => string = hostname,
  ) {
    store.db.exec(`
      CREATE TABLE IF NOT EXISTS mobile_devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, fingerprint TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS mobile_invitations (fingerprint TEXT PRIMARY KEY, expires INTEGER NOT NULL);`);
    const listener = (sessionId: string) => {
      for (const watch of this.watches.values())
        if (watch.sessionId === sessionId) watch.wake?.();
    };
    store.saved.add(listener);
    this.unsubscribe = () => store.saved.delete(listener);
  }

  /** Lets phones send, start, answer and stop (#191); without it they only read. */
  bind(runtime: MobileRuntime) {
    this.runtime = runtime;
  }

  close() {
    this.unsubscribe();
    for (const watch of this.watches.values()) watch.wake?.();
    this.watches.clear();
  }

  // MARK: configuration

  private meta(key: string): string | undefined {
    const row = this.store.db
      .prepare("SELECT value FROM metadata WHERE key=?")
      .get(key);
    return row ? String(row.value) : undefined;
  }

  private setMeta(key: string, value: string | undefined) {
    if (value === undefined)
      this.store.db.prepare("DELETE FROM metadata WHERE key=?").run(key);
    else
      this.store.db
        .prepare("INSERT INTO metadata VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .run(key, value);
  }

  /** Where the relay listens and what invitations tell phones to dial. */
  config(): { listen: string; addresses: LinkAddress[] } | null {
    const listen = this.meta("mobile.listen");
    if (!listen) return null;
    const addresses = JSON.parse(this.meta("mobile.addresses") ?? "[]") as LinkAddress[];
    return { listen, addresses };
  }

  async enable(listen: string, addresses: LinkAddress[]) {
    if (!addresses.length || addresses.length > 16)
      throw new Error("Give between 1 and 16 addresses phones can reach");
    await this.identity();
    this.setMeta("mobile.listen", listen);
    this.setMeta("mobile.addresses", JSON.stringify(addresses));
  }

  /** Paired devices stay paired, so enabling again needs no new pairing. */
  disable() {
    this.setMeta("mobile.listen", undefined);
    this.store.db.exec("DELETE FROM mobile_invitations");
  }

  /** This node's link identity, made once and kept with the host's data. */
  async identity(): Promise<LinkIdentity> {
    const saved = this.meta("mobile.identity");
    if (saved) return JSON.parse(saved) as LinkIdentity;
    if (this.devices().length)
      throw new Error("Host mobile identity is missing. Revoke paired phones before making a new one.");
    const identity = await this.makeIdentity();
    this.setMeta("mobile.identity", JSON.stringify(identity));
    return identity;
  }

  // MARK: devices and invitations

  devices(): MobileDevice[] {
    return this.store.db
      .prepare("SELECT id, name, fingerprint, created_at AS createdAt FROM mobile_devices ORDER BY created_at")
      .all() as unknown as MobileDevice[];
  }

  revoke(id: string): boolean {
    const device = this.devices().find((entry) => entry.id === id);
    if (!device) return false;
    this.store.db.prepare("DELETE FROM mobile_devices WHERE id=?").run(id);
    this.endWatches(device.fingerprint);
    return true;
  }

  private device(peer: string): MobileDevice | undefined {
    return this.store.db
      .prepare("SELECT id, name, fingerprint, created_at AS createdAt FROM mobile_devices WHERE fingerprint=?")
      .get(peer) as unknown as MobileDevice | undefined;
  }

  /** One invitation at a time: a new one revokes the last. */
  async invite(): Promise<{ url: string; expires: number }> {
    const config = this.config();
    if (!config) throw new Error("Enable mobile access first: natsu-host mobile enable");
    const node = await this.identity();
    const join = await this.makeIdentity();
    const expires = now() + INVITATION_SECONDS;
    this.store.transaction(() => {
      this.store.db.exec("DELETE FROM mobile_invitations");
      this.store.db
        .prepare("INSERT INTO mobile_invitations VALUES (?, ?)")
        .run(fingerprint(join.certificate), expires);
    });
    const invitation = {
      version: MOBILE_VERSION,
      name: this.name(),
      fingerprint: fingerprint(node.certificate),
      addresses: config.addresses,
      identity: join,
      expires,
    };
    const code = Buffer.from(JSON.stringify(invitation)).toString("base64url");
    return { url: `natsu://pair?i=${code}`, expires };
  }

  cancelInvite() {
    this.store.db.exec("DELETE FROM mobile_invitations");
  }

  gate(): GateEntry[] {
    const devices = this.devices().map((device) => ({
      fingerprint: device.fingerprint,
      expires: null,
    }));
    const invitations = this.store.db
      .prepare("SELECT fingerprint, expires FROM mobile_invitations WHERE expires>?")
      .all(now())
      .map((row) => ({ fingerprint: String(row.fingerprint), expires: Number(row.expires) }));
    return [...devices, ...invitations];
  }

  private enroll(peer: string, params: Record<string, unknown>) {
    const row = this.store.db
      .prepare("SELECT expires FROM mobile_invitations WHERE fingerprint=?")
      .get(peer);
    if (!row) throw new Error("Invitation already used or revoked");
    if (Number(row.expires) <= now()) throw new Error("Invitation expired");
    const certificate = text(params.certificate, 16_384);
    const proof = text(params.proof, 1024);
    if (!certificate) throw new Error("Missing device identity");
    if (!proof) throw new Error("Missing device proof");
    const device = verifyProof(certificate, peer, proof);
    const name = (typeof params.name === "string" ? params.name : "Phone")
      .trim()
      .slice(0, 80) || "Phone";
    const id = randomUUID();
    this.store.transaction(() => {
      this.store.db.prepare("DELETE FROM mobile_devices WHERE fingerprint=?").run(device);
      this.store.db
        .prepare("INSERT INTO mobile_devices VALUES (?, ?, ?, ?)")
        .run(id, name, device, Date.now());
      this.store.db.prepare("DELETE FROM mobile_invitations WHERE fingerprint=?").run(peer);
    });
    return { id, name };
  }

  // MARK: requests

  /** Answers one phone request; throws the error text the phone shows. */
  async request(peer: string, input: unknown): Promise<unknown> {
    const request = record(input);
    if (request.version !== MOBILE_VERSION)
      throw new Error("Update Natsu on both devices");
    const method = text(request.method, 64);
    if (!method) throw new Error("Invalid mobile method");
    if (!request.params || typeof request.params !== "object" || Array.isArray(request.params))
      throw new Error("Invalid mobile parameters");
    const params = request.params as Record<string, unknown>;
    if (!this.config()) throw new Error("Mobile access disabled");
    if (method === "device.enroll") {
      const device = this.enroll(peer, params);
      const config = this.config()!;
      return {
        deviceId: device.id,
        name: this.name(),
        fingerprint: fingerprint((await this.identity()).certificate),
        addresses: config.addresses,
      };
    }
    const device = this.device(peer);
    if (!device) throw new Error("Device revoked or not paired");
    switch (method) {
      case "device.leave":
        this.revoke(device.id);
        return null;
      case "workspace.list":
        return this.workspace();
      case "sessions.list":
        return this.sessionPage(params);
      case "conversation.read":
        return this.read(String(params.conversationId ?? ""));
      case "conversation.older":
        return this.older(params);
      case "models.list":
        return this.models(params);
      case "conversation.send":
      case "session.start":
      case "session.configure":
      case "session.cancel":
      case "session.answerQuestion": {
        const id = text(request.id, 128);
        if (!id) throw new Error("Missing command ID");
        // One namespace per phone, so two phones' command IDs never collide.
        return this.mutate(method, params, `mobile:${device.id}:${id}`);
      }
      default:
        throw new Error("Unsupported mobile operation");
    }
  }

  private workspace() {
    const machine = this.name();
    const projects = this.store.projects().map((project) => ({
      id: project.id,
      name: project.name,
      path: project.cwd,
      machine,
      branch: "",
      color: "",
      additions: 0,
      deletions: 0,
    }));
    const sessions = this.sessions();
    const perProject = new Map<string, number>();
    return {
      projects,
      monos: [],
      sessions: sessions.filter((session) => {
        const count = (perProject.get(session.projectId) ?? 0) + 1;
        perProject.set(session.projectId, count);
        return count <= RECENT_SESSIONS || session.busy;
      }),
      addresses: this.config()?.addresses ?? [],
      push: false,
    };
  }

  /** Every listed session, newest first, as the phone's SessionSummary. */
  private sessions() {
    return this.store
      .projects()
      .flatMap((project) => this.store.summaries(project.id))
      .filter((summary) => !summary.archived && !summary.draft)
      .map((summary) => {
        const harness = summary.harness as HarnessId;
        let waiting: "approval" | "question" | undefined;
        if (summary.needsInput) {
          const session = this.store.session(summary.id).session;
          waiting = hasPendingApproval(session.blocks)
            ? "approval"
            : session.pendingQuestion
              ? "question"
              : undefined;
        }
        return {
          id: summary.id,
          projectId: summary.projectId,
          title: sessionDisplayTitle(summary.title, harness),
          harness,
          model: summary.model ?? "",
          modelName: summary.model ? resolveModel(harness, summary.model).name : undefined,
          branch: "",
          runtimeMode: summary.runtimeMode,
          updatedAt: summary.updatedAt,
          busy: summary.status === "running",
          ...(waiting ? { waiting } : {}),
        };
      })
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  private sessionPage(params: Record<string, unknown>) {
    const projectId = String(params.projectId ?? "");
    const query = String(params.query ?? "").trim().toLowerCase();
    const offset = Math.max(0, Math.floor(Number(params.offset) || 0));
    const limit = Math.min(SESSION_PAGE_MAX, Math.max(1, Math.floor(Number(params.limit) || 30)));
    const since = Number(params.since) || 0;
    const hidden = Array.isArray(params.hiddenHarnesses)
      ? params.hiddenHarnesses.filter((value): value is string => typeof value === "string")
      : [];
    const matches = this.sessions().filter(
      (session) =>
        session.projectId === projectId &&
        (since <= 0 || session.updatedAt >= since) &&
        !hidden.includes(session.harness) &&
        (!query ||
          [session.title, session.model, session.branch].some((value) =>
            value.toLowerCase().includes(query),
          )),
    );
    const page = matches.slice(offset, offset + limit);
    return { sessions: page, hasMore: offset + page.length < matches.length };
  }

  private session(id: string): HostSession {
    if (!text(id)) throw new Error("Missing workspace item");
    return this.store.session(id);
  }

  /** A conversation as the phone shows it, built from `range` of its turns. */
  private conversation(
    value: HostSession,
    range?: (turnIds: string[]) => [number, number],
  ) {
    const session = value.session;
    const busy = value.status === "running" || !!session.busy;
    return {
      busy,
      turns: mobileTranscript(session, {
        busy,
        pendingQuestion: !!session.pendingQuestion,
        backgroundTasks: session.backgroundTasks,
        range,
      }),
      usageLimit: mobileUsageLimit(session),
      question: session.pendingQuestion
        ? {
            requestId: session.pendingQuestion.requestId,
            title: session.pendingQuestion.title,
            questions: session.pendingQuestion.questions,
            autoResolveAt: session.pendingQuestion.autoResolveAt,
          }
        : null,
    };
  }

  private read(id: string) {
    const value = this.session(id);
    let older = false;
    const conversation = this.conversation(value, (turnIds) => {
      const window = watchWindow(turnIds, null, 30);
      older = window.older;
      return [window.start, turnIds.length];
    });
    return {
      id,
      messages: value.session.blocks
        .filter(
          (block) =>
            (block.role === "user" || block.role === "assistant") &&
            !block.internal &&
            !block.draft,
        )
        .slice(-200)
        .map((block) => ({ id: block.id, role: block.role, text: block.text })),
      ...conversation,
      older,
    };
  }

  private older(params: Record<string, unknown>) {
    const value = this.session(String(params.conversationId ?? ""));
    let older = false;
    const conversation = this.conversation(value, (turnIds) => {
      const page = turnsBefore(
        turnIds,
        String(params.before ?? ""),
        Math.min(MAX_PAGE, Math.max(1, Number(params.limit) || DEFAULT_TAIL)),
      );
      older = page.older;
      return [page.start, page.end];
    });
    return { turns: conversation.turns, older };
  }

  // MARK: commands

  private engine(): MobileRuntime {
    if (!this.runtime) throw new Error("Unsupported mobile operation");
    return this.runtime;
  }

  private async mutate(method: string, params: Record<string, unknown>, commandId: string) {
    const { engine } = this.engine();
    switch (method) {
      case "conversation.send": {
        const sessionId = this.session(String(params.conversationId ?? "")).session.id;
        engine.command({
          type: "send",
          commandId,
          sessionId,
          text: typeof params.text === "string" ? params.text : "",
          ...this.attachments(params.attachments, commandId),
        });
        return null;
      }
      case "session.start": {
        const choice = await this.choice(String(params.projectId ?? ""), undefined, params);
        const { sessionId } = engine.command({
          type: "create",
          commandId: `${commandId}:create`,
          projectId: String(params.projectId ?? ""),
          harness: choice.harness,
          model: choice.model,
          modelSettings: choice.modelSettings,
          runtimeMode: choice.runtimeMode,
        });
        engine.command({
          type: "send",
          commandId: `${commandId}:send`,
          sessionId,
          text: typeof params.text === "string" ? params.text : "",
          ...this.attachments(params.attachments, commandId),
        });
        return { sessionId };
      }
      case "session.configure": {
        const value = this.session(String(params.conversationId ?? ""));
        if (params.harness !== undefined && params.harness !== value.session.harness)
          throw new Error("A host session keeps its provider; start a new session to switch");
        const choice = await this.choice(value.projectId, value, params);
        engine.command({
          type: "configure",
          commandId,
          sessionId: value.session.id,
          model: choice.model,
          modelSettings: choice.modelSettings,
          runtimeMode: choice.runtimeMode,
        });
        return null;
      }
      case "session.cancel": {
        const value = this.session(String(params.conversationId ?? ""));
        // The turn the phone saw, when it says; a Stop never ends a later turn.
        const runId = text(params.runId) ?? value.runId;
        if (value.status !== "running" || !runId || runId !== value.runId) return null;
        engine.command({ type: "cancel", commandId, sessionId: value.session.id, runId });
        return null;
      }
      case "session.answerQuestion": {
        const value = this.session(String(params.conversationId ?? ""));
        const question = value.session.pendingQuestion;
        if (!question || question.requestId !== params.requestId || !value.runId)
          throw new Error("This question was already answered");
        engine.command({
          type: "answer",
          commandId,
          sessionId: value.session.id,
          runId: value.runId,
          requestId: question.requestId,
          reply: params.reply,
        });
        return null;
      }
    }
    throw new Error("Unsupported mobile operation");
  }

  /**
   * The phone's inline attachments as host uploads. IDs come from the command,
   * so a retried command rewrites the same files byte for byte.
   */
  private attachments(value: unknown, commandId: string) {
    if (value === undefined) return {};
    if (!Array.isArray(value) || value.length > 20) throw new Error("Invalid attachments");
    const attachments = value.map((entry, index) => {
      const item = record(entry);
      const name = text(item.name, 255);
      const mimeType = text(item.mimeType, 128);
      if (!name || !mimeType || typeof item.data !== "string")
        throw new Error("Invalid attachment");
      const bytes = Buffer.from(item.data, "base64");
      if (bytes.length > MAX_REMOTE_ATTACHMENT_BYTES) throw new Error("Attachment is too large");
      const hash = createHash("sha256").update(`${commandId}:${index}`).digest("hex");
      const id = `${hash.slice(0, 8)}-${hash.slice(8, 12)}-4${hash.slice(13, 16)}-8${hash.slice(17, 20)}-${hash.slice(20, 32)}`;
      let written = 0;
      try {
        written = statSync(attachmentPath(this.store, id)).size;
      } catch {
        /* not uploaded yet */
      }
      if (written !== bytes.length)
        for (let offset = 0; offset < bytes.length || offset === 0; offset += ATTACHMENT_CHUNK) {
          writeAttachmentChunk(this.store, {
            id,
            offset,
            size: bytes.length,
            data: bytes.subarray(offset, offset + ATTACHMENT_CHUNK).toString("base64"),
          });
          if (bytes.length === 0) break;
        }
      const kind = mimeType.startsWith("image/")
        ? "image"
        : mimeType.startsWith("audio/")
          ? "audio"
          : "file";
      return { id, name, mimeType, kind, size: bytes.length };
    });
    return attachments.length ? { attachments } : {};
  }

  /**
   * What a session runs with: the phone's pick where it gave one, else the
   * session's own, else the project's latest session's, else the first model
   * of the first provider the host has.
   */
  private async choice(
    projectId: string,
    current: HostSession | undefined,
    params: Record<string, unknown>,
  ): Promise<{ harness: RemoteProvider; model: string; modelSettings: Record<string, string>; runtimeMode: RuntimeMode }> {
    const { providers, models } = this.engine();
    this.store.project(projectId);
    const base =
      current?.session ??
      this.store.summaries(projectId).find((summary) => !summary.draft && summary.model);
    const catalog = await models(projectId).catch(() => ({ models: {}, errors: {} }) as HostModelCatalog);
    const harness = (
      providers.includes(params.harness as RemoteProvider)
        ? params.harness
        : base && providers.includes(base.harness as RemoteProvider)
          ? base.harness
          : providers[0]
    ) as RemoteProvider | undefined;
    if (!harness) throw new Error("No provider is installed on this host");
    const model =
      text(params.model, 200) ??
      (base?.harness === harness ? base.model : undefined) ??
      catalog.models[harness]?.[0]?.id;
    if (!model) throw new Error(`No ${HARNESS_TITLE[harness as HarnessId] ?? harness} model is available on this host`);
    const settings = record(params.modelSettings);
    const modelSettings = Object.fromEntries(
      Object.entries(
        Object.keys(settings).length
          ? settings
          : ((current?.session.modelSettings as Record<string, unknown> | undefined) ?? {}),
      ).filter((entry): entry is [string, string] => typeof entry[1] === "string"),
    );
    const runtimeMode = (
      RUNTIME_MODES.includes(params.runtimeMode as RuntimeMode)
        ? params.runtimeMode
        : (base?.runtimeMode ?? "supervised")
    ) as RuntimeMode;
    return { harness, model, modelSettings, runtimeMode };
  }

  /** The phone's model sheet for a conversation, or a new session in a project. */
  private async models(params: Record<string, unknown>) {
    const { providers, models } = this.engine();
    const conversation = text(params.conversationId);
    const current = conversation ? this.session(conversation) : undefined;
    const projectId = current?.projectId ?? String(params.projectId ?? "");
    const catalog = await models(projectId);
    const choice = await this.choice(projectId, current, {});
    return {
      harnesses: providers.map((id) => ({ id, label: HARNESS_TITLE[id as HarnessId] ?? id })),
      models: providers.flatMap((harness) =>
        (catalog.models[harness] ?? []).map((entry) => ({
          id: entry.id,
          harness,
          name: entry.name,
          provider: entry.provider?.name,
          settings: entry.settings ?? [],
        })),
      ),
      runtimeModes: RUNTIME_MODES.map((id) => ({
        id,
        label: RUNTIME_MODE_LABEL[id],
        hint: RUNTIME_MODE_HINT[id],
      })),
      current: choice,
    };
  }

  // MARK: watches

  /** Starts a `conversation.watch`; the relay then polls {@link next}. */
  watch(peer: string, input: unknown): string {
    const request = record(input);
    if (request.version !== MOBILE_VERSION)
      throw new Error("Update Natsu on both devices");
    if (request.method !== "conversation.watch")
      throw new Error("Unsupported mobile operation");
    if (!this.config()) throw new Error("Mobile access disabled");
    if (!this.device(peer)) throw new Error("Device revoked or not paired");
    const params = record(request.params);
    const sessionId = text(params.conversationId);
    if (!sessionId) throw new Error("Missing workspace item");
    this.session(sessionId);
    this.expire();
    if ([...this.watches.values()].filter((watch) => watch.peer === peer).length >= MAX_WATCHES_PER_DEVICE)
      throw new Error("Host is busy; try again");
    const id = randomBytes(16).toString("hex");
    this.watches.set(id, {
      peer,
      sessionId,
      tail: Math.min(MAX_PAGE, Math.max(1, Number(params.tail) || DEFAULT_TAIL)),
      from: text(params.from) ?? null,
      incremental: params.incremental === true,
      baseline: null,
      revision: null,
      polled: Date.now(),
    });
    return id;
  }

  /**
   * The watch's next frames, waiting up to `waitMs` for the session to
   * change. `end` says the watch is over, with the reason the phone shows.
   */
  async next(id: string, waitMs = 10_000): Promise<{ frames: object[]; end?: string }> {
    const watch = this.watches.get(id);
    if (!watch) return { frames: [], end: "Watch ended" };
    watch.polled = Date.now();
    const deadline = Date.now() + Math.min(Math.max(0, waitMs), 15_000);
    for (;;) {
      if (!this.watches.has(id)) return { frames: [], end: "Watch ended" };
      if (!this.device(watch.peer)) {
        this.watches.delete(id);
        return { frames: [], end: "Device revoked" };
      }
      let value: HostSession;
      try {
        value = this.store.session(watch.sessionId);
      } catch (error) {
        this.watches.delete(id);
        return { frames: [{ error: (error as Error).message }], end: (error as Error).message };
      }
      if (value.revision !== watch.revision) {
        watch.revision = value.revision;
        const frame = this.frame(watch, value);
        if (frame) return { frames: [frame] };
      }
      const left = deadline - Date.now();
      if (left <= 0) return { frames: [] };
      await new Promise<void>((resolve) => {
        const timer = setTimeout(done, left);
        function done() {
          clearTimeout(timer);
          resolve();
        }
        watch.wake = done;
      });
      watch.wake = undefined;
    }
  }

  private frame(watch: Watch, value: HostSession): object | null {
    let older = false;
    try {
      const conversation = this.conversation(value, (turnIds) => {
        const window = watchWindow(turnIds, watch.from, watch.tail);
        watch.from = window.from;
        older = window.older;
        return [window.start, turnIds.length];
      });
      const next = watchUpdate(
        watch.baseline,
        { ...conversation, older },
        watch.incremental,
      );
      if (!next) return null;
      watch.baseline = next.baseline;
      return next.update;
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  }

  closeWatch(id: string) {
    this.watches.get(id)?.wake?.();
    this.watches.delete(id);
  }

  private endWatches(peer: string) {
    for (const [id, watch] of this.watches)
      if (watch.peer === peer) this.closeWatch(id);
  }

  private expire() {
    const cutoff = Date.now() - WATCH_IDLE_MS;
    for (const [id, watch] of this.watches)
      if (watch.polled < cutoff && !watch.wake) this.watches.delete(id);
  }
}

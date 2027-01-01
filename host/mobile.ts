import {
  createHash,
  randomBytes,
  randomUUID,
  verify,
  X509Certificate,
} from "node:crypto";
import { hostname } from "node:os";
import {
  MAX_REMOTE_ATTACHMENT_BYTES,
  writeAttachmentBuffer,
} from "./attachments";
import { type HostEngine, settledApproval } from "./engine";
import { readProject, runGitAction } from "./mobile-project";
import type {
  HostModelCatalog,
  HostSession,
  HostSessionSummary,
  RemoteProvider,
} from "./shared/features/connections/model/protocol";
import type { ApprovalPrompt } from "./shared/features/mobile/model/mobileApproval";
import {
  MobileTranscriptCache,
  mobileTranscript,
} from "./shared/features/mobile/model/mobileTranscript";
import {
  turnsBefore,
  type WatchBaseline,
  watchUpdate,
  watchWindow,
} from "./shared/features/mobile/model/mobileWatch";
import { resolveModel } from "./shared/features/sessions/model/models";
import {
  type Block,
  HARNESS_TITLE,
  type HarnessId,
  RUNTIME_MODE_HINT,
  RUNTIME_MODE_LABEL,
  RUNTIME_MODES,
  type RuntimeMode,
  sessionDisplayTitle,
} from "./shared/features/sessions/model/session";
import { toolCallLabel } from "./shared/features/sessions/model/transcriptActivity";
import {
  type MobileUsageLimit,
  mobileUsageLimit,
} from "./shared/features/sessions/model/usageLimit";
import type { UserQuestionPrompt } from "./shared/features/sessions/model/userQuestion";
import type { HostStore } from "./store";

/** What a phone's commands run on: the host's engine and its providers. */
export type MobileRuntime = {
  engine: HostEngine;
  providers: RemoteProvider[];
  models: (projectId?: string) => Promise<HostModelCatalog>;
};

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
const READ_TURNS = 30;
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

/** Where a phone is notified, in its language. */
export type PushSubscription = { token: string; locale: "en" | "zh-CN" };
type Accepted =
  | { state: "done"; result: unknown }
  | { state: "running" }
  | { state: "unknown" };
/** Outcomes and notification references are for a phone that was away, not an archive. */
const KEEP_MS = 7 * 24 * 60 * 60 * 1000;
/** How long a Git action holds a request open, and how long its failure is kept. */
const GIT_WAIT_MS = 15_000;
const FAILURE_MS = 60_000;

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
  if (
    key.asymmetricKeyType !== "ec" ||
    key.asymmetricKeyDetails?.namedCurve !== "prime256v1"
  )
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

type SessionRevisionView = {
  revision: number;
  value: HostSession;
  busy: boolean;
  hasPendingApproval: boolean;
  usageLimit: MobileUsageLimit | null;
  question: UserQuestionPrompt | null;
  approvals: ApprovalPrompt[];
  runId: string | null;
};

type SessionViewCache = {
  transcript: MobileTranscriptCache;
  latest?: SessionRevisionView;
};

export class HostMobile {
  private watches = new Map<string, Watch>();
  /** Per-session shared transcript and revision cache, reclaimed when its last watch closes. */
  private sessionViews = new Map<string, SessionViewCache>();
  /** Commands still being carried out, for a phone that asks again meanwhile. */
  private active = new Map<
    string,
    { signature: string; result: Promise<unknown> }
  >();
  private runtime?: MobileRuntime;
  private unsubscribe: () => void;

  constructor(
    readonly store: HostStore,
    /** Makes a fresh link identity; the relay does it, since Node cannot sign certificates. */
    private makeIdentity: () => Promise<LinkIdentity>,
    private name: () => string = hostname,
    private gitWaitMs = GIT_WAIT_MS,
  ) {
    store.db.exec(`
      CREATE TABLE IF NOT EXISTS mobile_devices (id TEXT PRIMARY KEY, name TEXT NOT NULL, fingerprint TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS mobile_invitations (fingerprint TEXT PRIMARY KEY, expires INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS mobile_commands (id TEXT PRIMARY KEY, signature TEXT NOT NULL, result TEXT NOT NULL, at INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS mobile_push (device_id TEXT PRIMARY KEY, token TEXT NOT NULL, disabled TEXT NOT NULL, locale TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS mobile_refs (ref TEXT PRIMARY KEY, session_id TEXT NOT NULL, at INTEGER NOT NULL);`);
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
    this.sessionViews.clear();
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
        .prepare(
          "INSERT INTO metadata VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        )
        .run(key, value);
  }

  /** Where the relay listens and what invitations tell phones to dial. */
  config(): { listen: string; addresses: LinkAddress[] } | null {
    const listen = this.meta("mobile.listen");
    if (!listen) return null;
    const addresses = JSON.parse(
      this.meta("mobile.addresses") ?? "[]",
    ) as LinkAddress[];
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
    const saved = this.savedIdentity();
    if (saved) return saved;
    if (this.devices().length)
      throw new Error(
        "Host mobile identity is missing. Revoke paired phones before making a new one.",
      );
    const identity = await this.makeIdentity();
    this.setMeta("mobile.identity", JSON.stringify(identity));
    return identity;
  }

  savedIdentity(): LinkIdentity | undefined {
    const saved = this.meta("mobile.identity");
    return saved ? (JSON.parse(saved) as LinkIdentity) : undefined;
  }

  /** How phones know this node. */
  nodeFingerprint(): string | undefined {
    const saved = this.savedIdentity();
    return saved && fingerprint(saved.certificate);
  }

  // MARK: devices and invitations

  devices(): MobileDevice[] {
    return this.store.db
      .prepare(
        "SELECT id, name, fingerprint, created_at AS createdAt FROM mobile_devices ORDER BY created_at",
      )
      .all() as unknown as MobileDevice[];
  }

  revoke(id: string): boolean {
    const device = this.devices().find((entry) => entry.id === id);
    if (!device) return false;
    this.store.db.prepare("DELETE FROM mobile_devices WHERE id=?").run(id);
    this.store.db.prepare("DELETE FROM mobile_push WHERE device_id=?").run(id);
    this.endWatches(device.fingerprint);
    return true;
  }

  private device(peer: string): MobileDevice | undefined {
    return this.store.db
      .prepare(
        "SELECT id, name, fingerprint, created_at AS createdAt FROM mobile_devices WHERE fingerprint=?",
      )
      .get(peer) as unknown as MobileDevice | undefined;
  }

  /** One invitation at a time: a new one revokes the last. */
  async invite(): Promise<{ url: string; expires: number }> {
    const config = this.config();
    if (!config)
      throw new Error("Enable mobile access first: natsu-host mobile enable");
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
      .prepare(
        "SELECT fingerprint, expires FROM mobile_invitations WHERE expires>?",
      )
      .all(now())
      .map((row) => ({
        fingerprint: String(row.fingerprint),
        expires: Number(row.expires),
      }));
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
    const name =
      (typeof params.name === "string" ? params.name : "Phone")
        .trim()
        .slice(0, 80) || "Phone";
    const id = randomUUID();
    this.store.transaction(() => {
      this.store.db
        .prepare(
          "DELETE FROM mobile_push WHERE device_id IN (SELECT id FROM mobile_devices WHERE fingerprint=?)",
        )
        .run(device);
      this.store.db
        .prepare("DELETE FROM mobile_devices WHERE fingerprint=?")
        .run(device);
      this.store.db
        .prepare("INSERT INTO mobile_devices VALUES (?, ?, ?, ?)")
        .run(id, name, device, Date.now());
      this.store.db
        .prepare("DELETE FROM mobile_invitations WHERE fingerprint=?")
        .run(peer);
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
    if (
      !request.params ||
      typeof request.params !== "object" ||
      Array.isArray(request.params)
    )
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
        return this.read(String(params.conversationId ?? ""), params.tail);
      case "conversation.markRead": {
        const id = text(params.conversationId);
        const replyId = text(params.replyId);
        if (!id || !replyId) throw new Error("Missing reply identity");
        return { changed: this.engine().engine.markReplyRead(id, replyId) };
      }
      case "conversation.older":
        return this.older(params);
      case "models.list":
        return this.models(params);
      case "project.worktrees":
      case "project.changes":
      case "project.fileDiff":
      case "project.files":
      case "project.file":
      case "project.search":
      case "project.git":
        return readProject(
          method,
          this.store.project(String(params.projectId ?? "")).cwd,
          params,
        );
      case "project.gitAction": {
        const id = text(request.id, 128);
        if (!id) throw new Error("Missing command ID");
        const outcome = this.once(
          method,
          params,
          `mobile:${device.id}:${id}`,
          device,
        );
        // A push can outlast a request: the phone asks again under the same ID.
        outcome.catch(() => {});
        return Promise.race([
          outcome,
          new Promise((resolve) =>
            setTimeout(resolve, this.gitWaitMs, { pending: true }).unref(),
          ),
        ]);
      }
      case "device.push":
        this.subscribe(device.id, params);
        return null;
      case "notification.resolve":
        return this.resolve(params);
      case "command.status":
        return this.accepted(device, params);
      case "conversation.send":
      case "session.start":
      case "session.configure":
      case "session.cancel":
      case "session.decideApproval":
      case "session.answerQuestion": {
        const id = text(request.id, 128);
        if (!id) throw new Error("Missing command ID");
        // One namespace per phone, so two phones' command IDs never collide.
        return this.once(method, params, `mobile:${device.id}:${id}`, device);
      }
      default:
        throw new Error("Unsupported mobile operation");
    }
  }

  private workspace() {
    const machine = this.name();
    const sessions = this.sessions(this.store.allSummaries());
    const unread = new Map<string, number>();
    for (const session of sessions)
      if (session.unreadReplyId)
        unread.set(session.projectId, (unread.get(session.projectId) ?? 0) + 1);
    const projects = this.store.projects().map((project) => ({
      id: project.id,
      unreadSessions: unread.get(project.id) ?? 0,
      name: project.name,
      path: project.cwd,
      machine,
      branch: "",
      color: "",
      additions: 0,
      deletions: 0,
    }));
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
      push: !!this.runtime,
    };
  }

  /** Every listed session, newest first, as the phone's SessionSummary. */
  private sessions(summaries: HostSessionSummary[]) {
    return summaries
      .filter(
        (summary) => !summary.archived && !(summary.draftOnly ?? summary.draft),
      )
      .map((summary) => {
        const harness = summary.harness as HarnessId;
        return {
          id: summary.id,
          projectId: summary.projectId,
          title: sessionDisplayTitle(summary.title, harness),
          harness,
          model: summary.model ?? "",
          modelName: summary.model
            ? resolveModel(harness, summary.model).name
            : undefined,
          branch: "",
          runtimeMode: summary.runtimeMode,
          updatedAt: summary.updatedAt,
          revision: summary.revision,
          unreadReplyId: summary.unreadReplyId ?? null,
          busy: summary.status === "running",
          ...(summary.waiting ? { waiting: summary.waiting } : {}),
        };
      })
      .sort((a, b) => b.updatedAt - a.updatedAt);
  }

  private sessionPage(params: Record<string, unknown>) {
    const projectId = String(params.projectId ?? "");
    const query = String(params.query ?? "")
      .trim()
      .toLowerCase();
    const offset = Math.max(0, Math.floor(Number(params.offset) || 0));
    const limit = Math.min(
      SESSION_PAGE_MAX,
      Math.max(1, Math.floor(Number(params.limit) || 30)),
    );
    const since = Number(params.since) || 0;
    const hidden = Array.isArray(params.hiddenHarnesses)
      ? params.hiddenHarnesses.filter(
          (value): value is string => typeof value === "string",
        )
      : [];
    const matches = this.sessions(this.store.summaries(projectId)).filter(
      (session) =>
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

  private sessionView(sessionId: string): SessionViewCache {
    let view = this.sessionViews.get(sessionId);
    if (!view) {
      view = { transcript: new MobileTranscriptCache() };
      this.sessionViews.set(sessionId, view);
    }
    return view;
  }

  private buildRevisionView(value: HostSession): SessionRevisionView {
    const session = value.session;
    const busy = value.status === "running" || !!session.busy;
    const pendingBlocks = this.store.pendingApprovalBlocks(value);
    return {
      revision: value.revision,
      value,
      busy,
      hasPendingApproval: pendingBlocks.length > 0,
      usageLimit: mobileUsageLimit(session),
      question: session.pendingQuestion
        ? {
            requestId: session.pendingQuestion.requestId,
            title: session.pendingQuestion.title,
            questions: session.pendingQuestion.questions,
            autoResolveAt: session.pendingQuestion.autoResolveAt,
          }
        : null,
      approvals:
        value.status === "running" && value.runId
          ? this.approvalsFromBlocks(value, pendingBlocks)
          : [],
      runId: value.status === "running" ? (value.runId ?? null) : null,
    };
  }

  /** A conversation as the phone shows it, built from `range` of its turns. */
  private conversation(
    value: HostSession,
    range?: (turnIds: string[]) => [number, number],
    sessionView?: SessionViewCache,
  ) {
    const session = value.session;
    let shared = sessionView?.latest;
    if (
      !shared ||
      shared.revision !== value.revision ||
      shared.value !== value
    ) {
      shared = this.buildRevisionView(value);
      if (sessionView) sessionView.latest = shared;
    }
    return {
      busy: shared.busy,
      turns: mobileTranscript(
        { ...session, blocks: this.store.mobileBlocks(value) },
        {
          busy: shared.busy,
          pendingQuestion: !!session.pendingQuestion,
          backgroundTasks: session.backgroundTasks,
          hasPendingApproval: shared.hasPendingApproval,
          cache: sessionView?.transcript,
          range,
        },
      ),
      usageLimit: shared.usageLimit,
      question: shared.question,
      approvals: shared.approvals,
      runId: shared.runId,
      // A direct Host rejects a second send while its turn is running.
      followUp: shared.busy ? "wait" : null,
    };
  }

  private approvalsFromBlocks(
    value: HostSession,
    blocks: Block[],
  ): ApprovalPrompt[] {
    return blocks.map((block) => {
      const { requestId, request } = block.approval!;
      const prompt = {
        title: toolCallLabel(block, value.session.cwd),
        detail: request?.detail ?? "",
        complete: request?.complete === true,
        allowOnce: request?.once !== false,
      };
      const shown = createHash("sha256")
        .update(JSON.stringify(prompt))
        .digest("hex")
        .slice(0, 16);
      return { instance: `${value.runId}:${requestId}:${shown}`, ...prompt };
    });
  }

  /**
   * The approvals waiting on a turn. Each is named by its turn, its request and
   * what it shows, so a decision only ever lands on what the person read.
   */
  approvals(value: HostSession): ApprovalPrompt[] {
    if (value.status !== "running" || !value.runId) return [];
    return this.approvalsFromBlocks(
      value,
      this.store.pendingApprovalBlocks(value),
    );
  }

  private read(id: string, requested: unknown) {
    const value = this.session(id);
    // An explicit tail opts into a compact turn-shaped snapshot. Older
    // clients still receive the full flat list alongside their last 30 turns.
    const tail =
      typeof requested === "number" && Number.isSafeInteger(requested)
        ? Math.max(1, Math.min(READ_TURNS, requested))
        : null;
    let older = false;
    const conversation = this.conversation(
      value,
      (turnIds) => {
        const window = watchWindow(turnIds, null, tail ?? READ_TURNS);
        older = window.older;
        return [window.start, turnIds.length];
      },
      this.sessionViews.get(value.session.id),
    );
    return {
      id,
      revision: value.revision,
      updatedAt: value.updatedAt,
      messages:
        tail !== null
          ? []
          : value.session.blocks
              .filter(
                (block) =>
                  (block.role === "user" || block.role === "assistant") &&
                  !block.internal &&
                  !block.draft,
              )
              .slice(-200)
              .map((block) => ({
                id: block.id,
                role: block.role,
                text: block.text,
              })),
      ...conversation,
      older,
    };
  }

  private older(params: Record<string, unknown>) {
    const value = this.session(String(params.conversationId ?? ""));
    let older = false;
    const conversation = this.conversation(
      value,
      (turnIds) => {
        const page = turnsBefore(
          turnIds,
          String(params.before ?? ""),
          Math.min(MAX_PAGE, Math.max(1, Number(params.limit) || DEFAULT_TAIL)),
        );
        older = page.older;
        return [page.start, page.end];
      },
      this.sessionViews.get(value.session.id),
    );
    return { turns: conversation.turns, older };
  }

  // MARK: commands

  private engine(): MobileRuntime {
    if (!this.runtime) throw new Error("Unsupported mobile operation");
    return this.runtime;
  }

  /** Runs a phone's command once: asked again, it answers with the first outcome. */
  private async once(
    method: string,
    params: Record<string, unknown>,
    commandId: string,
    device: MobileDevice,
  ): Promise<unknown> {
    const signature = createHash("sha256")
      .update(JSON.stringify([method, params]))
      .digest("hex");
    const reused = "Command ID was already used with different input";
    const row = this.store.db
      .prepare("SELECT signature, result FROM mobile_commands WHERE id=?")
      .get(commandId);
    if (row) {
      if (row.signature !== signature) throw new Error(reused);
      return JSON.parse(String(row.result));
    }
    const active = this.active.get(commandId);
    if (active) {
      if (active.signature !== signature) throw new Error(reused);
      return active.result;
    }
    const result = this.mutate(method, params, commandId, device);
    this.active.set(commandId, { signature, result });
    try {
      const value = await result;
      const at = Date.now();
      this.store.db
        .prepare("DELETE FROM mobile_commands WHERE at<?")
        .run(at - KEEP_MS);
      this.store.db
        .prepare("INSERT OR REPLACE INTO mobile_commands VALUES (?, ?, ?, ?)")
        .run(commandId, signature, JSON.stringify(value ?? null), at);
      this.active.delete(commandId);
      return value;
    } catch (error) {
      // A Git action may fail between two asks; keep the failure to hand over
      // instead of running it again. Others may be retried at once.
      if (method === "project.gitAction")
        setTimeout(() => this.active.delete(commandId), FAILURE_MS).unref();
      else this.active.delete(commandId);
      throw error;
    }
  }

  /** What became of a command whose reply the phone lost. */
  private accepted(
    device: MobileDevice,
    params: Record<string, unknown>,
  ): Accepted {
    const id = text(params.commandId, 128);
    if (!id) throw new Error("Missing command ID");
    const commandId = `mobile:${device.id}:${id}`;
    if (this.active.has(commandId)) return { state: "running" };
    const row = this.store.db
      .prepare("SELECT result FROM mobile_commands WHERE id=?")
      .get(commandId);
    if (row) return { state: "done", result: JSON.parse(String(row.result)) };
    // The host may have stopped between carrying it out and noting the outcome.
    if (this.store.accepted(commandId)) return { state: "done", result: null };
    const started = this.store.accepted(`${commandId}:send`);
    if (started)
      return { state: "done", result: { sessionId: started.sessionId } };
    return { state: "unknown" };
  }

  /** The commands above wait for a model catalog; the phone may be revoked meanwhile. */
  private stillPaired(device: MobileDevice) {
    if (!this.config() || !this.device(device.fingerprint))
      throw new Error("Device revoked or not paired");
  }

  private async mutate(
    method: string,
    params: Record<string, unknown>,
    commandId: string,
    device: MobileDevice,
  ): Promise<unknown> {
    const { engine } = this.engine();
    switch (method) {
      case "project.gitAction": {
        const project = this.store.project(String(params.projectId ?? ""));
        return engine.withIdleProject(project.id, () =>
          runGitAction(project.cwd, params),
        );
      }
      case "conversation.send": {
        const sessionId = this.session(String(params.conversationId ?? ""))
          .session.id;
        const attachments = await this.attachments(
          params.attachments,
          commandId,
        );
        this.stillPaired(device);
        await engine.command({
          type: "send",
          commandId,
          sessionId,
          text: typeof params.text === "string" ? params.text : "",
          ...attachments,
        });
        return null;
      }
      case "session.start": {
        const choice = await this.choice(
          String(params.projectId ?? ""),
          undefined,
          params,
        );
        const attachments = await this.attachments(
          params.attachments,
          commandId,
        );
        this.stillPaired(device);
        const { sessionId } = await engine.command({
          type: "create",
          commandId: `${commandId}:create`,
          projectId: String(params.projectId ?? ""),
          harness: choice.harness,
          model: choice.model,
          modelSettings: choice.modelSettings,
          runtimeMode: choice.runtimeMode,
        });
        await engine.command({
          type: "send",
          commandId: `${commandId}:send`,
          sessionId,
          text: typeof params.text === "string" ? params.text : "",
          ...attachments,
        });
        return { sessionId };
      }
      case "session.configure": {
        const value = this.session(String(params.conversationId ?? ""));
        if (
          params.harness !== undefined &&
          params.harness !== value.session.harness
        )
          throw new Error(
            "A host session keeps its provider; start a new session to switch",
          );
        const choice = await this.choice(value.projectId, value, params);
        this.stillPaired(device);
        await engine.command({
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
        if (value.status !== "running" || !runId || runId !== value.runId)
          return null;
        await engine.command({
          type: "cancel",
          commandId,
          sessionId: value.session.id,
          runId,
        });
        return null;
      }
      case "session.decideApproval": {
        const value = this.session(String(params.conversationId ?? ""));
        const { decision } = params;
        if (decision !== "allow" && decision !== "deny")
          throw new Error("Invalid decision");
        const instance = text(params.instance) ?? "";
        const [runId, requestId] = instance.split(":");
        const prompt = this.approvals(value).find(
          (entry) => entry.instance === instance,
        );
        if (!prompt)
          throw new Error(
            runId === value.runId && /^\d+$/.test(requestId ?? "")
              ? settledApproval(value.session, Number(requestId))
              : "This request is no longer waiting",
          );
        if (decision === "allow" && !prompt.allowOnce)
          throw new Error(
            "This agent cannot allow a single request; decide on the desktop",
          );
        if (decision === "allow" && !prompt.complete)
          throw new Error(
            "The full request cannot be shown here; decide on the desktop",
          );
        await engine.command(
          {
            type: "approve",
            commandId,
            sessionId: value.session.id,
            runId: value.runId,
            requestId: Number(requestId),
            decision,
          },
          { device: device.name },
        );
        return null;
      }
      case "session.answerQuestion": {
        const value = this.session(String(params.conversationId ?? ""));
        const question = value.session.pendingQuestion;
        if (
          !question ||
          question.requestId !== params.requestId ||
          !value.runId
        )
          throw new Error("This question was already answered");
        await engine.command({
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
  private async attachments(value: unknown, commandId: string) {
    if (value === undefined) return {};
    if (!Array.isArray(value) || value.length > 20)
      throw new Error("Invalid attachments");
    const parsed = value.map((entry, index) => {
      const item = record(entry);
      const name = text(item.name, 255);
      const mimeType = text(item.mimeType, 128);
      if (!name || !mimeType || typeof item.data !== "string")
        throw new Error("Invalid attachment");
      const bytes = Buffer.from(item.data, "base64");
      if (bytes.length > MAX_REMOTE_ATTACHMENT_BYTES)
        throw new Error("Attachment is too large");
      const hash = createHash("sha256")
        .update(`${commandId}:${index}`)
        .digest("hex");
      const id = `${hash.slice(0, 8)}-${hash.slice(8, 12)}-4${hash.slice(13, 16)}-8${hash.slice(17, 20)}-${hash.slice(20, 32)}`;
      const kind = mimeType.startsWith("image/")
        ? "image"
        : mimeType.startsWith("audio/")
          ? "audio"
          : "file";
      return { id, name, mimeType, kind, size: bytes.length, bytes };
    });
    await Promise.all(
      parsed.map((item) =>
        writeAttachmentBuffer(this.store, item.id, item.bytes),
      ),
    );
    const attachments = parsed.map(({ bytes: _bytes, ...meta }) => meta);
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
    preloadedCatalog?: HostModelCatalog,
  ): Promise<{
    harness: RemoteProvider;
    model: string;
    modelSettings: Record<string, string>;
    runtimeMode: RuntimeMode;
  }> {
    const { providers, models } = this.engine();
    this.store.project(projectId);
    const base =
      current?.session ??
      this.store
        .summaries(projectId)
        .find(
          (summary) => !(summary.draftOnly ?? summary.draft) && summary.model,
        );
    const catalog =
      preloadedCatalog ??
      (await models(projectId).catch(
        () => ({ models: {}, errors: {} }) as HostModelCatalog,
      ));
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
    if (!model)
      throw new Error(
        `No ${HARNESS_TITLE[harness as HarnessId] ?? harness} model is available on this host`,
      );
    const settings = record(params.modelSettings);
    const modelSettings = Object.fromEntries(
      Object.entries(
        Object.keys(settings).length
          ? settings
          : ((current?.session.modelSettings as
              | Record<string, unknown>
              | undefined) ?? {}),
      ).filter(
        (entry): entry is [string, string] => typeof entry[1] === "string",
      ),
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
    const choice = await this.choice(projectId, current, {}, catalog);
    return {
      harnesses: providers.map((id) => ({
        id,
        label: HARNESS_TITLE[id as HarnessId] ?? id,
      })),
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

  // MARK: notifications

  private subscribe(deviceId: string, params: Record<string, unknown>) {
    if (params.token === null || params.token === undefined) {
      this.store.db
        .prepare("DELETE FROM mobile_push WHERE device_id=?")
        .run(deviceId);
      return;
    }
    const token = text(params.token);
    if (!token || !/^Expo(nent)?PushToken\[[^\]]+\]$/.test(token))
      throw new Error("Invalid push token");
    const disabled = (Array.isArray(params.disabled) ? params.disabled : [])
      .filter(
        (value): value is string =>
          typeof value === "string" && value.length <= 64,
      )
      .slice(0, 16);
    this.store.db
      .prepare("INSERT OR REPLACE INTO mobile_push VALUES (?, ?, ?, ?)")
      .run(
        deviceId,
        token,
        JSON.stringify(disabled),
        params.locale === "zh-CN" ? "zh-CN" : "en",
      );
  }

  /** The paired phones that want to hear of `category`; none while access is off. */
  subscriptions(category: string): PushSubscription[] {
    if (!this.config()) return [];
    return this.store.db
      .prepare(
        "SELECT token, disabled, locale FROM mobile_push WHERE device_id IN (SELECT id FROM mobile_devices)",
      )
      .all()
      .filter((row) => {
        const off = JSON.parse(String(row.disabled)) as string[];
        // Before questions and approvals were told apart, one switch covered both.
        return (
          !off.includes(category) &&
          !(category !== "agentFinished" && off.includes("agentInput"))
        );
      })
      .map((row) => ({
        token: String(row.token),
        locale: row.locale === "zh-CN" ? "zh-CN" : "en",
      }));
  }

  forgetTokens(tokens: string[]) {
    for (const token of tokens)
      this.store.db.prepare("DELETE FROM mobile_push WHERE token=?").run(token);
  }

  /** A name for a session that means nothing off this host. */
  reference(sessionId: string): string {
    const ref = randomBytes(16).toString("base64url");
    const at = Date.now();
    this.store.db
      .prepare("DELETE FROM mobile_refs WHERE at<?")
      .run(at - KEEP_MS);
    this.store.db
      .prepare("INSERT INTO mobile_refs VALUES (?, ?, ?)")
      .run(ref, sessionId, at);
    return ref;
  }

  private resolve(params: Record<string, unknown>) {
    const row = this.store.db
      .prepare("SELECT session_id AS id FROM mobile_refs WHERE ref=?")
      .get(text(params.ref) ?? "");
    if (!row) return null;
    try {
      const value = this.store.session(String(row.id));
      return { projectId: value.projectId, sessionId: value.session.id };
    } catch {
      return null; // deleted since
    }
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
    if (
      [...this.watches.values()].filter((watch) => watch.peer === peer)
        .length >= MAX_WATCHES_PER_DEVICE
    )
      throw new Error("Host is busy; try again");
    const id = randomBytes(16).toString("hex");
    this.watches.set(id, {
      peer,
      sessionId,
      tail: Math.min(
        MAX_PAGE,
        Math.max(1, Number(params.tail) || DEFAULT_TAIL),
      ),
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
  async next(
    id: string,
    waitMs = 10_000,
  ): Promise<{ frames: object[]; end?: string }> {
    const watch = this.watches.get(id);
    if (!watch) return { frames: [], end: "Watch ended" };
    watch.polled = Date.now();
    const deadline = Date.now() + Math.min(Math.max(0, waitMs), 15_000);
    for (;;) {
      if (!this.watches.has(id)) return { frames: [], end: "Watch ended" };
      if (!this.device(watch.peer)) {
        this.deleteWatch(id);
        return { frames: [], end: "Device revoked" };
      }
      let value: HostSession;
      try {
        value = this.store.session(watch.sessionId);
      } catch (error) {
        this.deleteWatch(id);
        return {
          frames: [{ error: (error as Error).message }],
          end: (error as Error).message,
        };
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
      const view = this.sessionView(watch.sessionId);
      const conversation = this.conversation(
        value,
        (turnIds) => {
          const window = watchWindow(turnIds, watch.from, watch.tail);
          watch.from = window.from;
          older = window.older;
          return [window.start, turnIds.length];
        },
        view,
      );
      const next = watchUpdate(
        watch.baseline,
        { ...conversation, older },
        watch.incremental,
      );
      if (!next) return null;
      watch.baseline = next.baseline;
      return {
        ...next.update,
        followUp: conversation.followUp,
        revision: value.revision,
        updatedAt: value.updatedAt,
      };
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  }

  private deleteWatch(id: string) {
    const watch = this.watches.get(id);
    if (!watch) return;
    this.watches.delete(id);
    for (const active of this.watches.values())
      if (active.sessionId === watch.sessionId) return;
    this.sessionViews.delete(watch.sessionId);
  }

  closeWatch(id: string) {
    this.watches.get(id)?.wake?.();
    this.deleteWatch(id);
  }

  private endWatches(peer: string) {
    for (const [id, watch] of this.watches)
      if (watch.peer === peer) this.closeWatch(id);
  }

  private expire() {
    const cutoff = Date.now() - WATCH_IDLE_MS;
    for (const [id, watch] of this.watches)
      if (watch.polled < cutoff && !watch.wake) this.deleteWatch(id);
  }
}

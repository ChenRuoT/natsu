import {
  nativeModelId,
  setHarnessModels,
} from "../../../../features/sessions/model/models";
import type {
  Attachment,
  RuntimeMode,
} from "../../../../features/sessions/model/session";
import { AcpClient, type AcpHandlers } from "../../core/acp";
import { AcpSubagents } from "../../core/acpSubagents";
import { acpApprovalRequest, acpToolInput } from "../../core/approvalRequest";
import {
  killChild,
  resolveDshBinary,
  spawnChild,
  unwatchChild,
  watchChild,
  writeHarnessAttachment,
} from "../../core/child";
import { JsonRpcError } from "../../core/jsonRpc";
import type {
  ApprovalDecision,
  HarnessEvent,
  SendTurnInput,
} from "../../core/types";
import {
  antigravitySessionCapabilities,
  asRecord,
  extractModelConfigId,
  permissionOptionId,
  permissionRequestFromAcp,
  readConfigOptions,
  resolveSettingConfigId,
  type SessionConfigOption,
  sessionIdFromResult,
} from "../antigravity/antigravityProtocol";
import { beginDshTurn, dshPermissionMode } from "./dshLog";
import {
  dshAcceptsImages,
  dshError,
  dshEventsFromUpdate,
  dshModelsFromSession,
  dshModelValue,
  dshPromptBlocks,
  isMissingDshSession,
} from "./dshProtocol";

type SessionSetupResult = {
  sessionId?: string;
  session_id?: string;
  configOptions?: unknown;
};

/** What a streamed tool call said about itself, for approvals that cite only its id. */
type ToolCallInfo = {
  title?: string;
  kind?: string;
  preview?: Extract<HarnessEvent, { type: "tool.updated" }>["preview"];
  /** What the call was given, for an approval that only cites it. */
  input?: Record<string, unknown>;
};

type Live = {
  threadId: string;
  /** Generation-scoped child id (`thread#n`): a recycled process can never
   *  deliver stdout to or take writes from a different generation. */
  childKey: string;
  subagents: AcpSubagents;
  acp: AcpClient;
  acpSessionId: string;
  binary: string;
  createdMode?: ReturnType<typeof dshPermissionMode>;
  cwd: string;
  modelConfigId: string;
  configOptions: SessionConfigOption[];
  /** The current model accepts inline images (dsh decides per model). */
  images: boolean;
  muteUpdates: boolean;
  cancelled: boolean;
  /** Server state is unknowable after a mid-prompt cancel; recycle before reuse. */
  stale: boolean;
  runtimeMode: RuntimeMode;
  planning: boolean;
  onEvent: (event: HarnessEvent) => void;
  approvals: Map<number, (decision: ApprovalDecision) => void>;
  toolCalls: Map<string, ToolCallInfo>;
  promptInFlight: boolean;
  turnActive: boolean;
  stallNotified: boolean;
  watchdog?: ReturnType<typeof setTimeout>;
};

type Resume = {
  acpSessionId: string;
  cwd: string;
};

// dsh boots a Node runtime and its plugin graph before answering initialize:
// a few seconds warm, well over ten on a first run.
const INIT_TIMEOUT_MS = 60_000;
const SESSION_TIMEOUT_MS = 45_000;
const CONTROL_TIMEOUT_MS = 15_000;
// Longest a prompt may stay silent; any traffic from the child resets it.
const PROMPT_TIMEOUT_MS = 30 * 60_000;
// Silence is ambiguous — a long quiet tool call is legitimate — so past this
// point we surface a status note instead of killing the turn.
const STALL_NOTIFY_MS = 120_000;

export const DSH_CLIENT_INFO = { name: "natsu", version: "0.1.0" };

export const DSH_CLIENT_CAPABILITIES = {
  fs: { readTextFile: false, writeTextFile: false },
  terminal: false,
  session: { configOptions: { boolean: {} } },
};

const liveByThread = new Map<string, Live>();
const resumeByThread = new Map<string, Resume>();
// Every user-intent cancel/stop/forget bumps the epoch: sends already pending
// at that moment are suppressed, while a send that arrives later captures the
// new epoch and proceeds normally.
const cancelEpoch = new Map<string, number>();
// Bumped by user-intent invalidation (cancel/stop/forget), never by internal
// recycles, so queued lifecycle steps cannot resurrect an abandoned session.
const sessionEpoch = new Map<string, number>();
// Startup, teardown, and replacement serialize through this chain per thread.
const lifecycleByThread = new Map<string, Promise<void>>();
// A startup that has spawned but not yet published its Live: cancel/stop must
// be able to unwind it without waiting on the session-request timeout.
const pendingSetupByThread = new Map<
  string,
  { acp: AcpClient; childKey: string }
>();
// Turns serialize per thread, so a recycled transport never runs two at once.
const turnsByThread = new Map<string, Promise<void>>();
let childSeq = 0;

/** Live adapter for DeepSeek Harness over `dsh --profile acp`. */
export async function sendDshTurn(input: SendTurnInput): Promise<void> {
  const epoch = cancelEpoch.get(input.sessionId) ?? 0;
  const cancelled = () => (cancelEpoch.get(input.sessionId) ?? 0) !== epoch;
  try {
    // Prewarm only starts a child when none exists; it never tears down a
    // parked transport, so a queued send cannot interrupt a running turn.
    await ensureLive(input, false);
  } catch (error) {
    if (cancelled()) return;
    throw error;
  }
  if (cancelled()) return;

  const run = (turnsByThread.get(input.sessionId) ?? Promise.resolve())
    .catch(() => undefined)
    .then(async () => {
      if (cancelled()) return;
      let live: Live;
      try {
        live = await ensureLive(input, true);
      } catch (error) {
        if (cancelled()) return;
        throw error;
      }
      if (cancelled()) return;
      live.onEvent = input.onEvent;
      live.runtimeMode = input.runtimeMode;
      live.planning = input.intent === "plan";
      live.cancelled = false;
      live.muteUpdates = false;
      live.turnActive = true;
      try {
        await applyModelSelection(live, input);
        if (live.cancelled || cancelled()) return;
        await prompt(live, input);
      } catch (error) {
        if (live.cancelled) return;
        // A failed turn leaves the process state unknowable: keep the provider
        // session id, recycle this generation's child, resume on the next send.
        if (liveByThread.get(input.sessionId) === live) {
          await teardownLive(live);
        }
        throw error;
      } finally {
        live.turnActive = false;
      }
    });
  turnsByThread.set(input.sessionId, run);
  try {
    await run;
  } finally {
    if (turnsByThread.get(input.sessionId) === run) {
      turnsByThread.delete(input.sessionId);
    }
  }
}

export function respondDshApproval(
  sessionId: string,
  requestId: number,
  decision: ApprovalDecision,
) {
  liveByThread.get(sessionId)?.approvals.get(requestId)?.(decision);
}

export async function cancelDshTurn(sessionId: string): Promise<void> {
  cancelEpoch.set(sessionId, (cancelEpoch.get(sessionId) ?? 0) + 1);
  sessionEpoch.set(sessionId, (sessionEpoch.get(sessionId) ?? 0) + 1);
  abortPendingSetup(sessionId);
  const live = liveByThread.get(sessionId);
  if (!live) return;
  live.cancelled = true;
  live.muteUpdates = true;
  if (live.turnActive) live.stale = true;
  for (const resolve of live.approvals.values()) resolve("deny");
  live.approvals.clear();
  // Unwind the local turn first; the wire notify is best-effort.
  live.acp.rejectPending(new Error("cancelled"));
  void live.acp
    .notify("session/cancel", { sessionId: live.acpSessionId })
    .catch(() => undefined);
}

/** Tear down exactly this generation, without bumping user-intent epochs. */
async function teardownLive(live: Live): Promise<void> {
  if (liveByThread.get(live.threadId) === live) {
    liveByThread.delete(live.threadId);
  }
  settleLive(live);
  live.acp.close();
  unwatchChild(live.childKey);
  await killChild(live.childKey).catch(() => undefined);
}

export async function stopDshSession(sessionId: string): Promise<void> {
  cancelEpoch.set(sessionId, (cancelEpoch.get(sessionId) ?? 0) + 1);
  sessionEpoch.set(sessionId, (sessionEpoch.get(sessionId) ?? 0) + 1);
  abortPendingSetup(sessionId);
  const live = liveByThread.get(sessionId);
  if (live) await teardownLive(live);
}

function abortPendingSetup(sessionId: string): void {
  const pending = pendingSetupByThread.get(sessionId);
  if (!pending) return;
  pending.acp.close(new Error("cancelled"));
  void killChild(pending.childKey).catch(() => undefined);
}

export async function forgetDshSession(sessionId: string): Promise<void> {
  resumeByThread.delete(sessionId);
  await stopDshSession(sessionId);
}

export function bindDshSession(
  threadId: string,
  acpSessionId: string,
  cwd: string,
): void {
  const sessionId = acpSessionId.trim();
  if (!threadId || !sessionId || !cwd.trim()) return;
  resumeByThread.set(threadId, { acpSessionId: sessionId, cwd });
}

function settleLive(live: Live): void {
  live.cancelled = true;
  live.muteUpdates = true;
  live.promptInFlight = false;
  if (live.watchdog) {
    clearTimeout(live.watchdog);
    live.watchdog = undefined;
  }
  for (const resolve of live.approvals.values()) resolve("deny");
  live.approvals.clear();
}

function noteActivity(live: Live): void {
  live.stallNotified = false;
  if (!live.promptInFlight) return;
  if (live.watchdog) clearTimeout(live.watchdog);
  live.watchdog = setTimeout(() => {
    live.watchdog = undefined;
    if (liveByThread.get(live.threadId) !== live) return;
    if (!live.promptInFlight || live.approvals.size > 0) return;
    if (live.stallNotified) return;
    live.stallNotified = true;
    live.onEvent({
      type: "status",
      text: "DeepSeek Harness has been quiet for two minutes. Stop and resend if it seems stuck.",
    });
  }, STALL_NOTIFY_MS);
}

async function ensureLive(
  input: SendTurnInput,
  recycle: boolean,
): Promise<Live> {
  const existing = liveByThread.get(input.sessionId);
  if (existing) {
    if (!recycle) return existing;
    if (!existing.stale && existing.cwd === input.cwd) return existing;
  }
  return queueLifecycle(input, recycle);
}

function queueLifecycle(input: SendTurnInput, recycle: boolean): Promise<Live> {
  const life = sessionEpoch.get(input.sessionId) ?? 0;
  const prev = lifecycleByThread.get(input.sessionId) ?? Promise.resolve();
  const next = prev.then(async () => {
    if ((sessionEpoch.get(input.sessionId) ?? 0) !== life) {
      throw new Error("DeepSeek Harness session superseded");
    }
    const live = liveByThread.get(input.sessionId);
    if (live) {
      if (!recycle) return live;
      if (!live.stale && live.cwd === input.cwd) return live;
      if (live.cwd !== input.cwd) resumeByThread.delete(input.sessionId);
      await teardownLive(live);
    }
    return startLive(input, life);
  });
  lifecycleByThread.set(
    input.sessionId,
    next.then(
      () => undefined,
      () => undefined,
    ),
  );
  return next;
}

/** Spawn `dsh --profile acp` on `childKey` and answer `initialize`. */
export async function startDshAcp(
  childKey: string,
  cwd: string,
  acp: {
    request<T>(
      method: string,
      params?: unknown,
      timeoutMs?: number,
    ): Promise<T>;
  },
  binary?: { path: string; args: string[] },
  mode: ReturnType<typeof dshPermissionMode> = "read-only",
): Promise<unknown> {
  const { path, args } = binary ?? (await resolveDshBinary());
  await spawnChild(
    childKey,
    path,
    args,
    cwd,
    undefined,
    "dsh",
    undefined,
    undefined,
    mode,
  );
  return acp.request(
    "initialize",
    {
      protocolVersion: 1,
      clientCapabilities: DSH_CLIENT_CAPABILITIES,
      clientInfo: DSH_CLIENT_INFO,
    },
    INIT_TIMEOUT_MS,
  );
}

/** Keep the model picker in step with what the running dsh offers. */
function publishCatalog(setup: unknown): void {
  const models = dshModelsFromSession(setup);
  if (models.length > 0) setHarnessModels("dsh", models);
}

async function startLive(input: SendTurnInput, life: number): Promise<Live> {
  const resume = resumeByThread.get(input.sessionId);
  const canResume = resume != null && resume.cwd === input.cwd;
  if (resume && resume.cwd !== input.cwd) {
    resumeByThread.delete(input.sessionId);
  }

  const retired = () => (sessionEpoch.get(input.sessionId) ?? 0) !== life;
  const stopped = "DeepSeek Harness session stopped during startup";
  if (retired()) throw new Error(stopped);
  const childKey = `${input.sessionId}#${childSeq++}`;

  const binary = await resolveDshBinary();
  const handlers: AcpHandlers = {};
  const acp = new AcpClient(childKey, handlers);
  const pendingSetup = { acp, childKey };
  pendingSetupByThread.set(input.sessionId, pendingSetup);
  const clearPending = () => {
    if (pendingSetupByThread.get(input.sessionId) === pendingSetup) {
      pendingSetupByThread.delete(input.sessionId);
    }
  };
  const liveRef: { current: Live | null } = { current: null };

  handlers.onNotification = (method, params) => {
    const live = liveRef.current;
    if (!live) return;
    noteActivity(live);
    handleNotification(live, method, params);
  };
  handlers.onRequest = (id, method, params) => {
    const live = liveRef.current;
    if (live) noteActivity(live);
    if (!live) {
      void acp
        .respondError(id, {
          code: -32601,
          message: `Method not found: ${method}`,
        })
        .catch(() => undefined);
      return;
    }
    void handleRequest(live, id, method, params).catch((error) => {
      // An unwritable reply leaves dsh waiting forever: fail the generation.
      if (liveByThread.get(live.threadId) !== live || live.cancelled) return;
      live.stale = true;
      acp.close(error instanceof Error ? error : new Error(String(error)));
    });
  };

  // These handlers outlive the turn that created them, so route through the
  // live record to reach the *current* turn's listener.
  const emit = (event: HarnessEvent) => {
    (liveRef.current?.onEvent ?? input.onEvent)(event);
  };

  watchChild(
    childKey,
    (line) => acp.pushLine(line),
    (code) => {
      unwatchChild(childKey);
      const live = liveRef.current;
      if (liveByThread.get(input.sessionId) === live) {
        liveByThread.delete(input.sessionId);
      }
      if (live) settleLive(live);
      acp.close(new Error("DeepSeek Harness exited"));
      if (live || !retired()) emit({ type: "session.ended", code });
    },
    (line) => {
      console.debug("[natsu] dsh stderr", line);
    },
  );

  try {
    if (retired()) throw new Error(stopped);
    const initialized = await startDshAcp(
      childKey,
      input.cwd,
      acp,
      binary,
      dshPermissionMode(input),
    );
    if (retired()) throw new Error(stopped);

    let setup: SessionSetupResult | undefined;
    let acpSessionId: string | undefined;
    let didResume = false;

    if (canResume && resume) {
      const capabilities = antigravitySessionCapabilities(initialized);
      const params = {
        sessionId: resume.acpSessionId,
        cwd: input.cwd,
        mcpServers: [],
      };
      const methods = [
        ...(capabilities.resume ? ["session/resume"] : []),
        ...(capabilities.load ? ["session/load"] : []),
      ];
      let missing = false;
      for (const method of methods) {
        if (retired()) throw new Error(stopped);
        try {
          setup = await acp.request<SessionSetupResult>(
            method,
            params,
            SESSION_TIMEOUT_MS,
          );
          acpSessionId = sessionIdFromResult(setup) ?? resume.acpSessionId;
          didResume = true;
          break;
        } catch (error) {
          const notFound = isMissingDshSession(error);
          if (
            !notFound &&
            !(error instanceof JsonRpcError && error.code === -32601)
          )
            throw error;
          missing ||= notFound;
        }
      }
      if (!acpSessionId) {
        throw new Error(
          missing
            ? "DeepSeek Harness could not find the saved conversation. Start a new DeepSeek Harness chat to continue."
            : "This dsh version could not reopen the saved conversation. Update dsh and retry.",
        );
      }
    }

    if (!acpSessionId) {
      if (retired()) throw new Error(stopped);
      setup = await acp.request<SessionSetupResult>(
        "session/new",
        { cwd: input.cwd, mcpServers: [] },
        SESSION_TIMEOUT_MS,
      );
      acpSessionId = sessionIdFromResult(setup);
    }
    if (!acpSessionId)
      throw new Error("DeepSeek Harness did not return a session id");
    if (retired()) throw new Error(stopped);

    publishCatalog(setup);
    const configOptions = readConfigOptions(setup?.configOptions);
    const live: Live = {
      threadId: input.sessionId,
      childKey,
      subagents: new AcpSubagents(),
      acp,
      acpSessionId,
      binary: binary.path,
      createdMode: didResume ? undefined : dshPermissionMode(input),
      cwd: input.cwd,
      modelConfigId: extractModelConfigId(configOptions),
      configOptions,
      images: dshAcceptsImages(initialized),
      muteUpdates: didResume,
      cancelled: false,
      stale: false,
      runtimeMode: input.runtimeMode,
      planning: input.intent === "plan",
      onEvent: input.onEvent,
      approvals: new Map(),
      toolCalls: new Map(),
      promptInFlight: false,
      turnActive: false,
      stallNotified: false,
    };
    liveRef.current = live;
    liveByThread.set(input.sessionId, live);
    resumeByThread.set(input.sessionId, { acpSessionId, cwd: input.cwd });
    clearPending();
    live.onEvent({
      type: "session.providerBound",
      providerSessionId: acpSessionId,
    });
    live.onEvent({ type: "session.started" });
    return live;
  } catch (error) {
    acp.close(error instanceof Error ? error : new Error(String(error)));
    unwatchChild(childKey);
    await killChild(childKey).catch(() => undefined);
    if (
      liveRef.current != null &&
      liveByThread.get(input.sessionId) === liveRef.current
    ) {
      liveByThread.delete(input.sessionId);
    }
    throw dshError(error);
  } finally {
    clearPending();
  }
}

async function applyModelSelection(
  live: Live,
  input: SendTurnInput,
): Promise<void> {
  const base = nativeModelId(input.model);
  const modelConfigId = live.modelConfigId;

  if (base && base !== "default") {
    const option = live.configOptions.find((item) => item.id === modelConfigId);
    const value = dshModelValue(base, option?.choices);
    if (
      option?.choices &&
      !option.choices.includes(value) &&
      option.currentValue !== value
    ) {
      throw new Error(
        `DeepSeek Harness does not offer model "${base}". Pick a model from its current list and retry.`,
      );
    }
    await setConfigOption(live, modelConfigId, value);
  }

  for (const [settingId, value] of Object.entries(input.modelSettings ?? {})) {
    const configId = resolveSettingConfigId(live.configOptions, settingId);
    if (!configId || configId === modelConfigId) continue;
    await setConfigOption(live, configId, value);
  }
}

async function setConfigOption(
  live: Live,
  configId: string,
  value: string | boolean,
): Promise<void> {
  const current = live.configOptions.find((option) => option.id === configId);
  // Only options the session advertised may be set.
  if (!current) return;
  const isBool = current.type === "boolean";
  if (
    isBool &&
    typeof value !== "boolean" &&
    value !== "true" &&
    value !== "false"
  )
    return;
  const boolValue = value === true || value === "true";
  const already = isBool
    ? current.currentValue === boolValue
    : String(current.currentValue ?? "") === String(value);
  if (already) return;
  if (current.choices && !current.choices.includes(String(value))) return;

  const params: Record<string, unknown> = {
    sessionId: live.acpSessionId,
    configId,
    value: isBool ? boolValue : String(value),
  };
  if (isBool) params.type = "boolean";
  const result = await live.acp.request<SessionSetupResult>(
    "session/set_config_option",
    params,
    CONTROL_TIMEOUT_MS,
  );
  if (Array.isArray(result?.configOptions)) {
    live.configOptions = readConfigOptions(result.configOptions);
    live.modelConfigId = extractModelConfigId(live.configOptions);
    publishCatalog(result);
  }
}

async function ensureAttachmentPaths(
  attachments: Attachment[] | undefined,
  images: boolean,
): Promise<Attachment[] | undefined> {
  if (images || !attachments?.length) return attachments;
  return Promise.all(
    attachments.map(async (file) => {
      if (file.path?.trim() || !file.data) return file;
      const path = await writeHarnessAttachment(file.name, file.data);
      return { ...file, path };
    }),
  );
}

async function prompt(live: Live, input: SendTurnInput): Promise<void> {
  live.toolCalls.clear();
  try {
    const attachments = await ensureAttachmentPaths(
      input.attachments,
      live.images,
    );
    if (live.cancelled) return;
    const blocks = dshPromptBlocks(input.text, attachments, live.images);
    if (blocks.length === 0) return;
    const finish = await beginDshTurn(
      live.binary,
      live.acpSessionId,
      dshPermissionMode(input),
      live.createdMode,
    );
    if (live.cancelled) return;
    live.promptInFlight = true;
    noteActivity(live);
    const result = await live.acp.request(
      "session/prompt",
      { sessionId: live.acpSessionId, prompt: blocks },
      PROMPT_TIMEOUT_MS,
      true,
    );
    const stopReason = asRecord(result)?.stopReason;
    if (live.cancelled || stopReason === "cancelled") return;
    if (stopReason != null && stopReason !== "end_turn") {
      live.onEvent({
        type: "session.error",
        message: `DeepSeek Harness ended the turn (${String(stopReason)}).`,
      });
      return;
    }
    const metrics = await finish?.();
    if (live.cancelled) return;
    if (metrics) live.onEvent({ type: "turn.metrics", ...metrics });
    live.onEvent({ type: "message.completed" });
    live.onEvent({ type: "reasoning.completed" });
  } catch (error) {
    if (live.cancelled) return;
    const failure = dshError(error);
    live.onEvent({ type: "session.error", message: failure.message });
    throw failure;
  } finally {
    live.promptInFlight = false;
    live.toolCalls.clear();
    if (live.watchdog) {
      clearTimeout(live.watchdog);
      live.watchdog = undefined;
    }
  }
}

function handleNotification(live: Live, method: string, params: unknown) {
  if (method !== "session/update") return;
  const update = asRecord(asRecord(params)?.update);
  if (
    update?.sessionUpdate === "config_option_update" &&
    Array.isArray(update.configOptions)
  ) {
    live.configOptions = readConfigOptions(update.configOptions);
    live.modelConfigId = extractModelConfigId(live.configOptions);
  }
  const events = dshEventsFromUpdate(params);
  for (const event of events) {
    if (event.type !== "tool.updated") continue;
    const known = live.toolCalls.get(event.callId) ?? {};
    live.toolCalls.set(event.callId, {
      title: event.title || known.title,
      kind: event.kind ?? known.kind,
      preview: event.preview ?? known.preview,
      input: { ...known.input, ...acpToolInput(update) },
    });
  }
  if (live.muteUpdates) return;
  for (const event of live.subagents.route(params, events)) {
    live.onEvent(event);
  }
}

async function handleRequest(
  live: Live,
  id: number,
  method: string,
  params: unknown,
) {
  if (method === "session/request_permission") {
    await handlePermission(live, id, params);
    return;
  }
  await live.acp.respondError(id, {
    code: -32601,
    message: `Method not found: ${method}`,
  });
}

/**
 * dsh asks only when an action leaves its sandbox (by default, anything
 * outside the workspace), and offers one-shot allow / reject. Its request
 * cites just the tool call id, so the card borrows the streamed call's title.
 */
async function handlePermission(live: Live, id: number, params: unknown) {
  const request = permissionRequestFromAcp(params);
  const call = request.callId ? live.toolCalls.get(request.callId) : undefined;
  const title = call?.title || request.title;
  const kind = request.kind ?? call?.kind;
  const preview = request.preview ?? call?.preview;
  const turnLive = live.promptInFlight && !live.cancelled && !live.muteUpdates;

  let optionId: string | null;
  if (!turnLive || request.optionIds.length === 0) {
    optionId = null;
  } else if (live.planning) {
    optionId = permissionOptionId(
      kind === "read" || kind === "search" ? "allow" : "deny",
      request.optionIds,
      request.optionKinds,
    );
  } else if (live.runtimeMode === "full-access") {
    optionId = permissionOptionId(
      "allow",
      request.optionIds,
      request.optionKinds,
    );
  } else {
    const pending = new Promise<ApprovalDecision>((resolve) => {
      live.approvals.set(id, resolve);
    });
    live.onEvent({
      type: "approval.requested",
      requestId: id,
      title,
      kind,
      callId: request.callId,
      preview,
      request: acpApprovalRequest(params, call?.input),
    });
    const decision = await pending;
    live.approvals.delete(id);
    noteActivity(live);
    live.onEvent({ type: "approval.resolved", requestId: id, decision });
    optionId = live.cancelled
      ? null
      : permissionOptionId(decision, request.optionIds, request.optionKinds);
  }
  await live.acp.respond(id, {
    outcome: optionId
      ? { outcome: "selected", optionId }
      : { outcome: "cancelled" },
  });
}

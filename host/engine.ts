import { createHash, randomUUID } from "node:crypto";
import { readFile, realpath, stat } from "node:fs/promises";
import { basename, isAbsolute } from "node:path";
import { parseRemoteAttachments, resolveAttachments } from "./attachments";
import {
  invalidateHostWorktreeCache,
  renameHostWorktreeBranch,
  resolveHostWorktreeAsync,
} from "./git-worktrees";
import type { HostKeepAwake } from "./keep-awake";
import type { HostProvider } from "./providers";
import {
  type CommandReceipt,
  type HostCommand,
  type HostSession,
  isRemoteProvider,
  type RemoteProvider,
} from "./shared/features/connections/model/protocol";
import { isVisionImage } from "./shared/features/sessions/model/attachments";
import { resolveModel } from "./shared/features/sessions/model/models";
import {
  canReplaceSessionTitle,
  formatSessionTitle,
  HARNESS_LABEL,
  RUNTIME_MODES,
  type Session,
  titleFromPrompt,
} from "./shared/features/sessions/model/session";
import { namedWorktreeBranch } from "./shared/features/source-control/model/worktrees";
import {
  applyHarnessEvent,
  stopStreaming,
} from "./shared/integrations/harness/core/apply";
import type {
  HarnessEvent,
  HarnessSessionInput,
} from "./shared/integrations/harness/core/types";
import type { HostStore, SaveOptions } from "./store";
import { invalidateHostFilePaths } from "./workspace";

/** Only new visible prose in this turn counts. A later draft or a tool-only
 * command must not bring a previously read reply back. */
function finishedReply(session: Session): string | undefined {
  for (let i = session.blocks.length - 1; i >= 0; i--) {
    const block = session.blocks[i];
    if (block.draft || block.internal) continue;
    if (block.role === "user") break;
    if (block.role === "assistant" && block.text.trim()) return block.id;
  }
  return undefined;
}

/** Why a decision came too late, naming who made the first one when known. */
export function settledApproval(session: Session, requestId: number): string {
  const approval = session.blocks.findLast(
    (block) => block.approval?.requestId === requestId,
  )?.approval;
  if (approval?.decided !== "allow" && approval?.decided !== "deny")
    return "This request is no longer waiting";
  const decided = approval.decided === "allow" ? "allowed" : "denied";
  return `This request was already ${decided}${approval.by ? ` by ${approval.by.device}` : ""}`;
}

// Streamed output is written in batches. Anything a user may need to act on
// (approvals, questions, errors, completion) is written immediately.
const FLUSH_MS = 120;
const BATCHED = new Set<string>([
  "message.delta",
  "reasoning.delta",
  "tool.updated",
  "agent.step",
  "status",
]);

const text = (value: unknown, label: string, max = 128): string => {
  if (
    typeof value !== "string" ||
    !value.trim() ||
    value.length > max ||
    value.includes("\0")
  )
    throw new Error(`Invalid ${label}`);
  return value;
};

function modelSettings(value: unknown): Record<string, string> {
  if (value == null) return {};
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("Invalid model settings");
  const entries = Object.entries(value);
  if (
    entries.length > 20 ||
    entries.some(
      ([key, setting]) =>
        !/^[a-zA-Z][a-zA-Z0-9]{0,63}$/.test(key) ||
        typeof setting !== "string" ||
        setting.length > 128 ||
        setting.includes("\0"),
    )
  )
    throw new Error("Invalid model settings");
  return Object.fromEntries(entries) as Record<string, string>;
}

export function parseCommand(input: unknown): HostCommand {
  if (!input || typeof input !== "object" || Array.isArray(input))
    throw new Error("Invalid command");
  const v = input as Record<string, unknown>;
  const commandId = text(v.commandId, "command ID");
  if (v.type === "create") {
    if (
      !isRemoteProvider(v.harness) ||
      !RUNTIME_MODES.includes(v.runtimeMode as never)
    )
      throw new Error("Invalid provider or permission mode");
    if (
      v.autoWorktreeBranch !== undefined &&
      (v.worktreeCwd === undefined ||
        typeof v.autoWorktreeBranch !== "string" ||
        !/^(?:natsu|mc)\/[a-z0-9]{8}$/.test(v.autoWorktreeBranch))
    )
      throw new Error("Invalid automatically created worktree branch");
    return {
      type: "create",
      commandId,
      projectId: text(v.projectId, "project ID"),
      ...(v.worktreeCwd !== undefined
        ? { worktreeCwd: text(v.worktreeCwd, "working copy", 4096) }
        : {}),
      ...(v.autoWorktreeBranch !== undefined
        ? { autoWorktreeBranch: v.autoWorktreeBranch as string }
        : {}),
      harness: v.harness,
      model: text(v.model, "model", 200),
      ...(v.modelSettings !== undefined
        ? { modelSettings: modelSettings(v.modelSettings) }
        : {}),
      runtimeMode: v.runtimeMode as Session["runtimeMode"],
    };
  }
  const sessionId = text(v.sessionId, "session ID");
  if (v.type === "configure") {
    if (!RUNTIME_MODES.includes(v.runtimeMode as never))
      throw new Error("Invalid permission mode");
    return {
      type: "configure",
      commandId,
      sessionId,
      model: text(v.model, "model", 200),
      modelSettings: modelSettings(v.modelSettings),
      runtimeMode: v.runtimeMode as Session["runtimeMode"],
    };
  }
  if (v.type === "compact") return { type: "compact", commandId, sessionId };
  if (v.type === "send" || v.type === "draft") {
    const attachments = parseRemoteAttachments(v.attachments);
    if (
      typeof v.text !== "string" ||
      v.text.length > 256_000 ||
      v.text.includes("\0") ||
      (!v.text.trim() &&
        attachments.length === 0 &&
        !(v.type === "send" && v.draftBlockId !== undefined))
    )
      throw new Error("Invalid prompt");
    if (
      v.type === "send" &&
      v.intent !== undefined &&
      !["default", "plan", "build"].includes(String(v.intent))
    )
      throw new Error("Invalid turn intent");
    if (
      v.planBlockId !== undefined &&
      (v.type !== "send" || v.intent !== "build")
    )
      throw new Error("Invalid plan build");
    const prompt = {
      commandId,
      sessionId,
      text: v.text,
      ...(attachments.length ? { attachments } : {}),
    };
    if (v.type === "draft") {
      if (
        v.intent !== undefined &&
        v.intent !== "plan" &&
        v.intent !== "default"
      )
        throw new Error("Invalid draft intent");
      return {
        ...prompt,
        type: "draft",
        ...(v.intent === "plan" ? { intent: "plan" } : {}),
      };
    }
    return {
      ...prompt,
      type: "send",
      ...(v.type === "send" && v.intent
        ? { intent: v.intent as "default" | "plan" | "build" }
        : {}),
      ...(v.type === "send" && v.draftBlockId !== undefined
        ? { draftBlockId: text(v.draftBlockId, "draft block ID") }
        : {}),
      ...(v.type === "send" && v.planBlockId !== undefined
        ? { planBlockId: text(v.planBlockId, "plan block ID") }
        : {}),
    };
  }
  if (v.type === "removeDraft")
    return {
      type: "removeDraft",
      commandId,
      sessionId,
      draftBlockId: text(v.draftBlockId, "draft block ID"),
    };
  const runId = text(v.runId, "run ID");
  if (v.type === "cancel")
    return { type: "cancel", commandId, sessionId, runId };
  if (!Number.isSafeInteger(v.requestId) || Number(v.requestId) < 0)
    throw new Error("Invalid request ID");
  const requestId = Number(v.requestId);
  if (v.type === "approve" && (v.decision === "allow" || v.decision === "deny"))
    return {
      type: "approve",
      commandId,
      sessionId,
      runId,
      requestId,
      decision: v.decision,
    };
  if (v.type === "answer") {
    const reply = v.reply as
      | { kind?: string; answers?: unknown; custom?: unknown }
      | undefined;
    if (reply?.kind === "skipped")
      return {
        type: "answer",
        commandId,
        sessionId,
        runId,
        requestId,
        reply: { kind: "skipped" },
      };
    if (
      reply?.kind === "answered" &&
      reply.answers &&
      typeof reply.answers === "object" &&
      !Array.isArray(reply.answers)
    ) {
      const entries = Object.entries(reply.answers);
      if (
        entries.length > 50 ||
        entries.some(
          ([key, value]) =>
            key.length > 200 ||
            !Array.isArray(value) ||
            value.length > 50 ||
            value.some((x) => typeof x !== "string" || x.length > 10_000),
        )
      )
        throw new Error("Invalid question answers");
      if (
        reply.custom != null &&
        (typeof reply.custom !== "object" ||
          Array.isArray(reply.custom) ||
          Object.values(reply.custom).some(
            (x) => typeof x !== "string" || x.length > 10_000,
          ))
      )
        throw new Error("Invalid custom answers");
      return {
        type: "answer",
        commandId,
        sessionId,
        runId,
        requestId,
        reply: {
          kind: "answered",
          answers: Object.fromEntries(entries),
          ...(reply.custom
            ? { custom: reply.custom as Record<string, string> }
            : {}),
        },
      };
    }
  }
  throw new Error("Unsupported command");
}

const FILL_MS = 20;
const FILL_PAUSE_MS = 20;

export class HostEngine {
  /** Told once a turn has ended and its session is saved. */
  readonly settledTurns = new Set<
    (sessionId: string, outcome: { error?: string; cancelled: boolean }) => void
  >();
  private switchingProjects = new Set<string>();
  private running = new Map<
    string,
    {
      runId: string;
      done: Promise<void>;
      cancelled: boolean;
      persistenceFailed: boolean;
    }
  >();
  /** Running sessions, including streamed events not yet written to disk. */
  private live = new Map<
    string,
    {
      value: HostSession;
      events: HarnessEvent[];
      timer?: ReturnType<typeof setTimeout>;
    }
  >();
  private retryTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private closing = false;
  private fillTimer?: ReturnType<typeof setTimeout>;

  constructor(
    readonly store: HostStore,
    private readonly providers: Partial<Record<RemoteProvider, HostProvider>>,
    private readonly keepAwake?: HostKeepAwake,
  ) {
    // Provider dispatch is not transactional with SQLite. Never replay a send
    // automatically after a crash; its external effects may already exist.
    for (const session of store.recovery()) {
      if (session.status === "running") {
        const value = store.readable(session.id);
        if (!value) continue;
        this.save(
          this.settled(
            value,
            "interrupted",
            "Host restarted. This turn was interrupted; inspect its work before continuing.",
            value.updatedAt,
          ),
          { type: "interrupted" },
        );
      }
      if (session.providerSessionId)
        this.provider(session.harness).bind(
          session.id,
          session.providerSessionId,
          session.cwd,
        );
    }
  }

  /** Completes the summaries an older host left, in short steps between which
   * requests are answered. Start it once the host is listening. */
  fillSummaries(): void {
    if (this.closing) return;
    this.fillTimer = setTimeout(() => {
      try {
        if (this.store.fillSummaries(FILL_MS)) this.fillSummaries();
      } catch (error) {
        console.error(
          "Could not update session summaries; the next start tries again:",
          error instanceof Error ? error.message : "unknown error",
        );
      }
    }, FILL_PAUSE_MS);
  }

  async openProject(path: string) {
    if (!isAbsolute(path) || path.includes("\0"))
      throw new Error("Choose an absolute directory path on the host");
    const cwd = await realpath(path);
    if (!(await stat(cwd)).isDirectory())
      throw new Error("Project path is not a directory");
    return this.store.addProject(cwd, basename(cwd));
  }

  async withIdleProject<T>(
    projectId: string,
    action: () => Promise<T>,
  ): Promise<T> {
    if (this.switchingProjects.has(projectId))
      throw new Error("A branch switch is already in progress");
    if (
      this.store
        .summaries(projectId)
        .some((session) => session.status === "running")
    )
      throw new Error(
        "Wait for running host sessions to finish before changing this repository",
      );
    const { cwd } = this.store.project(projectId);
    this.switchingProjects.add(projectId);
    try {
      return await action();
    } finally {
      invalidateHostWorktreeCache(cwd);
      this.switchingProjects.delete(projectId);
    }
  }

  private provider(id: string): HostProvider {
    const provider = this.providers[id as RemoteProvider];
    if (!provider) throw new Error(`${id} is not available on this host`);
    return provider;
  }

  private save(
    value: HostSession,
    event: unknown,
    options?: SaveOptions,
  ): HostSession {
    return this.store.transaction(() =>
      this.store.save(
        { ...value, revision: value.revision + 1, updatedAt: Date.now() },
        event,
        options,
      ),
    );
  }

  updateSession(id: string, patch: Parameters<HostStore["updateSession"]>[1]) {
    this.flush(id);
    const summary = this.store.updateSession(id, patch);
    const live = this.live.get(id);
    if (live) live.value = this.store.session(id);
    return summary;
  }

  /** Idempotent across clients and retries. Do not reorder chats, advance
   * block revisions or replace a newer reply on a late acknowledgement. */
  markReplyRead(id: string, replyId: string): boolean {
    if (!replyId || this.store.session(id).unreadReplyId !== replyId)
      return false;
    this.flush(id);
    const value = this.store.session(id);
    if (value.unreadReplyId !== replyId) return false;
    const saved = this.store.save(
      { ...value, revision: value.revision + 1, unreadReplyId: null },
      { type: "replyRead" },
      { incremental: true },
    );
    const live = this.live.get(id);
    if (live) live.value = saved;
    return true;
  }

  private flush(id: string): void {
    const live = this.live.get(id);
    if (!live) return;
    clearTimeout(live.timer);
    live.timer = undefined;
    if (!live.events.length) return;
    const events = live.events;
    live.value = this.save(
      live.value,
      { type: "events", events },
      { incremental: true },
    );
    live.events = [];
  }

  private scheduledFlush(id: string, provider: HostProvider): void {
    try {
      this.flush(id);
    } catch (error) {
      const active = this.running.get(id);
      if (active) active.persistenceFailed = true;
      console.error(
        "Session persistence failed; stopping its provider:",
        error instanceof Error ? error.message : "unknown error",
      );
      void provider.stop(id);
    }
  }

  private retrySettlement(
    id: string,
    runId: string,
    provider: HostProvider,
  ): void {
    if (this.closing || this.retryTimers.has(id)) return;
    const timer = setTimeout(() => {
      this.retryTimers.delete(id);
      void (async () => {
        try {
          await provider.stop(id);
          this.flush(id);
          const latest = this.store.session(id);
          if (latest.runId === runId && latest.status === "running")
            this.save(
              this.settled(
                latest,
                "interrupted",
                "Session storage failed during this turn. Inspect its work before continuing.",
                latest.updatedAt,
              ),
              { type: "interrupted", reason: "persistence failure" },
            );
          this.live.delete(id);
          if (this.running.delete(id)) {
            this.keepAwake?.release();
          }
          this.store.unpin(id);
          if (latest.session.providerSessionId)
            provider.bind(
              id,
              latest.session.providerSessionId,
              latest.session.cwd,
            );
        } catch (error) {
          console.error(
            "Retrying session persistence:",
            error instanceof Error ? error.message : "unknown error",
          );
          this.retrySettlement(id, runId, provider);
        }
      })();
    }, 1_000);
    timer.unref?.();
    this.retryTimers.set(id, timer);
  }

  /** `origin` is the device that sent it, recorded with an approval it decides. */
  async command(
    raw: unknown,
    origin?: { device: string },
  ): Promise<CommandReceipt> {
    if (this.closing) throw new Error("Host is stopping");
    const command = parseCommand(raw);
    const signature = createHash("sha256")
      .update(JSON.stringify(command))
      .digest("hex");
    const previous = this.store.receipt(command.commandId, signature);
    if (previous) return previous;

    let resolvedWorktreeCwd: string | undefined;
    let resolvedAttachments:
      | Session["blocks"][number]["attachments"]
      | undefined;
    if (command.type === "create") {
      const project = this.store.project(command.projectId);
      if (this.switchingProjects.has(project.id))
        throw new Error("Wait for the branch switch to finish");
      this.provider(command.harness);
      resolvedWorktreeCwd = await resolveHostWorktreeAsync(
        project.cwd,
        command.worktreeCwd,
      );
    } else if (command.type === "draft" && command.attachments?.length) {
      const current = this.store.session(command.sessionId);
      this.provider(current.session.harness);
      resolvedAttachments = await resolveAttachments(
        this.store,
        command.attachments,
      );
    } else if (
      command.type === "send" &&
      !command.draftBlockId &&
      command.attachments?.length
    ) {
      const current = this.store.session(command.sessionId);
      if (this.switchingProjects.has(current.projectId))
        throw new Error("Wait for the branch switch to finish");
      this.provider(current.session.harness);
      if (current.status === "running")
        throw new Error("This session is already running");
      if (command.planBlockId) {
        const plan = current.session.blocks.find(
          (block) => block.id === command.planBlockId && block.role === "plan",
        );
        if (
          !plan ||
          !plan.text.trim() ||
          plan.streaming ||
          plan.plan?.status === "building" ||
          plan.plan?.status === "built"
        )
          throw new Error("Plan is not ready to build");
      }
      resolvedAttachments = await resolveAttachments(
        this.store,
        command.attachments,
      );
    }

    // A saved session can outlive its checkout. Check before provider and naming effects.
    if (command.type === "send" || command.type === "compact") {
      const { projectId, session } = this.store.session(command.sessionId);
      const project = this.store.project(projectId);
      if (
        (await resolveHostWorktreeAsync(project.cwd, session.cwd)) !==
        session.cwd
      )
        throw new Error("Choose an available worktree of this project");
    }

    // Commands apply to the latest state, including batched stream output.
    if (command.type !== "create") this.flush(command.sessionId);
    let effect: ((saved: HostSession) => void) | undefined;
    const { receipt, saved } = this.store.transaction(() => {
      if (this.closing) throw new Error("Host is stopping");
      const existingReceipt = this.store.receipt(command.commandId, signature);
      if (existingReceipt)
        return { receipt: existingReceipt, saved: undefined };
      let value: HostSession;
      if (command.type === "create") {
        const project = this.store.project(command.projectId);
        if (this.switchingProjects.has(project.id))
          throw new Error("Wait for the branch switch to finish");
        this.provider(command.harness);
        const cwd = resolvedWorktreeCwd ?? project.cwd;
        const now = Date.now();
        value = {
          projectId: project.id,
          autoWorktreeBranch: command.autoWorktreeBranch,
          revision: 0,
          status: "idle",
          createdAt: now,
          updatedAt: now,
          session: {
            id: randomUUID(),
            cwd,
            harness: command.harness,
            model: command.model,
            runtimeMode: command.runtimeMode,
            modelSettings: command.modelSettings ?? {},
            title: "New remote session",
            ...(command.autoWorktreeBranch
              ? { branch: command.autoWorktreeBranch, worktreeCwd: cwd }
              : {}),
            blocks: [],
          },
        };
      } else {
        value = this.store.session(command.sessionId);
        if (
          (command.type === "send" || command.type === "compact") &&
          this.switchingProjects.has(value.projectId)
        )
          throw new Error("Wait for the branch switch to finish");
        const provider = this.provider(value.session.harness);
        if (command.type === "configure") {
          if (value.status === "running")
            throw new Error(
              "Wait for the current turn before changing settings",
            );
          value = {
            ...value,
            session: {
              ...value.session,
              model: command.model,
              modelSettings: command.modelSettings,
              runtimeMode: command.runtimeMode,
            },
          };
        } else if (command.type === "draft") {
          const attachments = resolvedAttachments ?? [];
          value = {
            ...value,
            session: {
              ...value.session,
              // A draft may stay beside later turns. Only sent text can
              // become a title shared with the phone.
              blocks: [
                ...value.session.blocks,
                {
                  id: command.commandId,
                  role: "user",
                  text: command.text,
                  ...(attachments.length ? { attachments } : {}),
                  draft: true,
                  ...(command.intent ? { intent: command.intent } : {}),
                },
              ],
            },
          };
        } else if (command.type === "removeDraft") {
          const draft = value.session.blocks.find(
            (block) => block.id === command.draftBlockId && block.draft,
          );
          if (!draft) throw new Error("Draft not found");
          value = {
            ...value,
            session: {
              ...value.session,
              blocks: value.session.blocks.filter(
                (block) => block.id !== draft.id,
              ),
            },
          };
        } else if (command.type === "send" || command.type === "compact") {
          if (value.status === "running")
            throw new Error("This session is already running");
          if (command.type === "compact" && !provider.compact)
            throw new Error(
              "Context compaction is unavailable for this provider",
            );
          const draft =
            command.type === "send" && command.draftBlockId
              ? value.session.blocks.find(
                  (block) => block.id === command.draftBlockId && block.draft,
                )
              : undefined;
          if (command.type === "send" && command.draftBlockId && !draft)
            throw new Error("Draft not found");
          const plan =
            command.type === "send" && command.planBlockId
              ? value.session.blocks.find(
                  (block) =>
                    block.id === command.planBlockId && block.role === "plan",
                )
              : undefined;
          if (
            command.type === "send" &&
            command.planBlockId &&
            (!plan ||
              !plan.text.trim() ||
              plan.streaming ||
              plan.plan?.status === "building" ||
              plan.plan?.status === "built")
          )
            throw new Error("Plan is not ready to build");
          const attachments =
            command.type === "send"
              ? (draft?.attachments ?? resolvedAttachments ?? [])
              : [];
          const runId = randomUUID();
          const firstTurn =
            command.type === "send" &&
            !value.session.blocks.some((block) => !block.draft);
          const placeholderTitle =
            value.session.title === "New remote session" ||
            canReplaceSessionTitle(
              value.session.title,
              value.session.harness,
              HARNESS_LABEL[value.session.harness],
            );
          const model = resolveModel(
            value.session.harness,
            value.session.model,
          );
          value = {
            ...value,
            status: "running",
            runId,
            session: {
              ...value.session,
              busy: true,
              pendingQuestion: undefined,
              title:
                firstTurn && placeholderTitle
                  ? titleFromPrompt(
                      command.text,
                      value.session.harness,
                      attachments,
                    )
                  : value.session.title,
              blocks: [
                ...value.session.blocks
                  .filter((block) => block !== draft)
                  .map((block) =>
                    block === plan
                      ? {
                          ...block,
                          plan: {
                            ...(block.plan ?? { status: "ready" as const }),
                            status: "building" as const,
                            approvedText: block.text,
                          },
                        }
                      : block,
                  ),
                {
                  id: command.commandId,
                  role: "user",
                  text: command.type === "compact" ? "/compact" : command.text,
                  ...(attachments.length ? { attachments } : {}),
                  startedAt: Date.now(),
                  turnModel: {
                    harness: value.session.harness,
                    id: value.session.model,
                    name:
                      model.id === value.session.model
                        ? model.name
                        : value.session.model.replace(/^[^:]+:/, ""),
                  },
                },
              ],
            },
          };
          effect = (saved) => {
            this.run(
              saved,
              command.type === "compact" ? null : command.text,
              command.type === "send" ? command.intent : undefined,
              attachments,
            );
            if (firstTurn && command.type === "send") {
              this.generateFirstTurnNames(
                saved,
                command.text,
                placeholderTitle,
              );
            }
          };
        } else {
          if (value.runId !== command.runId || value.status !== "running")
            throw new Error(
              "This request belongs to a finished or replaced turn",
            );
          if (command.type === "cancel") {
            effect = () => {
              const active = this.running.get(command.sessionId);
              if (active) active.cancelled = true;
              void provider
                .cancel(command.sessionId)
                .catch(() => provider.stop(command.sessionId));
            };
          } else if (command.type === "approve") {
            const pending = value.session.blocks.some(
              (block) =>
                block.approval?.requestId === command.requestId &&
                !block.approval.decided,
            );
            if (!pending)
              throw new Error(
                settledApproval(value.session, command.requestId),
              );
            const session = applyHarnessEvent(value.session, {
              type: "approval.resolved",
              requestId: command.requestId,
              decision: command.decision,
            });
            const by = origin && { device: origin.device, at: Date.now() };
            value = {
              ...value,
              session: by
                ? {
                    ...session,
                    blocks: session.blocks.map((block, index) =>
                      block.approval &&
                      block.approval !== value.session.blocks[index]?.approval
                        ? { ...block, approval: { ...block.approval, by } }
                        : block,
                    ),
                  }
                : session,
            };
            effect = () =>
              provider.approve(
                command.sessionId,
                command.requestId,
                command.decision,
              );
          } else {
            if (value.session.pendingQuestion?.requestId !== command.requestId)
              throw new Error("Question is already resolved");
            value = {
              ...value,
              session: { ...value.session, pendingQuestion: undefined },
            };
            effect = () =>
              provider.answer(
                command.sessionId,
                command.requestId,
                command.reply,
              );
          }
        }
      }
      const saved = this.store.save(
        {
          ...value,
          revision: value.revision + 1,
          // Creation already initialized both timestamps from the same clock read.
          updatedAt: command.type === "create" ? value.updatedAt : Date.now(),
        },
        {
          type: "command",
          command,
          ...(command.type === "approve" && origin
            ? { device: origin.device }
            : {}),
        },
      );
      const result = {
        commandId: command.commandId,
        sessionId: saved.session.id,
        revision: saved.revision,
      };
      this.store.recordReceipt(signature, result);
      return { receipt: result, saved };
    });
    if (saved) {
      const live = this.live.get(saved.session.id);
      if (live) live.value = saved;
      // A receipt means durable host acceptance, not provider completion.
      effect?.(saved);
    }
    return receipt;
  }

  private generateFirstTurnNames(
    value: HostSession,
    message: string,
    generateTitle: boolean,
  ): void {
    const provider = this.provider(value.session.harness);
    const { id, cwd, harness, title } = value.session;
    if (generateTitle && provider.generateTitle) {
      void provider
        .generateTitle({ sessionId: id, cwd, message })
        .then((generated) => {
          if (!generated) return;
          this.flush(id);
          const current = this.store.session(id);
          if (current.session.title !== title) return;
          const saved = this.save(
            {
              ...current,
              session: {
                ...current.session,
                title: formatSessionTitle(harness, generated.title),
              },
            },
            { type: "session.generatedTitle" },
          );
          const live = this.live.get(id);
          if (live) live.value = saved;
        })
        .catch((error) => console.debug("[natsu] remote session title", error));
    }
    const temporary = value.autoWorktreeBranch;
    if (temporary && provider.generateBranchName) {
      void provider
        .generateBranchName(cwd, message)
        .then(async (fragment) => {
          const branch = fragment ? namedWorktreeBranch(fragment) : null;
          if (!branch) return;
          // A title/branch request may finish after the conversation was deleted.
          const currentBeforeRename = this.store.session(id);
          if (currentBeforeRename.autoWorktreeBranch !== temporary) return;
          const project = this.store.project(value.projectId);
          await renameHostWorktreeBranch(
            project.cwd,
            cwd,
            temporary,
            branch,
            () => this.store.session(id).autoWorktreeBranch === temporary,
          );
          this.flush(id);
          const current = this.store.session(id);
          const saved = this.save(
            {
              ...current,
              autoWorktreeBranch: undefined,
              session: { ...current.session, branch },
            },
            { type: "session.generatedBranch", branch },
          );
          const live = this.live.get(id);
          if (live) live.value = saved;
        })
        .catch((error) =>
          console.debug("[natsu] remote worktree branch", error),
        );
    }
  }

  private run(
    value: HostSession,
    prompt: string | null,
    intent?: "default" | "plan" | "build",
    attachments: Session["blocks"][number]["attachments"] = [],
  ): void {
    const { session, runId } = value;
    const provider = this.provider(session.harness);
    const active = {
      runId: runId!,
      done: Promise.resolve(),
      cancelled: false,
      persistenceFailed: false,
    };
    this.running.set(session.id, active);
    this.store.pin(session.id);
    this.keepAwake?.acquire();
    this.live.set(session.id, { value, events: [] });
    active.done = Promise.resolve()
      .then(async () => {
        let error: string | undefined;
        try {
          if (!this.closing && !active.cancelled) {
            const input: HarnessSessionInput = {
              sessionId: session.id,
              cwd: session.cwd,
              model: session.model,
              modelSettings: session.modelSettings,
              runtimeMode: session.runtimeMode,
              intent,
              onEvent: (event) => this.event(session.id, runId!, event),
            };
            if (prompt === null) await provider.compact!(input);
            else {
              const resolvedAttachments = attachments
                ? await Promise.all(
                    attachments.map(async (file) =>
                      isVisionImage(file.mimeType) &&
                      file.path &&
                      file.size <= 20 * 1024 * 1024
                        ? {
                            ...file,
                            data: (await readFile(file.path)).toString(
                              "base64",
                            ),
                          }
                        : file,
                    ),
                  )
                : undefined;
              if (!this.closing && !active.cancelled) {
                await provider.send({
                  ...input,
                  text: prompt,
                  attachments: resolvedAttachments,
                });
              }
            }
          }
        } catch (reason) {
          error = reason instanceof Error ? reason.message : String(reason);
        }
        // Keep the session running until the old process has stopped. Otherwise
        // a follow-up can race cleanup and have its newly spawned child killed.
        await provider.stop(session.id);
        // Commands and some providers report no structured paths.
        invalidateHostFilePaths(session.cwd);
        this.flush(session.id);
        this.live.delete(session.id);
        const latest = this.store.session(session.id);
        if (latest.runId === runId) {
          const message = this.closing
            ? "Host stopped. This turn was interrupted."
            : active.persistenceFailed
              ? "Session storage failed during this turn. Inspect its work before continuing."
              : active.cancelled
                ? "Stopped by you."
                : error;
          const settled = this.settled(
            latest,
            this.closing || active.persistenceFailed ? "interrupted" : "idle",
            message,
          );
          if (!message && prompt !== null) {
            const reply = finishedReply(settled.session);
            if (reply) settled.unreadReplyId = reply;
          }
          this.save(settled, {
            type: "settled",
            error,
            cancelled: active.cancelled,
          });
          if (!this.closing)
            for (const listener of this.settledTurns)
              listener(session.id, {
                error: message,
                cancelled: active.cancelled,
              });
        }
        if (this.running.delete(session.id)) {
          this.keepAwake?.release();
        }
        this.store.unpin(session.id);
        // stop/forget releases callbacks and native resources; bind only retained
        // provider conversation identity for an explicit future follow-up.
        const persisted = this.store.session(session.id).session;
        if (persisted.providerSessionId)
          provider.bind(session.id, persisted.providerSessionId, persisted.cwd);
      })
      .catch((error) => {
        clearTimeout(this.live.get(session.id)?.timer);
        console.error(
          "Session persistence failed; stopping its provider:",
          error instanceof Error ? error.message : "unknown error",
        );
        void provider.stop(session.id);
        this.retrySettlement(session.id, runId!, provider);
      });
  }

  private event(id: string, runId: string, event: HarnessEvent): void {
    const live = this.live.get(id);
    if (!live || live.value.runId !== runId || live.value.status !== "running")
      return;
    if (
      (event.type === "tool.started" || event.type === "tool.updated") &&
      (event.paths?.length ||
        event.kind === "edit" ||
        event.kind === "delete" ||
        event.preview?.kind === "write")
    )
      invalidateHostFilePaths(live.value.session.cwd);
    const session = applyHarnessEvent(live.value.session, event);
    if (session === live.value.session) return;
    live.value = { ...live.value, session };
    live.events.push(event);
    if (!BATCHED.has(event.type))
      this.scheduledFlush(id, this.provider(session.harness));
    else
      live.timer ??= setTimeout(
        () => this.scheduledFlush(id, this.provider(session.harness)),
        FLUSH_MS,
      );
  }

  private settled(
    value: HostSession,
    status: "idle" | "interrupted",
    message?: string,
    endedAt = Date.now(),
  ): HostSession {
    const stopped = stopStreaming(value.session, endedAt);
    const session = {
      ...stopped,
      blocks: stopped.blocks.map((block) =>
        block.role === "plan" && block.plan?.status === "building"
          ? {
              ...block,
              plan: {
                ...block.plan,
                status:
                  status === "idle" && !message
                    ? ("built" as const)
                    : ("ready" as const),
              },
            }
          : block,
      ),
    };
    if (message)
      session.blocks.push({
        id: randomUUID(),
        role: "system",
        text: message,
        streaming: false,
      });
    return { ...value, status, session };
  }

  async close(): Promise<void> {
    this.closing = true;
    clearTimeout(this.fillTimer);
    for (const timer of this.retryTimers.values()) clearTimeout(timer);
    this.retryTimers.clear();
    await Promise.all(
      [...this.running.keys()].map((id) =>
        this.provider(this.store.session(id).session.harness).stop(id),
      ),
    );
    await Promise.all([...this.running.values()].map((active) => active.done));
    this.store.compactPending();
    this.keepAwake?.dispose();
  }
}

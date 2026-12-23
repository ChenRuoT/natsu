import { invoke } from "@tauri-apps/api/core";
import type { HarnessId, Session } from "../../sessions/model/session";
import { contextPercent } from "../../sessions/model/contextUsage";
import type { ApprovalDecision, HarnessEvent } from "../../../integrations/harness/core/types";
import { pendingApprovalForSession } from "../../notifications/model/approvalToast";
import type { UserQuestionReply } from "../../sessions/model/userQuestion";
import {
  checkoutsOverlap,
  orchestrationPathKey,
  pathsOutsideScopes,
  sameCheckout,
  scopesOverlap,
  shellNote,
  shellPath,
} from "../../orchestration/model/orchestration";
import { projectRelativeScope } from "../../orchestration/model/orchestrationPlan";
import {
  workspaceIdentity,
  type OrchestrationWorkspace,
} from "../../orchestration/model/orchestrationState";
import {
  addPost,
  boardMarkdown,
  busy,
  LEAD,
  leadRuntime,
  leadWake,
  leadWakeText,
  live,
  MAX_MEMBERS,
  MAX_POST,
  member,
  memberTurn,
  meter,
  nextTurns,
  readOnly,
  remainingTurns,
  replyPost,
  sharedFolder,
  USER,
  wakes,
  wanted,
  validHandle,
  type LeadEvent,
} from "./core";
import {
  validateLimits,
  validateModelSettings,
  validateSwarmMembers,
  type SwarmProposal,
} from "./plan";
import type {
  MemberState,
  StopKind,
  SwarmIsolation,
  SwarmMember,
  SwarmRun,
  TurnOutcome,
} from "./types";

/** What the swarm needs from the app: sessions, checkouts and turns. */
export type SwarmHost = {
  session(id: string): Session | undefined;
  sessions(): Session[];
  choices(): { harness: HarnessId; models: { id: string; name: string }[] }[];
  /** The member's checkout (its own worktree, or the lead's when read-only). */
  prepare(
    run: SwarmRun,
    member: SwarmMember,
  ): Promise<{ workspace: OrchestrationWorkspace; scratchDir?: string }>;
  /** Bring a member's checkout into the lead's. */
  merge(run: SwarmRun, member: SwarmMember): Promise<{ files: string[] }>;
  /** Remove a member's checkout; false when it holds changes and must stay. */
  discard(run: SwarmRun, member: SwarmMember, onlyIfUnchanged: boolean): Promise<boolean>;
  /**
   * Record a writer's own checkout as it is now and list the absolute paths
   * it changed there, whichever tool or shell command changed them.
   */
  changes(run: SwarmRun, member: SwarmMember): Promise<string[]>;
  submit(id: string, text: string, done: (outcome: TurnOutcome) => void): void;
  stop(id: string): Promise<void>;
  steer(id: string, text: string): Promise<void>;
  respondApproval(id: string, requestId: number, decision: ApprovalDecision): void;
  answerQuestion(id: string, requestId: number, reply: UserQuestionReply): void;
};

export type SwarmStore = {
  save(run: SwarmRun): Promise<void>;
  list(leadId: string): Promise<SwarmRun[]>;
  /** Write the board file; returns its path. */
  board(id: string, text: string): Promise<string>;
  enable(leadId: string, cwd: string, exclusiveLead?: boolean): Promise<string>;
  disable(leadId: string): Promise<void>;
  scopes(cwd: string, files: string[]): Promise<string[]>;
  resolvePath(path: string): Promise<string>;
  /** Whether writers can each get a Git worktree in this checkout. */
  isolation(cwd: string): Promise<SwarmIsolation>;
};

function parseRun(raw: string): SwarmRun {
  const run = JSON.parse(raw) as SwarmRun;
  if (
    run?.version !== 1 ||
    typeof run.id !== "string" ||
    !Array.isArray(run.members) ||
    !Array.isArray(run.posts)
  )
    throw new Error("Unsupported swarm history");
  return run;
}

const tauriStore: SwarmStore = {
  save: (run) =>
    invoke("swarm_save", { id: run.id, leadId: run.leadId, state: JSON.stringify(run) }),
  list: async (leadId) => (await invoke<string[]>("swarm_list", { leadId })).map(parseRun),
  board: (id, text) => invoke<string>("swarm_board", { id, text }),
  enable: (leadId, cwd, exclusiveLead) =>
    invoke<string>("control_enable", {
      sessionId: leadId,
      cwd,
      kind: "swarm",
      exclusiveLead,
    }),
  disable: (leadId) => invoke("control_disable", { sessionId: leadId }),
  scopes: (cwd, files) => invoke<string[]>("control_scopes", { cwd, files }),
  resolvePath: (path) => invoke<string>("control_write_path", { path }),
  isolation: (cwd) => invoke<SwarmIsolation>("swarm_isolation", { cwd }),
};

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

const resumeNote = (reason: string) =>
  `Your previous turn was interrupted (${reason}). Your conversation and checkout are as you left them; continue from there.`;

const contains = (scope: string, path: string) =>
  path === scope || path.startsWith(scope.endsWith("/") ? scope : `${scope}/`);

function text(value: unknown, label: string, max = 30_000): string {
  if (typeof value !== "string" || !value.trim())
    throw new Error(`Invalid ${label}: provide a non-empty string`);
  if (value.length > max) throw new Error(`Invalid ${label}: keep it under ${max} characters`);
  return value.trim();
}

function strings(value: unknown, label: string, max = 64): string[] {
  if (!Array.isArray(value)) throw new Error(`Invalid ${label}: provide an array of strings`);
  if (value.length > max) throw new Error(`Invalid ${label}: at most ${max} entries`);
  return [...new Set(value.map((item) => text(item, label, 512)))];
}

/** Keep the most recent receipts so long multi-round swarms never hit a hard cap. */
const MAX_RECEIPTS = 500;
/** Minimum remaining turn budget guaranteed when continuing a finished/stopped swarm. */
const REOPEN_TURNS = 20;

/** Unknown fields fail loudly instead of silently changing an action. */
const FIELDS = new Map<string, string[]>([
  ["board", ["after"]],
  ["post", ["to", "text", "quiet"]],
  [
    "add",
    ["name", "role", "brief", "harness", "model", "modelSettings", "files", "watches", "wake"],
  ],
  ["scope", ["member", "files"]],
  ["merge", ["member", "force"]],
  ["steer", ["member", "text"]],
  ["stop", ["member"]],
  ["retire", ["member"]],
  ["respond", ["member", "requestId", "decision"]],
  ["answer", ["member", "requestId", "answers", "skip"]],
  ["finish", []],
]);

export const SWARM_ACTIONS = [...FIELDS.keys()];

function checkFields(action: string, input: Record<string, unknown>) {
  const allowed = FIELDS.get(action);
  if (!allowed)
    throw new Error(`Unknown action "${action}". Use one of: ${SWARM_ACTIONS.join(", ")}.`);
  const unknown = Object.keys(input).filter((key) => !allowed.includes(key));
  if (unknown.length)
    throw new Error(
      `Unknown ${action} field${unknown.length > 1 ? "s" : ""}: ${unknown.join(", ")}. ${allowed.length ? `${action} accepts: ${allowed.join(", ")}.` : `${action} takes no input.`}`,
    );
}

function questionAnswers(
  value: unknown,
  questions: { id: string; options: { id: string }[] }[] = [],
): Record<string, string[]> {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error('answers must be an object of questionId -> [optionId], or pass {"skip":true}');
  const answers: Record<string, string[]> = {};
  for (const [id, chosen] of Object.entries(value)) {
    const question = questions.find((entry) => entry.id === id);
    if (!question)
      throw new Error(
        `Unknown question "${id}". Ask for: ${questions.map((entry) => entry.id).join(", ") || "none"}.`,
      );
    const ids = strings(chosen, `answers.${id}`, 16);
    const unknown = ids.filter((option) => !question.options.some((entry) => entry.id === option));
    if (unknown.length)
      throw new Error(
        `Unknown option for "${id}": ${unknown.join(", ")}. Choose from: ${question.options.map((entry) => entry.id).join(", ")}.`,
      );
    answers[id] = ids;
  }
  if (!Object.keys(answers).length)
    throw new Error('Answer at least one question, or pass {"skip":true}');
  return answers;
}

function withMember(run: SwarmRun, name: string, patch: Partial<SwarmMember>): SwarmRun {
  return {
    ...run,
    members: run.members.map((entry) => (entry.name === name ? { ...entry, ...patch } : entry)),
  };
}

/** Running members stop; the swarm waits for the user to resume it. */
function interrupted(run: SwarmRun, reason: string, at: number): SwarmRun {
  return {
    ...run,
    status: run.status === "active" ? "paused" : run.status,
    error: run.status === "active" ? reason : run.error,
    members: run.members.map((entry) =>
      entry.state === "running" || entry.state === "stopping"
        ? {
            ...entry,
            state: "stopped",
            stoppedBy: "interrupt",
            stoppedAt: at,
            note: reason,
            retry: resumeNote(reason),
            seen: Math.max(entry.seen, entry.turn?.through ?? 0),
            turn: undefined,
          }
        : entry.state === "merging"
          ? { ...entry, state: "idle" }
          : entry,
    ),
  };
}

const inactive = (run: SwarmRun) =>
  run.status === "paused"
    ? `This swarm is paused: ${run.error ?? "it was interrupted"}. board still works. Tell the user and ask them to resume it in Natsu.`
    : `This swarm is ${run.status}. board still works; other actions do not.`;

export class SwarmEngine {
  private runs: SwarmRun[] = [];
  private listeners = new Set<() => void>();
  private host: SwarmHost | null = null;
  private loaded = new Set<string>();
  private starting = new Set<string>();
  private saves = Promise.resolve();
  private actions = Promise.resolve();
  private inflight = new Map<string, { signature: string; promise: Promise<unknown> }>();
  private pumping = false;
  private pumpAgain = false;
  private waking = new Set<string>();
  /** Write checks still resolving, per turn; a turn settles after them. */
  private writeChecks = new Map<string, Set<Promise<void>>>();
  private boards = new Map<string, string>();

  constructor(
    private readonly store: SwarmStore = tauriStore,
    private readonly clock: () => number = () => Date.now(),
  ) {}

  bind(host: SwarmHost) {
    this.host = host;
  }
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  snapshot = () => this.runs;
  run(id: string) {
    return this.runs.find((run) => run.id === id);
  }
  /** The lead's swarm that is active or paused. */
  forLead(leadId: string) {
    return this.runs.find(
      (run) => run.leadId === leadId && (run.status === "active" || run.status === "paused"),
    );
  }
  /** The live swarm a session leads or belongs to. */
  forSession(id: string) {
    return this.runs.find(
      (run) =>
        (run.status === "active" || run.status === "paused" || run.members.some(busy)) &&
        (run.leadId === id || run.members.some((entry) => entry.sessionId === id && live(entry))),
    );
  }

  private emit() {
    for (const listener of this.listeners) listener();
  }
  private replace(run: SwarmRun) {
    this.runs = [...this.runs.filter((entry) => entry.id !== run.id), run];
    this.emit();
  }
  private requireHost(): SwarmHost {
    if (!this.host) throw new Error("Natsu is still starting");
    return this.host;
  }

  /** Update memory now, then persist in order. A failed save pauses the swarm. */
  private async commit(run: SwarmRun): Promise<void> {
    this.replace(run);
    const saved = this.saves
      .catch(() => undefined)
      .then(async () => {
        await this.store.save(run);
        await this.writeBoard(run);
      });
    this.saves = saved;
    try {
      await saved;
    } catch (error) {
      const current = this.run(run.id);
      if (current?.status === "active") {
        const reason = `Could not save the swarm: ${messageOf(error)}`;
        this.replace(interrupted(current, reason, this.clock()));
        await Promise.allSettled(
          current.members
            .filter((entry) => entry.state === "running" || entry.state === "stopping")
            .map((entry) => this.host?.stop(entry.sessionId)),
        );
      }
      throw error;
    }
  }

  private async writeBoard(run: SwarmRun) {
    const signature = `${run.posts.length}|${run.members
      .map(
        (entry) =>
          `${entry.name}:${entry.state}:${entry.files.join(";")}:${entry.workspace?.checkoutCwd ?? ""}`,
      )
      .join(",")}`;
    if (this.boards.get(run.id) === signature) return;
    try {
      await this.store.board(run.id, boardMarkdown(run));
      this.boards.set(run.id, signature);
    } catch (error) {
      console.error("Could not write the swarm board", error);
    }
  }

  /** For the planning prompt; `start` detects it again. */
  isolation(cwd: string): Promise<SwarmIsolation> {
    return this.store.isolation(cwd);
  }

  async hydrate(leadId: string) {
    if (this.loaded.has(leadId)) return;
    this.loaded.add(leadId);
    try {
      for (const saved of await this.store.list(leadId)) {
        if (this.run(saved.id)) continue;
        if (saved.status !== "active" && !saved.members.some(busy)) {
          this.replace(saved);
          continue;
        }
        await Promise.allSettled(
          saved.members.filter(busy).map((entry) => this.host?.stop(entry.sessionId)),
        );
        await this.store.disable(leadId).catch(() => undefined);
        await this.commit(
          interrupted(saved, "Natsu stopped while the swarm was active.", this.clock()),
        );
      }
    } catch (error) {
      this.loaded.delete(leadId);
      throw error;
    }
  }

  async start(leadId: string, blockId: string, proposal: SwarmProposal) {
    if (this.starting.has(leadId)) throw new Error("The swarm is already starting");
    this.starting.add(leadId);
    try {
      await this.begin(leadId, blockId, proposal);
    } finally {
      this.starting.delete(leadId);
    }
  }

  private async begin(leadId: string, blockId: string, proposal: SwarmProposal) {
    if (proposal.status !== "ready") throw new Error("Review a finished plan before starting");
    const host = this.requireHost();
    const lead = host.session(leadId);
    if (!lead) throw new Error("The lead session is unavailable");
    if (lead.busy) throw new Error("Wait for the lead's current turn to finish");
    const checkout = lead.worktreeCwd ?? lead.cwd;
    if (
      !sameCheckout(lead.cwd, proposal.cwd) ||
      !sameCheckout(checkout, proposal.checkoutCwd ?? proposal.cwd)
    )
      throw new Error("Return to the plan's checkout before starting");
    if (this.forLead(leadId)) throw new Error("Stop the current swarm before starting another");
    if (this.run(blockId)) throw new Error("This plan has already run");
    const limits = validateLimits(proposal.limits);
    // Detected again here: the folder may have changed since planning.
    const isolation = await this.store.isolation(checkout);
    if (isolation === "shared") {
      const blocker = host
        .sessions()
        .find(
          (session) =>
            session.id !== leadId &&
            session.busy &&
            sameCheckout(session.worktreeCwd ?? session.cwd, checkout),
        );
      if (blocker)
        throw new Error(
          `"${blocker.title.trim() || blocker.id}" is still running in this checkout. Stop it before starting the swarm.`,
        );
    }
    const available = host.choices();
    const choices = proposal.choices.filter((choice) =>
      available.some(
        (entry) =>
          entry.harness === choice.harness &&
          entry.models.some((model) => model.id === choice.model),
      ),
    );
    const planned = validateSwarmMembers(proposal.members, choices, checkout);
    const members: SwarmMember[] = await Promise.all(
      planned.map(async (entry) => ({
        name: entry.name,
        sessionId: crypto.randomUUID(),
        role: entry.role,
        harness: entry.harness,
        model: entry.model,
        ...(entry.modelSettings ? { modelSettings: entry.modelSettings } : {}),
        files: entry.files,
        scopes: entry.files.length ? await this.store.scopes(checkout, entry.files) : [],
        watches: entry.watches,
        state: "idle" as const,
        seen: 0,
        turns: 0,
      })),
    );
    const cli = await this.store.enable(leadId, checkout, isolation === "shared");
    try {
      // The lead's next process starts with its control grant.
      await host.stop(leadId);
      const now = this.clock();
      let run: SwarmRun = {
        version: 1,
        id: blockId,
        leadId,
        title: proposal.title,
        goal: proposal.request,
        workspace: workspaceIdentity(lead.cwd, checkout, lead.branch),
        isolation,
        status: "active",
        limits,
        choices,
        ...(proposal.preferences ? { preferences: proposal.preferences } : {}),
        members,
        posts: [],
        turns: 0,
        leadSeen: 0,
        announced: [],
        startedAt: now,
        cli,
        epoch: crypto.randomUUID(),
        requests: {},
      };
      for (const entry of planned)
        run = addPost(run, LEAD, { to: [entry.name], text: entry.brief, quiet: !entry.wake }, now);
      run = {
        ...run,
        leadSeen: run.posts.length,
        boardFile: await this.store.board(run.id, boardMarkdown(run)),
      };
      await this.commit(run);
    } catch (error) {
      await this.store.disable(leadId).catch(() => undefined);
      throw error;
    }
    void this.pump();
    this.sync();
  }

  private async pump() {
    if (this.pumping) {
      this.pumpAgain = true;
      return;
    }
    if (!this.host) return;
    this.pumping = true;
    try {
      for (const { id } of [...this.runs]) {
        const run = this.run(id);
        if (!run || run.status !== "active") continue;
        const starts = nextTurns(run);
        if (!starts.length) continue;
        if (!this.host.session(run.leadId)) {
          await this.stop(run.id);
          continue;
        }
        const now = this.clock();
        // `through` is what the turn has been given; launch raises it when
        // the prompt is actually submitted.
        const turns = new Map(
          starts.map((entry) => [
            entry.name,
            { id: crypto.randomUUID(), through: entry.seen, startedAt: now },
          ]),
        );
        await this.commit({
          ...run,
          turns: run.turns + starts.length,
          members: run.members.map((entry) =>
            turns.has(entry.name)
              ? {
                  ...entry,
                  state: "running",
                  turn: turns.get(entry.name),
                  stoppedBy: undefined,
                  stoppedAt: undefined,
                  note: undefined,
                }
              : entry,
          ),
        });
        for (const [name, turn] of turns) {
          this.writeChecks.set(turn.id, new Set());
          void this.launch(run.id, name, turn.id);
        }
      }
    } catch (error) {
      console.error("Swarm dispatch failed", error);
    } finally {
      this.pumping = false;
      if (this.pumpAgain) {
        this.pumpAgain = false;
        void this.pump();
      }
    }
  }

  /** The member's turn, if it is still the one in flight. */
  private current(runId: string, name: string, turnId: string) {
    const run = this.run(runId);
    const found = run && member(run, name);
    return run?.status === "active" && found?.state === "running" && found.turn?.id === turnId
      ? { run, member: found }
      : undefined;
  }

  private async launch(runId: string, name: string, turnId: string) {
    const host = this.requireHost();
    try {
      let at = this.current(runId, name, turnId);
      if (!at) return;
      const { harness, model } = at.member;
      if (
        !host
          .choices()
          .some(
            (choice) =>
              choice.harness === harness && choice.models.some((entry) => entry.id === model),
          )
      )
        throw new Error(`${harness}/${model} is no longer available.`);
      const prepared = await host.prepare(at.run, at.member);
      at = this.current(runId, name, turnId);
      if (!at) return;
      const writeScopes = readOnly(at.member)
        ? []
        : await this.store.scopes(prepared.workspace.checkoutCwd, at.member.files);
      at = this.current(runId, name, turnId);
      if (!at) return;
      // Deliver everything on the board right now, and record exactly that.
      const through = at.run.posts.length;
      const ready = withMember(at.run, name, {
        workspace: prepared.workspace,
        scratchDir: prepared.scratchDir,
        writeScopes,
        turn: { ...at.member.turn!, through },
      });
      const prompt = memberTurn(ready, member(ready, name)!, {
        now: this.clock(),
        checkout: readOnly(at.member) ? undefined : prepared.workspace.checkoutCwd,
        scratchDir: prepared.scratchDir,
      });
      const saved = this.commit(withMember(ready, name, { retry: undefined }));
      host.submit(at.member.sessionId, prompt, (outcome) => {
        void this.settle(runId, name, turnId, outcome).catch(console.error);
      });
      await saved;
    } catch (error) {
      await this.settle(runId, name, turnId, {
        status: "failed",
        text: "",
        error: messageOf(error),
      });
    }
  }

  /**
   * Files a writer changed in its own checkout outside its write scope. Tool
   * events only report structured edits; this sees shell writes as well.
   */
  private async strayChanges(run: SwarmRun, found: SwarmMember): Promise<string[]> {
    if (readOnly(found) || sharedFolder(run) || !found.workspace || !found.writeScopes) return [];
    try {
      const outside = await pathsOutsideScopes(
        await this.requireHost().changes(run, found),
        found.writeScopes,
        (path) => this.store.resolvePath(path),
      );
      const root = `${orchestrationPathKey(found.workspace.checkoutCwd)}/`;
      return outside.map((path) => {
        const key = orchestrationPathKey(path);
        return key.startsWith(root) ? path.slice(root.length - key.length) : path;
      });
    } catch (error) {
      // The merge checks again and refuses what it cannot verify.
      console.error("Could not check a swarm member's checkout", error);
      return [];
    }
  }

  private async settle(runId: string, name: string, turnId: string, outcome: TurnOutcome) {
    // Only the turn still in flight settles; a stopped or paused one does not.
    const inFlight = () => {
      const run = this.run(runId);
      const found = run && member(run, name);
      return run && found?.state === "running" && found.turn?.id === turnId
        ? { run, found, turn: found.turn }
        : undefined;
    };
    if (!inFlight()) return;
    await Promise.all(this.writeChecks.get(turnId) ?? []);
    const ended = inFlight();
    if (!ended) return;
    const stray =
      outcome.status === "completed" ? await this.strayChanges(ended.run, ended.found) : [];
    const at = inFlight();
    if (!at) return;
    const { run, found } = at;
    this.writeChecks.delete(turnId);
    const now = this.clock();
    let next: SwarmRun;
    try {
      if (outcome.status !== "completed")
        throw new Error(
          outcome.error ??
            (outcome.status === "cancelled"
              ? "The turn was cancelled."
              : "The turn did not complete."),
        );
      next = withMember(addPost(run, name, replyPost(run, found, outcome.text), now), name, {
        state: "idle",
        seen: at.turn.through,
        turn: undefined,
        turns: found.turns + 1,
        // Its reply is posted either way; the lead hears why it is stopped.
        ...(stray.length
          ? {
              state: "stopped" as const,
              stoppedBy: "boundary" as const,
              stoppedAt: now,
              note: `its checkout changes ${stray.slice(0, 8).join(", ")}, outside its files (${found.files.join(", ")}). Its checkout was kept as it is.`,
            }
          : {}),
      });
    } catch (error) {
      next = withMember(run, name, {
        state: "stopped",
        stoppedBy: "failure",
        stoppedAt: now,
        note: messageOf(error),
        // Posts already in its conversation are not new mail next time.
        seen: Math.max(found.seen, at.turn.through),
        turn: undefined,
      });
    }
    await this.commit(next);
    void this.pump();
    this.sync();
  }

  /** Stop a member's turn in flight and record why. */
  private async halt(
    runId: string,
    name: string,
    turnId: string | undefined,
    kind: StopKind,
    note: string,
  ): Promise<boolean> {
    const run = this.run(runId);
    const found = run && member(run, name);
    if (!run || found?.state !== "running" || (turnId && found.turn?.id !== turnId)) return false;
    await this.commit(withMember(run, name, { state: "stopping" }));
    await this.host?.stop(found.sessionId);
    const latest = this.run(runId)!;
    await this.commit(
      withMember(latest, name, {
        state: "stopped",
        stoppedBy: kind,
        stoppedAt: this.clock(),
        note,
        seen: Math.max(found.seen, found.turn?.through ?? 0),
        turn: undefined,
        ...(kind === "interrupt" ? { retry: resumeNote(note) } : {}),
      }),
    );
    if (found.turn) this.writeChecks.delete(found.turn.id);
    void this.pump();
    this.sync();
    return true;
  }

  /** Writes reported by a member's harness, checked against its boundary. */
  observe(sessionId: string, event: HarnessEvent) {
    if (event.type !== "tool.started" && event.type !== "tool.updated") return;
    if (
      event.preview?.kind !== "write" ||
      ["failed", "error", "cancelled"].includes(event.status ?? "")
    )
      return;
    const run = this.runs.find(
      (entry) =>
        entry.status === "active" &&
        entry.members.some((found) => found.sessionId === sessionId && found.state === "running"),
    );
    const found = run?.members.find((entry) => entry.sessionId === sessionId);
    const turnId = found?.turn?.id;
    if (!run || !found || !turnId) return;
    const paths = event.paths ?? (event.preview.path ? [event.preview.path] : []);
    const base = found.workspace?.checkoutCwd ?? run.workspace.checkoutCwd;
    const allowed = [
      ...(readOnly(found) ? [] : (found.writeScopes ?? found.scopes)),
      ...(found.scratchDir ? [found.scratchDir] : []),
    ].map(orchestrationPathKey);
    const checks = this.writeChecks.get(turnId);
    const check = (async () => {
      for (const path of paths) {
        const absolute = /^(?:[\\/]|[a-z]:[\\/])/i.test(path) ? path : `${base}/${path}`;
        let resolved: string;
        try {
          resolved = await this.store.resolvePath(absolute);
        } catch (error) {
          await this.halt(
            run.id,
            found.name,
            turnId,
            "boundary",
            `could not verify its write to ${path}: ${messageOf(error)}`,
          );
          return;
        }
        const key = orchestrationPathKey(resolved);
        if (allowed.some((scope) => contains(scope, key))) continue;
        await this.halt(
          run.id,
          found.name,
          turnId,
          "boundary",
          `it wrote ${path}, outside ${readOnly(found) ? "its read-only boundary" : `its files (${found.files.join(", ")})`}. ${sharedFolder(run) ? "What it wrote stays in the folder." : "Its checkout was kept as it is."}`,
        );
        return;
      }
    })().catch(console.error);
    checks?.add(check);
    void check.finally(() => checks?.delete(check));
  }

  /** What a member is blocked on, if anything. The lead answers for it. */
  pendingInput(entry: SwarmMember) {
    const session = this.host?.session(entry.sessionId);
    const pending = session && pendingApprovalForSession(session);
    if (!pending) return undefined;
    return {
      kind: pending.kind,
      requestId: pending.requestId,
      label: pending.label,
      detail:
        pending.kind === "approval"
          ? (pending.block?.tool?.detail?.trim() ?? pending.block?.text)
          : undefined,
      questions: session?.pendingQuestion?.questions,
    };
  }

  private approvals(run: SwarmRun): LeadEvent[] {
    return run.members.flatMap((entry) => {
      const pending = entry.state === "running" ? this.pendingInput(entry) : undefined;
      if (!pending) return [];
      return [
        {
          key: `input:${entry.name}:${pending.requestId}`,
          text: `${entry.name} needs ${pending.kind === "approval" ? "an approval" : "an answer"} (requestId ${pending.requestId}): ${pending.label}${pending.detail ? `\n${pending.detail.slice(0, 2000)}` : ""}${pending.questions ? `\n${JSON.stringify(pending.questions)}` : ""}`,
        },
      ];
    });
  }

  /** Wake the lead of every active swarm that has a reason to hear from it. */
  sync() {
    for (const run of this.runs) {
      if (run.status !== "active" || this.waking.has(run.id)) continue;
      const lead = this.host?.session(run.leadId);
      if (!lead || lead.busy || lead.queuedMessages?.length) continue;
      if (!leadWake(run, this.approvals(run))) continue;
      this.waking.add(run.id);
      // Let session state settle first; never interrupt the user's input.
      setTimeout(() => {
        void this.wakeLead(run.id)
          .catch((error) => console.error("Could not wake the swarm lead", error))
          .finally(() => this.waking.delete(run.id));
      }, 0);
    }
  }

  private async wakeLead(runId: string) {
    const run = this.run(runId);
    const lead = run && this.host?.session(run.leadId);
    if (!run || run.status !== "active" || !lead || lead.busy || lead.queuedMessages?.length)
      return;
    const wake = leadWake(run, this.approvals(run));
    if (!wake) return;
    const body = leadWakeText(run, wake, this.clock());
    const before = { leadSeen: run.leadSeen, announced: run.announced };
    await this.commit({
      ...run,
      turns: run.turns + 1,
      leadSeen: run.posts.length,
      announced: [...run.announced, ...wake.events.map((event) => event.key)].slice(-500),
    });
    this.requireHost().submit(run.leadId, body, (outcome) => {
      if (outcome.status === "completed") {
        this.sync();
        return;
      }
      const latest = this.run(runId);
      if (!latest || latest.status !== "active") return;
      // Resume delivers this wake again.
      void this.pause(
        { ...latest, ...before },
        outcome.error ?? "The lead's turn was interrupted.",
      ).catch(console.error);
    });
  }

  private async pause(run: SwarmRun, reason: string) {
    if (run.status !== "active") return;
    await this.commit({ ...run, status: "paused", error: reason });
    for (const entry of this.run(run.id)!.members.filter((found) => found.state === "running"))
      await this.halt(run.id, entry.name, undefined, "interrupt", reason);
  }

  async resume(runId: string) {
    const run = this.run(runId);
    if (!run || run.status !== "paused") throw new Error("This swarm is not paused");
    const lead = this.host?.session(run.leadId);
    if (!lead) throw new Error("The lead session is unavailable");
    if (lead.busy) throw new Error("Wait for the lead's turn to finish before resuming");
    if (!sameCheckout(lead.worktreeCwd ?? lead.cwd, run.workspace.checkoutCwd))
      throw new Error("Return the lead to its checkout before resuming");
    if (run.members.some((entry) => entry.state === "running" || entry.state === "stopping"))
      throw new Error("Wait for members to stop before resuming");
    const cli = await this.store.enable(run.leadId, run.workspace.checkoutCwd, sharedFolder(run));
    try {
      await this.requireHost().stop(run.leadId);
      const latest = this.run(runId)!;
      await this.commit({
        ...latest,
        status: "active",
        error: undefined,
        cli,
        epoch: crypto.randomUUID(),
        members: latest.members.map((entry) =>
          entry.state === "stopped" && entry.stoppedBy === "interrupt"
            ? {
                ...entry,
                state: "idle",
                stoppedBy: undefined,
                stoppedAt: undefined,
                note: undefined,
                retry: entry.retry ?? resumeNote(latest.error ?? "the swarm was paused"),
              }
            : entry,
        ),
      });
    } catch (error) {
      await this.store.disable(run.leadId).catch(() => undefined);
      throw error;
    }
    void this.pump();
    this.sync();
  }

  /**
   * Continue a finished or stopped swarm with a follow-up user post.
   * Re-grants lead control, tops up turn budget if low, keeps member
   * conversations/history, and wakes the addressed recipient(s).
   */
  async reopen(runId: string, to: string[], body: string) {
    const initial = this.run(runId);
    if (!initial || (initial.status !== "finished" && initial.status !== "stopped"))
      throw new Error("Only a finished or stopped swarm can be continued");
    if (this.starting.has(initial.leadId)) throw new Error("The swarm is already starting");
    this.starting.add(initial.leadId);
    try {
      const run = this.run(runId);
      if (!run || (run.status !== "finished" && run.status !== "stopped"))
        throw new Error("Only a finished or stopped swarm can be continued");
      const host = this.requireHost();
      const lead = host.session(run.leadId);
      if (!lead) throw new Error("The lead session is unavailable");
      if (lead.busy) throw new Error("Wait for the lead's turn to finish before continuing");
      const checkout = lead.worktreeCwd ?? lead.cwd;
      if (!sameCheckout(checkout, run.workspace.checkoutCwd))
        throw new Error("Return the lead to its checkout before continuing");
      if (this.forLead(run.leadId))
        throw new Error("Stop the current swarm before continuing another");
      if (run.members.some(busy)) throw new Error("Wait for members to stop before continuing");
      if (sharedFolder(run)) {
        const blocker = host
          .sessions()
          .find(
            (session) =>
              session.id !== run.leadId &&
              session.busy &&
              sameCheckout(session.worktreeCwd ?? session.cwd, checkout),
          );
        if (blocker)
          throw new Error(
            `"${blocker.title.trim() || blocker.id}" is still running in this checkout. Stop it before continuing the swarm.`,
          );
      }
      const targets = to.length ? to : [LEAD];
      // Validate recipients, text, and board limits before touching control grants.
      addPost(run, USER, { to: targets, text: body }, this.clock());
      const cli = await this.store.enable(run.leadId, run.workspace.checkoutCwd, sharedFolder(run));
      try {
        await host.stop(run.leadId);
        const latest = this.run(runId)!;
        const now = this.clock();
        const limits =
          remainingTurns(latest) < REOPEN_TURNS
            ? { ...latest.limits, turns: latest.limits.turns + REOPEN_TURNS }
            : latest.limits;
        const priorPosts = latest.posts.length;
        const members = latest.members.map((entry) => {
          if (
            entry.state === "stopped" &&
            entry.stoppedBy === "lead" &&
            entry.note === "The swarm was stopped."
          ) {
            return {
              ...entry,
              state: "idle" as const,
              stoppedBy: undefined,
              stoppedAt: undefined,
              note: undefined,
              retry: undefined,
              seen: Math.max(entry.seen, priorPosts),
            };
          }
          if (entry.state === "idle" && wanted(latest, entry)) {
            return {
              ...entry,
              retry: undefined,
              seen: Math.max(entry.seen, priorPosts),
            };
          }
          return entry;
        });
        let next: SwarmRun = {
          ...latest,
          status: "active",
          error: undefined,
          limits,
          cli,
          epoch: crypto.randomUUID(),
          leadSeen: priorPosts,
          announced: latest.announced.filter((key) => !key.startsWith("budget:")),
          requests: {},
          members,
        };
        next = addPost(next, USER, { to: targets, text: body }, now);
        if (!next.boardFile) {
          next = {
            ...next,
            boardFile: await this.store.board(next.id, boardMarkdown(next)),
          };
        }
        await this.commit(next);
      } catch (error) {
        await this.store.disable(run.leadId).catch(() => undefined);
        throw error;
      }
      void this.pump();
      this.sync();
    } finally {
      this.starting.delete(initial.leadId);
    }
  }

  /** Stop the swarm. Unchanged checkouts are removed; changed ones are kept. */
  async stop(runId: string) {
    const run = this.run(runId);
    if (!run || (run.status !== "active" && run.status !== "paused" && !run.members.some(busy)))
      return;
    await this.commit({ ...run, status: "stopped" }).catch(console.error);
    await Promise.allSettled(
      [
        run.leadId,
        ...run.members
          .filter((entry) => entry.state === "running" || entry.state === "stopping")
          .map((entry) => entry.sessionId),
      ].map((id) => this.host?.stop(id)),
    );
    const latest = this.run(runId)!;
    await this.commit({
      ...latest,
      members: latest.members.map((entry) =>
        busy(entry)
          ? {
              ...entry,
              state: "stopped",
              stoppedBy: "lead",
              stoppedAt: this.clock(),
              note: "The swarm was stopped.",
              turn: undefined,
            }
          : entry,
      ),
    }).catch(console.error);
    for (const entry of this.run(runId)!.members)
      if (entry.workspace && !readOnly(entry) && !sharedFolder(run))
        await this.discardIfUnchanged(runId, entry.name);
    await this.store.disable(run.leadId).catch(console.error);
  }

  private async discardIfUnchanged(runId: string, name: string): Promise<boolean> {
    const run = this.run(runId);
    const found = run && member(run, name);
    if (!run || !found?.workspace) return true;
    const cleaned = await this.requireHost()
      .discard(run, found, true)
      .catch(() => false);
    if (cleaned)
      await this.commit(
        withMember(this.run(runId)!, name, { workspace: undefined, writeScopes: undefined }),
      ).catch(console.error);
    return cleaned;
  }

  stopForSession(id: string): Promise<unknown> | null {
    const run = this.forSession(id);
    if (!run) return null;
    if (run.leadId === id) return this.stop(run.id);
    const found = run.members.find((entry) => entry.sessionId === id);
    return found ? this.halt(run.id, found.name, undefined, "lead", "Stopped by the user.") : null;
  }

  /** Drain control writes before the database removes a lead or member. */
  deleteSession(id: string, remove: () => Promise<void>): Promise<void> {
    const result = this.actions
      .catch(() => undefined)
      .then(async () => {
        const run = this.forSession(id);
        if (run) await this.stop(run.id);
        await this.saves.catch(() => undefined);
        await remove();
        // The database dropped the lead's swarms or retired the member.
        const before = this.runs;
        this.runs = this.runs
          .filter((entry) => entry.leadId !== id)
          .map((entry) =>
            entry.members.some((found) => found.sessionId === id)
              ? {
                  ...entry,
                  members: entry.members.map((found) =>
                    found.sessionId === id ? { ...found, state: "retired" as const } : found,
                  ),
                }
              : entry,
          );
        if (
          this.runs.length !== before.length ||
          this.runs.some((entry, index) => entry !== before[index])
        )
          this.emit();
      });
    this.actions = result.catch(() => undefined);
    return result;
  }

  submissionError(id: string, managed = false, readOnly = false): string | null {
    if (managed) return null;
    const session = this.host?.session(id);
    if (!session) return null;
    const checkout = session.worktreeCwd ?? session.cwd;
    const live = (run: SwarmRun) =>
      run.status === "active" || run.status === "paused" || run.members.some(busy);
    if (
      this.runs.some(
        (run) =>
          live(run) &&
          run.members.some((entry) => entry.sessionId === id && entry.state !== "retired"),
      )
    )
      return "This agent is a Swarm member. Post to it on the Swarm board, or stop the swarm first.";
    if (
      this.runs.some(
        (run) =>
          live(run) &&
          run.members.some(
            (entry) =>
              entry.state !== "retired" &&
              entry.sessionId !== id &&
              entry.workspace?.kind === "worktree" &&
              checkoutsOverlap(entry.workspace.checkoutCwd, checkout),
          ),
      )
    )
      return "This worktree belongs to an active swarm member. Stop or finish the swarm before starting independent work here.";
    const own = this.forLead(id);
    if (own?.status === "paused")
      return "Resume or stop the swarm before sending the lead another turn.";
    if (own && !sameCheckout(own.workspace.checkoutCwd, checkout))
      return "Return the lead to its checkout or stop the swarm first.";
    if (
      !readOnly &&
      this.runs.some(
        (run) =>
          live(run) &&
          sharedFolder(run) &&
          run.leadId !== id &&
          checkoutsOverlap(run.workspace.checkoutCwd, checkout),
      )
    )
      return "This checkout has an active swarm in shared-folder mode. Stop it or switch to Plan mode before starting independent work.";
    return null;
  }

  /** The lead's turn text, with the runtime description while it leads. */
  prompt(id: string, text: string): string {
    const run = this.forLead(id);
    if (run?.status !== "active") return text;
    const command = `${shellPath(run.cli)} swarm`;
    return `${text}\n\n${leadRuntime(run, {
      command,
      note: shellNote(command),
      mcp: this.host?.session(id)?.harness === "codex",
    })}`;
  }

  /** The control client a Codex lead mounts as an MCP server. */
  control(id: string) {
    const run = this.forLead(id);
    return run?.status === "active" ? { cli: run.cli, epoch: run.epoch } : undefined;
  }

  leads(id: string): boolean {
    return this.forLead(id)?.status === "active";
  }

  /** The user raises the turn budget; it is theirs to set, not the agents'. */
  async extend(runId: string, turns: number) {
    const run = this.run(runId);
    if (!run || run.status !== "active") throw new Error("This swarm is not active.");
    if (!Number.isInteger(turns) || turns < 1 || turns > 400)
      throw new Error("Add between 1 and 400 turns");
    await this.commit({ ...run, limits: { ...run.limits, turns: run.limits.turns + turns } });
    void this.pump();
    this.sync();
  }

  /** A post written by the user from the board. */
  async post(runId: string, to: string[], body: string) {
    const run = this.run(runId);
    if (!run || run.status !== "active") throw new Error("This swarm is not active.");
    await this.commit(addPost(run, USER, { to, text: body }, this.clock()));
    void this.pump();
    this.sync();
  }

  /** A lead control request from the CLI or MCP client. */
  handle(leadId: string, requestId: string, action: string, input: Record<string, unknown>) {
    checkFields(action, input);
    const run =
      this.forLead(leadId) ?? [...this.runs].reverse().find((entry) => entry.leadId === leadId);
    if (!run) throw new Error("This session leads no swarm.");
    return this.dispatch(run.id, requestId, action, input);
  }

  /** The same actions, taken by the user on the card. */
  act(runId: string, action: string, input: Record<string, unknown>) {
    checkFields(action, input);
    return this.dispatch(runId, crypto.randomUUID(), action, input);
  }

  private async dispatch(
    runId: string,
    requestId: string,
    action: string,
    input: Record<string, unknown>,
  ): Promise<unknown> {
    const signature = JSON.stringify({ action, input });
    const receipts = this.run(runId)?.requests ?? {};
    const receipt = Object.prototype.hasOwnProperty.call(receipts, requestId)
      ? receipts[requestId]
      : undefined;
    if (receipt) {
      if (receipt.signature !== signature)
        throw new Error("Request ID was already used with different input");
      return receipt.result;
    }
    const key = `${runId}:${requestId}`;
    const pending = this.inflight.get(key);
    if (pending) {
      if (pending.signature !== signature)
        throw new Error("Request ID was already used with different input");
      return pending.promise;
    }
    const result = this.actions
      .catch(() => undefined)
      .then(async () => {
        const run = this.run(runId);
        if (!run) throw new Error("This swarm no longer exists.");
        if (action === "board") return this.boardView(run, input);
        if (run.status !== "active") throw new Error(inactive(run));
        return this.execute(run.id, action, input, requestId, signature);
      });
    this.actions = result.then(
      () => undefined,
      () => undefined,
    );
    this.inflight.set(key, { signature, promise: result });
    try {
      return await result;
    } finally {
      this.inflight.delete(key);
      void this.pump();
      this.sync();
    }
  }

  private boardView(run: SwarmRun, input: Record<string, unknown>) {
    const after =
      input.after == null
        ? Math.max(0, run.posts.length - 30)
        : Number.isInteger(input.after) && Number(input.after) >= 0
          ? Number(input.after)
          : (() => {
              throw new Error("after must be a post number");
            })();
    return {
      status: run.status,
      ...(run.error ? { error: run.error } : {}),
      meter: meter(run, this.clock()),
      goal: run.goal,
      limits: run.limits,
      boardFile: run.boardFile,
      members: run.members.map((entry) => {
        const needsInput = this.pendingInput(entry);
        const ctxPercent = contextPercent(this.host?.session(entry.sessionId)?.context);
        return {
          name: entry.name,
          role: entry.role,
          harness: entry.harness,
          model: entry.model,
          ...(readOnly(entry) ? { readOnly: true } : { files: entry.files }),
          ...(entry.watches.length ? { watches: entry.watches } : {}),
          state: entry.state,
          turns: entry.turns,
          ...(ctxPercent != null ? { contextPercent: ctxPercent } : {}),
          ...(entry.workspace && !readOnly(entry) ? { checkout: entry.workspace.checkoutCwd } : {}),
          ...(entry.stoppedBy ? { stoppedBy: entry.stoppedBy, note: entry.note } : {}),
          ...(needsInput ? { needsInput } : {}),
        };
      }),
      posts: run.posts
        .filter((post) => post.n > after)
        .map((post) =>
          post.text.length > 6000
            ? { ...post, text: `${post.text.slice(0, 6000)}\n… (full text in the board file)` }
            : post,
        ),
      choices: run.choices,
      ...(run.preferences ? { preferences: run.preferences } : {}),
    };
  }

  private async execute(
    runId: string,
    action: string,
    input: Record<string, unknown>,
    requestId: string,
    signature: string,
  ): Promise<unknown> {
    const host = this.requireHost();
    const now = () => this.run(runId)!;
    const record = async (next: SwarmRun, result: unknown) => {
      const entries = Object.entries(next.requests);
      const kept = entries.length >= MAX_RECEIPTS ? entries.slice(-(MAX_RECEIPTS - 1)) : entries;
      const requests = Object.fromEntries([...kept, [requestId, { signature, result }]]);
      await this.commit({ ...next, requests });
      return result;
    };
    const target = () => {
      const name = text(input.member, "member", 64);
      const found = member(now(), name);
      if (!found)
        throw new Error(
          `Unknown member "${name}". Members: ${now()
            .members.filter(live)
            .map((entry) => entry.name)
            .join(", ")}.`,
        );
      return found;
    };
    switch (action) {
      case "post": {
        const to = typeof input.to === "string" ? [input.to] : strings(input.to, "to", 16);
        if (!to.length)
          throw new Error('Address the post: "to" is a member name, "all", or a list of names.');
        const next = addPost(
          now(),
          LEAD,
          { to, text: text(input.text, "text", MAX_POST), quiet: input.quiet === true },
          this.clock(),
        );
        return record(next, { n: next.posts.length });
      }
      case "add": {
        const run = now();
        if (run.members.filter(live).length >= MAX_MEMBERS)
          throw new Error(`A swarm has at most ${MAX_MEMBERS} members. Retire one first.`);
        const name = text(input.name, "name", 32).toLowerCase();
        if (!validHandle(name) || run.members.some((entry) => entry.name === name))
          throw new Error(
            `Choose a new lowercase handle (letters, digits, - and _). Taken: ${run.members.map((entry) => entry.name).join(", ")}.`,
          );
        const harness = text(input.harness, "harness", 32) as HarnessId;
        const allowed = run.choices.filter((choice) => choice.harness === harness);
        const model = input.model == null ? allowed[0]?.model : text(input.model, "model", 256);
        if (!model || !allowed.some((choice) => choice.model === model))
          throw new Error(
            `Choose a harness and model from board.choices. ${harness}: ${allowed.map((choice) => choice.model).join(", ") || "not allowed"}.`,
          );
        if (
          !host
            .choices()
            .some(
              (choice) =>
                choice.harness === harness && choice.models.some((entry) => entry.id === model),
            )
        )
          throw new Error(`${harness}/${model} is not available right now.`);
        const modelSettings = validateModelSettings(input.modelSettings);
        const files = strings(input.files ?? [], "files").map((path) =>
          projectRelativeScope(path, run.workspace.checkoutCwd, name),
        );
        const scopes = files.length
          ? await this.store.scopes(run.workspace.checkoutCwd, files)
          : [];
        const owner = now().members.find(
          (entry) =>
            live(entry) &&
            entry.scopes.length &&
            scopes.length &&
            scopesOverlap(entry.scopes, scopes),
        );
        if (owner)
          throw new Error(
            `${owner.name} already writes ${owner.files.join(", ")}. Each file has one owner: choose other files, or retire ${owner.name} first.`,
          );
        const watches = strings(input.watches ?? [], "watches", MAX_MEMBERS).map((entry) =>
          entry.toLowerCase(),
        );
        for (const watched of watches)
          if (!member(now(), watched) || !live(member(now(), watched)!))
            throw new Error(`watches names members of this swarm; unknown or retired: ${watched}.`);
        const wake = typeof input.wake === "boolean" ? input.wake : !watches.length;
        const added: SwarmMember = {
          name,
          sessionId: crypto.randomUUID(),
          role: text(input.role, "role", 160),
          harness,
          model,
          ...(modelSettings ? { modelSettings } : {}),
          files,
          scopes,
          watches,
          state: "idle",
          seen: 0,
          turns: 0,
        };
        const latest = now();
        const next = addPost(
          { ...latest, members: [...latest.members, added] },
          LEAD,
          { to: [name], text: text(input.brief, "brief"), quiet: !wake },
          this.clock(),
        );
        return record(next, {
          name,
          n: next.posts.length,
          ...(files.length ? {} : { readOnly: true }),
        });
      }
      case "scope": {
        const found = target();
        if (!live(found)) throw new Error(`${found.name} is retired.`);
        if (busy(found))
          throw new Error(
            `${found.name} is ${found.state}. Wait for its turn or merge to finish before changing its files.`,
          );
        if (found.state === "stopped" && found.stoppedBy === "boundary")
          throw new Error(
            `${found.name} was stopped at a boundary (${found.note}). Post to it so it can correct its checkout, or retire it.`,
          );
        const run = now();
        const files = strings(input.files ?? [], "files").map((path) =>
          projectRelativeScope(path, run.workspace.checkoutCwd, found.name),
        );
        const scopes = files.length
          ? await this.store.scopes(run.workspace.checkoutCwd, files)
          : [];
        const owner = now().members.find(
          (entry) =>
            live(entry) &&
            entry.name !== found.name &&
            entry.scopes.length &&
            scopes.length &&
            scopesOverlap(entry.scopes, scopes),
        );
        if (owner)
          throw new Error(
            `${owner.name} already writes ${owner.files.join(", ")}. Each file has one owner: choose other files, change ${owner.name}'s files, or retire ${owner.name} first.`,
          );
        if (!sharedFolder(now()) && !readOnly(found) && found.workspace) {
          const cleaned = await this.discardIfUnchanged(runId, found.name);
          if (!cleaned)
            throw new Error(
              `${found.name} has unmerged changes in ${found.workspace.checkoutCwd}. Merge or retire it before changing its files.`,
            );
        }
        const next = withMember(now(), found.name, {
          files,
          scopes,
          writeScopes: undefined,
          workspace: undefined,
        });
        return record(next, {
          member: found.name,
          files,
          ...(files.length ? {} : { readOnly: true }),
        });
      }
      case "merge": {
        const found = target();
        if (sharedFolder(now()))
          return record(now(), {
            merged: false,
            note: `This swarm works in one folder (${now().workspace.checkoutCwd} is not a Git repository with a commit): ${found.name}'s writes are already there. There is nothing to merge.`,
          });
        if (readOnly(found))
          throw new Error(`${found.name} is read-only; it has nothing to merge.`);
        if (found.state === "running" || found.state === "stopping")
          throw new Error(
            `${found.name} is in a turn. Merge it after the turn ends, or stop it first.`,
          );
        if (found.state === "merging") throw new Error(`${found.name} is already being merged.`);
        if (found.state === "retired") throw new Error(`${found.name} is retired.`);
        if (found.state === "stopped" && found.stoppedBy === "boundary")
          throw new Error(
            `${found.name} was stopped at a boundary (${found.note}). Post to it so it can correct its checkout, or retire it.`,
          );
        if (!found.workspace)
          return record(now(), {
            merged: false,
            note: `${found.name} has no checkout: nothing changed since its last merge.`,
          });
        if (input.force !== true) {
          // Only a post that woke its watchers is one they owe a turn to.
          const last = [...now().posts]
            .reverse()
            .find((post) => post.from === found.name && wakes(post));
          const watching = last
            ? now().members.filter(
                (entry) =>
                  live(entry) &&
                  entry.state !== "stopped" &&
                  entry.watches.includes(found.name) &&
                  entry.seen < last.n,
              )
            : [];
          if (watching.length)
            throw new Error(
              `${watching.map((entry) => entry.name).join(", ")} ${watching.length === 1 ? "watches" : "watch"} ${found.name} and ${watching.length === 1 ? "has" : "have"} not finished a turn since its post #${
                last!.n
              }. Wait, or pass "force": true to merge anyway.`,
            );
        }
        const previous: MemberState = found.state;
        await this.commit(withMember(now(), found.name, { state: "merging" }));
        try {
          const merged = await host.merge(now(), member(now(), found.name)!);
          const cleaned = await host
            .discard(now(), member(now(), found.name)!, false)
            .catch(() => false);
          // Recycle clean checkouts of other idle writers so their next turn
          // starts from the newly merged lead checkout instead of a stale one.
          const refreshed: string[] = [];
          const candidates = now().members.filter(
            (entry) =>
              live(entry) &&
              entry.name !== found.name &&
              entry.state === "idle" &&
              !wanted(now(), entry) &&
              !readOnly(entry) &&
              entry.workspace,
          );
          for (const other of candidates) {
            const currentOther = member(now(), other.name);
            if (!currentOther || currentOther.state !== "idle" || !currentOther.workspace) continue;
            await this.commit(withMember(now(), other.name, { state: "merging" }));
            try {
              if (await this.discardIfUnchanged(runId, other.name)) refreshed.push(other.name);
            } finally {
              const afterOther = member(now(), other.name);
              if (afterOther?.state === "merging")
                await this.commit(withMember(now(), other.name, { state: "idle" }));
            }
          }
          // Checks a member ran in its own checkout say nothing about the
          // combination, so say which checkouts this merge did not reach.
          const apart = now()
            .members.filter(
              (entry) =>
                live(entry) && entry.name !== found.name && !readOnly(entry) && entry.workspace,
            )
            .map((entry) => entry.name);
          return record(
            withMember(now(), found.name, {
              state: previous,
              ...(cleaned ? { workspace: undefined, writeScopes: undefined } : {}),
            }),
            {
              merged: true,
              files: merged.files,
              ...(cleaned ? {} : { kept: found.workspace.checkoutCwd }),
              ...(refreshed.length ? { refreshed } : {}),
              note: apart.length
                ? `${now().workspace.checkoutCwd} now holds ${found.name}'s changes. ${apart.join(", ")} ${apart.length === 1 ? "has a checkout" : "have checkouts"} created before this merge, which ${apart.length === 1 ? "does" : "do"} not hold them.`
                : `${now().workspace.checkoutCwd} now holds ${found.name}'s changes with everything merged before. No other member has a checkout of its own.`,
            },
          );
        } catch (error) {
          await this.commit(withMember(now(), found.name, { state: previous }));
          throw error;
        }
      }
      case "steer": {
        const found = target();
        if (found.state !== "running")
          throw new Error(
            `${found.name} is ${found.state}; steer only reaches a member during its turn. Post to it instead.`,
          );
        await host.steer(found.sessionId, text(input.text, "text"));
        return record(now(), { steered: true });
      }
      case "stop": {
        const found = target();
        if (!(await this.halt(runId, found.name, undefined, "lead", "Stopped by the lead.")))
          throw new Error(`${found.name} is ${found.state}, not in a turn.`);
        return record(now(), { stopped: true });
      }
      case "retire": {
        const found = target();
        if (!live(found)) throw new Error(`${found.name} is already retired.`);
        if (found.state === "merging") throw new Error(`${found.name} is being merged.`);
        if (found.state === "running")
          await this.halt(runId, found.name, undefined, "lead", "Retired by the lead.");
        const latest = member(now(), found.name)!;
        let kept: string | undefined;
        if (latest.workspace && !readOnly(latest) && !sharedFolder(now())) {
          const cleaned = await host.discard(now(), latest, true).catch(() => false);
          if (!cleaned) kept = latest.workspace.checkoutCwd;
        }
        return record(
          withMember(now(), found.name, {
            state: "retired",
            turn: undefined,
            ...(kept ? {} : { workspace: undefined }),
          }),
          {
            retired: true,
            ...(kept ? { kept, note: "Its unmerged changes stay in that checkout." } : {}),
          },
        );
      }
      case "respond": {
        const found = target();
        const pending = this.pendingInput(found);
        if (pending?.kind !== "approval")
          throw new Error(`${found.name} is not waiting on an approval.`);
        if (input.requestId !== pending.requestId)
          throw new Error(`Stale requestId. ${found.name} is waiting on ${pending.requestId}.`);
        const decision = text(input.decision, "decision", 16);
        if (decision !== "allow" && decision !== "deny")
          throw new Error('decision must be "allow" or "deny"');
        host.respondApproval(found.sessionId, pending.requestId, decision);
        return record(now(), { decision });
      }
      case "answer": {
        const found = target();
        const pending = this.pendingInput(found);
        if (pending?.kind !== "question")
          throw new Error(`${found.name} is not waiting on a question.`);
        if (input.requestId !== pending.requestId)
          throw new Error(`Stale requestId. ${found.name} is waiting on ${pending.requestId}.`);
        const reply: UserQuestionReply =
          input.skip === true
            ? { kind: "skipped" }
            : { kind: "answered", answers: questionAnswers(input.answers, pending.questions) };
        host.answerQuestion(found.sessionId, pending.requestId, reply);
        return record(now(), { answered: reply.kind === "answered" });
      }
      case "finish": {
        const working = now().members.filter(busy);
        if (working.length)
          throw new Error(
            `${working.map((entry) => entry.name).join(", ")} ${working.length === 1 ? "is" : "are"} still in a turn. Wait, or stop ${working.length === 1 ? "it" : "them"}.`,
          );
        const unmerged: string[] = [];
        for (const entry of now().members.filter(
          (found) => live(found) && !readOnly(found) && found.workspace && !sharedFolder(now()),
        ))
          if (!(await this.discardIfUnchanged(runId, entry.name)))
            unmerged.push(`${entry.name} (${entry.workspace!.checkoutCwd})`);
        if (unmerged.length)
          throw new Error(`Unmerged changes: ${unmerged.join(", ")}. Merge or retire each first.`);
        const result = await record({ ...now(), status: "finished" }, { finished: true });
        await this.store.disable(now().leadId).catch(console.error);
        return result;
      }
      default:
        throw new Error(`Unknown action "${action}".`);
    }
  }
}

export const swarm = new SwarmEngine();

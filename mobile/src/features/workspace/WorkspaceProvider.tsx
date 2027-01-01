import {
  closeWatch,
  hasNativeTranscript,
  nextUpdates,
  openWatch,
} from "@/features/connection/nativeLink";
import {
  createContext,
  use,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { AppState } from "react-native";
import { ComposerDraftContext, ComposerDrafts } from "@/features/sessions/composerDrafts";
import { MAX_CONVERSATIONS, TAIL, turnCache } from "./turnCache";
import { conversationHint, watchRecovery, type RepairResult, type SyncState } from "./watchRecovery";
import {
  useCatalog,
  useConnectionActions,
  useConnectionState,
  type Conversation,
} from "@/features/connection/ConnectionProvider";
import { LinkError, replyLost } from "@/features/connection/linkErrors";
import {
  commandIdFor,
  forgetCommandId,
  receiptScope,
  resolveChoices,
  settleReceipt,
} from "@/features/connection/receipts";
import { includesSession, MONOS_ENABLED } from "@/features/connection/selection";
import type { ModelCatalog, ModelChoice } from "@/features/models/types";
import { toWire, type Attachment } from "@/features/sessions/attachments";
import { t as tNow } from "@/i18n/i18n";
import type { ApprovalDecision, ApprovalPrompt, DisplayedQuestionPrompt, Message, UsageLimitState, Mono, MonoSubsessions, Project, QuestionPrompt, QuestionReply, SessionSummary, Turn, TurnItem } from "./types";
import { applyFrames, type WatchFrame } from "./watchUpdates";
/**
 * The workspace: what the desktop has and what can be done with it. Changes
 * with the catalog, not with every streamed token, so the drawer and screens
 * reading it stay still while a reply streams.
 */
/** A new session's model and permissions, and where it works if not the
 *  project's checkout: a new worktree off HEAD, or an existing one. */
type StartChoice = Partial<ModelChoice> & { workspaceMode?: "worktree"; worktreePath?: string };

export type MonoChange = {
  name?: string;
  mascot?: string;
  color?: string;
  addProject?: string;
  removeProject?: string;
  /** Null goes back to its own model and effort. */
  subsessions?: MonoSubsessions | null;
};
type MonoField = "name" | "mascot" | "color" | "projectIds" | "subsessions";
/** A field changed here, with what the desktop had then: it shows only while
 *  the catalog still has that, so the desktop's own copy takes over. */
type MonoEdits = Record<string, Partial<Record<MonoField, { value: unknown; from: unknown }>>>;
const sameValue = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

type WorkspaceProjects = {
  projects: Project[];
  /** Every project on the desktop, chosen for this phone or not, as a Mono can work in any. */
  allProjects: Project[];
};
type WorkspaceMonos = {
  monos: Mono[];
};
type WorkspaceSessions = {
  sessions: SessionSummary[];
  /** A session as the phone last changed it, or null once deleted here. */
  edited: (session: SessionSummary) => SessionSummary | null;
};
type WorkspaceActions = {
  watch: (id: string) => () => void;
  clearMono: (method: "mono.reset" | "mono.delete", monoId: string) => Promise<void>;
  startSession: (
    projectId: string,
    text: string,
    choice?: StartChoice,
    attachments?: Attachment[],
  ) => Promise<string>;
  sendMessage: (conversationId: string, text: string, attachments?: Attachment[], prompt?: string) => Promise<void>;
  stop: (conversationId: string, visibleRun?: string) => Promise<void>;
  recoverUsage: (conversationId: string, state: UsageLimitState, automatic?: boolean) => Promise<void>;
  /** Answers, or skips, the question an agent waits on, as the desktop's card does. */
  answerQuestion: (
    conversationId: string,
    requestId: number,
    reply: QuestionReply,
  ) => Promise<void>;
  /** Allows one waiting request once, or denies it. Rejects with the
   *  computer's reason, as when it was already decided elsewhere. */
  decideApproval: (
    conversationId: string,
    instance: string,
    decision: ApprovalDecision,
  ) => Promise<void>;
  /** Stops a timed question skipping itself while it is being answered, as on desktop. */
  keepQuestionOpen: (conversationId: string, requestId: number) => Promise<void>;
  /** A page of a project's sessions, newest first, beyond the recent ones the poll carries. */
  listSessions: (
    projectId: string,
    query: string,
    offset: number,
    filters?: SessionListFilters,
  ) => Promise<SessionPage>;
  /** Keeps a paged-in session known, so its screen has its title and model. */
  rememberSession: (session: SessionSummary) => void;
  loadOlder: (conversationId: string) => Promise<void>;
  /** The model sheet's catalog, for a conversation or else a new session in the project. */
  listModels: (projectId: string, conversationId?: string) => Promise<ModelCatalog>;
  /** Sets a conversation's model and settings, or its permissions, as the desktop's pickers do. */
  configureSession: (conversationId: string, choice: Partial<ModelChoice>) => Promise<void>;
  /** Renames a session as the desktop sidebar does; the new title shows at once. */
  renameSession: (session: SessionSummary, title: string) => Promise<void>;
  /**
   * Changes a Mono's look or projects. Shown at once, as the desktop's catalog
   * will have it; undone if the desktop refuses.
   */
  editMono: (mono: Mono, change: MonoChange) => Promise<void>;
  /** Deletes a session on the desktop. It leaves every list at once, and comes
   *  back if the desktop refuses. */
  deleteSession: (conversationId: string) => Promise<void>;
  /** Archives a session on the desktop; like a delete, it leaves every list at once. */
  archiveSession: (conversationId: string) => Promise<void>;
  nativeTranscriptStatus: (id: string, status: NativeTranscriptStatus) => void;
};
type Workspace = WorkspaceProjects & WorkspaceMonos & WorkspaceSessions & WorkspaceActions;
/** The open conversations' turns as they stream in; changes with every frame. */
type Live = {
  retainWindow: (id: string) => (() => void) | undefined;
  messages: Record<string, Message[]>;
  turns: Record<string, Turn[]>;
  pending: Record<string, PendingSend>;
  /** Turns paged in before the ones the watch carries. */
  history: Record<string, History>;
  /** A cache hint reserves the paging row but cannot supply a live anchor. */
  windowOlder: Record<string, boolean | "cached">;
};
/** Whether each conversation works, and why one could not be read. Changes
 *  far less often than the turns, so the screen around a transcript reads
 *  this and leaves the streaming to the transcript. */
type Status = {
  sync: { id: string; state: SyncState } | null;
  retry: () => void;
  busy: Record<string, boolean>;
  runs: Record<string, { id: string; followUp?: Conversation["followUp"]; stopping: boolean }>;
  errors: Record<string, string>;
  /** What each conversation's agent waits on the user to answer. */
  questions: Record<string, DisplayedQuestionPrompt>;
  /** What each conversation's agent waits to be allowed to do. */
  approvals: Record<string, ApprovalPrompt[]>;
  usageLimits: Record<string, UsageLimitState>;
};
export type SessionPage = { sessions: SessionSummary[]; hasMore: boolean };
/** Narrows a page to sessions active since a time, and without some providers.
 *  An older desktop ignores them. */
export type SessionListFilters = { since: number; hiddenHarnesses: string[] };
export const SESSION_PAGE = 30;
/** Earlier turns of a conversation, and whether there are earlier still. */
type History = { turns: Turn[]; older: boolean };
const OLDER_PAGE = 20;
/** An accepted new session may precede its desktop routing catalog by one poll. */
const STARTUP_GRACE_MS = 5_000;

/** A message sent from here that the desktop has not echoed back yet. */
type PendingSend = { turn: Turn; userCount: number; afterUserId?: string };
export type NativeTranscriptStatus = {
  busy: boolean;
  error: string | null;
  hasTurns: boolean;
  userCount: number;
  pendingId: string | null;
  ready?: boolean;
  lastUserId?: string | null;
  notice?: Extract<TurnItem, { type: "notice" }> | null;
  /** Absent from a native build that predates questions. */
  question?: QuestionPrompt | null;
  usageLimit?: UsageLimitState | null;
  /** Persistent across coalesced snapshots; absent from older native builds. */
  questionGeneration?: number;
};
const NO_APPROVALS: ApprovalPrompt[] = [];
const WorkspaceActionsContext = createContext<WorkspaceActions | null>(null);
const WorkspaceProjectsContext = createContext<WorkspaceProjects | null>(null);
const WorkspaceMonosContext = createContext<WorkspaceMonos | null>(null);
const WorkspaceSessionsContext = createContext<WorkspaceSessions | null>(null);
const LiveContext = createContext<Live | null>(null);
const StatusContext = createContext<Status | null>(null);

export function WorkspaceProvider({ children }: { children: ReactNode }) {
  const [drafts] = useState(() => new ComposerDrafts());
  useLayoutEffect(() => () => drafts.dispose(), [drafts]);
  const connectionState = useConnectionState();
  const connectionActions = useConnectionActions();
  const catalog = useCatalog();
  const current = useRef({
    pairing: connectionState.pairing,
    connected: connectionState.connected,
    catalog,
    command: connectionActions.command,
    isCurrent: connectionActions.isCurrent,
  });
  useLayoutEffect(() => {
    current.current = {
      pairing: connectionState.pairing,
      connected: connectionState.connected,
      catalog,
      command: connectionActions.command,
      isCurrent: connectionActions.isCurrent,
    };
  }, [
    connectionState.pairing,
    connectionState.connected,
    catalog,
    connectionActions.command,
    connectionActions.isCurrent,
  ]);
  const [messages, setMessages] = useState<Record<string, Message[]>>({});
  const [turns, setTurns] = useState<Record<string, Turn[]>>({});
  const turnsRef = useRef(turns);
  useLayoutEffect(() => {
    turnsRef.current = turns;
  }, [turns]);
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [usageLimits, setUsageLimits] = useState<Record<string, UsageLimitState>>({});
  const showUsageLimit = useCallback((id: string, state: UsageLimitState | null | undefined) => {
    setUsageLimits(previous => state
      ? JSON.stringify(previous[id]) === JSON.stringify(state) ? previous : withValue(previous, id, state)
      : withoutKey(previous, id));
  }, []);
  const usagePending = useRef(new Set<string>());
  const [questions, setQuestions] = useState<Record<string, DisplayedQuestionPrompt>>({});
  // The question each conversation answered here last. A frame sent before
  // the desktop took the answer must not bring its card back.
  const answered = useRef(new Map<string, number>());
  // A token for each question as it appears, so an answer hides only the
  // showing it answered, not a later one that reuses its ID.
  const displayed = useRef(new Map<string, { requestId: number; token: number; generation?: number }>());
  const nextToken = useRef(0);
  const showQuestion = useCallback((id: string, question: QuestionPrompt | null | undefined, generation?: number) => {
    const previous = displayed.current.get(id);
    const replaced = generation !== undefined && previous?.generation !== undefined && generation > previous.generation;
    // Gone on the desktop too: a later question may reuse the ID.
    if (!question) {
      answered.current.delete(id);
      displayed.current.delete(id);
    } else if (previous?.requestId !== question.requestId || replaced) {
      if (replaced) answered.current.delete(id);
      displayed.current.set(id, { requestId: question.requestId, token: ++nextToken.current, generation });
    } else if (generation !== undefined) {
      // Adopt an unversioned baseline or a recreated transcript's lower counter.
      previous.generation = generation;
    }
    const shown = question && answered.current.get(id) !== question.requestId
      ? { ...question, displayId: displayed.current.get(id)!.token }
      : null;
    setQuestions((previous) =>
      shown
        ? JSON.stringify(previous[id]) === JSON.stringify(shown)
          ? previous
          : withValue(previous, id, shown)
        : withoutKey(previous, id),
    );
  }, []);
  const [approvals, setApprovals] = useState<Record<string, ApprovalPrompt[]>>({});
  // Decided here, by conversation and instance: a frame sent before the
  // computer took the decision must not bring its card back. An instance is
  // never reused, so these need no clearing.
  const decided = useRef(new Set<string>());
  const showApprovals = useCallback((id: string, waiting: ApprovalPrompt[] | undefined) => {
    const shown = (waiting ?? []).filter(({ instance }) => !decided.current.has(`${id}\n${instance}`));
    setApprovals((previous) =>
      shown.length === 0
        ? withoutKey(previous, id)
        : JSON.stringify(previous[id]) === JSON.stringify(shown)
          ? previous
          : withValue(previous, id, shown),
    );
  }, []);
  // The turn each open conversation shows at work, as its computer names it.
  const runIds = useRef(new Map<string, string | null>());
  const [runs, setRuns] = useState<Status["runs"]>({});
  const showRun = useCallback((id: string, frame: Pick<WatchFrame, "runId" | "followUp" | "busy">) => {
    if (frame.runId === undefined && frame.followUp === undefined && frame.busy !== false) return;
    const runId = frame.busy === false ? null : frame.runId === undefined ? runIds.current.get(id) : frame.runId;
    // An older peer can report idle without ever supporting named runs.
    // Keep that separate from an explicit null on a capable peer.
    if (runId !== undefined && (frame.runId !== undefined || runIds.current.has(id)))
      runIds.current.set(id, runId);
    setRuns(previous => {
      if (!runId) return withoutKey(previous, id);
      const old = previous[id]?.id === runId ? previous[id] : undefined;
      const followUp = frame.followUp === undefined ? old?.followUp : frame.followUp;
      if (old && old.followUp === followUp) return previous;
      return withValue(previous, id, { id: runId, followUp, stopping: old?.stopping ?? false });
    });
  }, []);
  const [pending, setPending] = useState<Record<string, PendingSend>>({});
  const pendingRef = useRef(pending);
  useLayoutEffect(() => {
    pendingRef.current = pending;
  }, [pending]);
  const nativeUserCounts = useRef<Record<string, number>>({});
  const nativeLastUsers = useRef<Record<string, string | null>>({});
  const starting = useRef(new Map<string, number>());
  const [history, setHistory] = useState<Record<string, History>>({});
  const historyRef = useRef(history);
  useLayoutEffect(() => {
    historyRef.current = history;
  }, [history]);
  const [windowOlder, setWindowOlder] = useState<Live["windowOlder"]>({});
  const [remembered, setRemembered] = useState<Record<string, SessionSummary>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  // Renames and deletes made here, until the desktop's catalog catches up. A
  // rename holds only while the desktop still has the title it replaced.
  const [renamed, setRenamed] = useState<Record<string, { title: string; from: string }>>({});
  const [monoEdits, setMonoEdits] = useState<MonoEdits>({});
  const [deleted, setDeleted] = useState<ReadonlySet<string>>(new Set());
  // Each mounted route owns its registration. A sheet can leave its parent
  // mounted, and a late cleanup must only release that sheet's own watch.
  const [viewers, setViewers] = useState<{ id: string }[]>([]);
  const watch = useCallback((id: string) => {
    const viewer = { id };
    setViewers((all) => [...all, viewer]);
    return () => setViewers((all) => all.filter((entry) => entry !== viewer));
  }, []);
  const watching = viewers.at(-1)?.id ?? null;
  const watchingRef = useRef(watching);
  useLayoutEffect(() => {
    watchingRef.current = watching;
  }, [watching]);
  const desktop = connectionState.pairing?.desktop.fingerprint;
  const cache = useMemo(() => desktop ? turnCache(desktop) : null, [desktop]);
  // Invalidate pending work synchronously, before the next effect runs.
  const versions = useRef(new Map<string, number>());
  const snapshots = useRef(new Map<string, number>());
  // A route can lose focus to a sheet while its transcript is still mounted.
  // Only its last unmount releases history. Otherwise reopening a long chat
  // asks FlatList to measure a last row outside the initial render window.
  const readers = useRef(new Map<string, number>());
  const inactive = useRef(new Set<string>());
  const loadingOlder = useRef(new Map<string, object>());
  const retainWindow = useCallback((id: string) => {
    if (hasNativeTranscript) return;
    const open = readers.current;
    const recent = inactive.current;
    const requests = loadingOlder.current;
    open.set(id, (open.get(id) ?? 0) + 1);
    recent.delete(id);
    return () => {
      const remaining = (open.get(id) ?? 1) - 1;
      if (remaining) {
        open.set(id, remaining);
        return;
      }
      open.delete(id);
      requests.delete(id);
      const page = turnsRef.current[id];
      const earlier = historyRef.current[id];
      setHistory((previous) => withoutKey(previous, id));
      setMessages((previous) => withoutKey(previous, id));
      if (!page) return;
      recent.add(id);
      const evict = recent.size > MAX_CONVERSATIONS ? recent.values().next().value : undefined;
      if (evict !== undefined) {
        recent.delete(evict);
        snapshots.current.set(evict, (snapshots.current.get(evict) ?? 0) + 1);
      }
      const trim = page.length > TAIL;
      if (trim || evict !== undefined) {
        let next = turnsRef.current;
        if (trim) next = { ...next, [id]: page.slice(-TAIL) };
        if (evict !== undefined) next = withoutKey(next, evict);
        turnsRef.current = next;
        setTurns(next);
      }
      setWindowOlder((previous) => {
        const kept = evict === undefined ? previous : withoutKey(previous, evict);
        return trim || earlier?.turns.length || earlier?.older ? withValue(kept, id, true) : kept;
      });
    };
  }, []);
  const [reset, setReset] = useState<Record<string, number>>({});
  const generation = watching ? reset[watching] : undefined;
  const clearConversation = useCallback((id: string) => {
    const version = (versions.current.get(id) ?? 0) + 1;
    versions.current.set(id, version);
    drafts.clear(id);
    resolveChoices(receiptScope(current.current.pairing?.desktop.fingerprint ?? "", id));
    inactive.current.delete(id);
    loadingOlder.current.delete(id);
    setReset((previous) => withValue(previous, id, version));
    runIds.current.delete(id);
    setRuns(previous => withoutKey(previous, id));
    starting.current.delete(id);
    setHistory((previous) => withoutKey(previous, id));
    setWindowOlder((previous) => withoutKey(previous, id));
    setPending((previous) => withoutKey(previous, id));
    setErrors((previous) => withoutKey(previous, id));
    setMessages((previous) => withoutKey(previous, id));
    setBusy((previous) => withoutKey(previous, id));
    showApprovals(id, []);
    showQuestion(id, null);
    showUsageLimit(id, null);
    turnsRef.current = withoutKey(turnsRef.current, id);
    setTurns((previous) => withoutKey(previous, id));
    void cache?.save(id, []);
  }, [cache, drafts, showApprovals, showQuestion, showUsageLimit]);
  // Backgrounding can start and finish during the same native next() wait.
  // End the old stream explicitly so returning always gets a fresh snapshot.
  const [foreground, setForeground] = useState(() => AppState.currentState === "active");
  useEffect(() => {
    if (hasNativeTranscript) return;
    const subscription = AppState.addEventListener("change", (state) => setForeground(state === "active"));
    return () => subscription.remove();
  }, []);
  const [sync, setSync] = useState<Status["sync"]>(null);
  const recovery = useRef<ReturnType<typeof watchRecovery> | null>(null);
  const retry = useCallback(() => recovery.current?.retry(), []);
  // A compact read can move the live window forward while a reader has
  // older pages open. Keep a contiguous prefix only if it still joins.
  const reconcileHistory = useCallback((id: string, received: Turn[], older?: boolean) => {
    const previous = turnsRef.current[id];
    const overlap = previous?.findIndex((turn) => turn.id === received[0]?.id) ?? -1;
    if (overlap < 0 || older === false) {
      setHistory((history) => withoutKey(history, id));
    } else if (previous && overlap > 0) {
      setHistory((history) => history[id] ? {
        ...history,
        [id]: { ...history[id], turns: withHistory(history[id].turns, previous.slice(0, overlap)) },
      } : history);
    }
  }, []);
  const read = useCallback(async (
    id: string, valid: () => boolean = () => true,
  ): Promise<RepairResult> => {
    const paired = current.current.pairing;
    const version = versions.current.get(id);
    const snapshot = snapshots.current.get(id);
    const relevant = () => current.current.pairing === paired && versions.current.get(id) === version
      && snapshot === snapshots.current.get(id) && valid();
    try {
      const result = await current.current.command<Conversation>(
        "conversation.read",
        { conversationId: id, tail: TAIL },
      );
      if (!relevant()) return "superseded";
      // Responses must still belong to this exact viewer and window.
      if (result.id && result.id !== id) throw new Error(tNow("workspace.connectionProvider.invalidWorkspace"));
      // Pre-compact GPUI and Host builds return up to 30 turns regardless of
      // tail. On a silent cold open that puts the last row beyond Android's
      // initial render window. Only trim peers that can page those turns back.
      const turns = result.turns ?? turnsFromMessages(result.messages);
      const trimmed = !hasNativeTranscript && Array.isArray(result.turns) &&
        typeof result.older === "boolean" && turns.length > TAIL;
      const received = trimmed ? turns.slice(-TAIL) : turns;
      const older = trimmed || result.older;
      if (watchingRef.current === id && recovery.current &&
          !recovery.current.acceptRead(received, result.busy, result)) return "retry";
      snapshots.current.set(id, (snapshot ?? 0) + 1);
      reconcileHistory(id, received, older);
      setMessages((previous) => ({ ...previous, [id]: result.messages }));
      const next = keepUnchanged(turnsRef.current[id], received);
      turnsRef.current = { ...turnsRef.current, [id]: next };
      setTurns((previous) => ({ ...previous, [id]: next }));
      if (!result.busy || !next.length) void cache?.save(id, next, older);
      setPending((previous) => withoutConfirmedPending(previous, id, received));
      if (countUserItems(received) > 0) starting.current.delete(id);
      setBusy((previous) => withValue(previous, id, result.busy));
      showQuestion(id, result.question);
      showApprovals(id, result.approvals);
      showRun(id, result);
      showUsageLimit(id, result.usageLimit);
      setWindowOlder((previous) => withValue(previous, id, !!older));
      setErrors((previous) => withoutKey(previous, id));
      return "received";
    } catch (reason) {
      if (!relevant()) return "superseded";
      const message = reason instanceof Error ? reason.message : String(reason);
      if (!startupCatalogError(starting.current, id, message))
        setErrors((previous) => withValue(previous, id, message));
      return reason instanceof LinkError && !replyLost(reason) ? "refused" : "retry";
    }
  }, [cache, reconcileHistory, showApprovals, showQuestion, showRun, showUsageLimit]);
  // A native next() can be silent for a full heartbeat. Its deadline must
  // not gate a cold open, foreground recovery or a newer catalog entry.
  useEffect(() => {
    if (!watching || !cache || !foreground || hasNativeTranscript) return;
    const id = watching;
    let disposed = false;
    let watchId: number | null = null;
    let epoch = 0;
    let reopen: ReturnType<typeof setTimeout> | undefined;
    let failures = 0;
    // What the watch has built so far: frames are changes against it.
    let known: Turn[] = [];
    const valid = () => !disposed && versions.current.get(id) === generation;
    let firstSnapshot = true;
    let knownOlder: boolean | undefined;
    // "known" may be a rejected patch baseline, while the displayed
    // window can already have been trimmed by its last reader. Flush the
    // last accepted stream page unless an independent read replaced it.
    let unsaved: { turns: Turn[]; snapshot: number } | undefined;
    const accepted = snapshots.current;
    const flush = () => {
      if (unsaved && accepted.get(id) === unsaved.snapshot)
        void cache.save(id, unsaved.turns, knownOlder);
      unsaved = undefined;
    };
    let streaming = false;
    const opened = Date.now();
    let confirmed = false;
    const apply = (frames: WatchFrame[]) => {
      const applied = applyFrames(known, frames);
      if (!applied) return false;
      const latest = frames.findLast((frame) => frame.order && !frame.error);
      if (latest) {
        if (!monitor.snapshot(applied.turns, applied.busy ?? streaming, latest)) {
          // Keep the discarded baseline private so the next patch can be
          // decoded, but don't publish old text or control state.
          known = applied.turns;
          return true;
        }
        const snapshot = (accepted.get(id) ?? 0) + 1;
        accepted.set(id, snapshot);
        // Omitted on patches. A new stream from an older peer may not
        // support paging at all, so its first snapshot replaces any hint.
        if (firstSnapshot || applied.older !== undefined || !applied.turns.length) {
          knownOlder = applied.turns.length ? applied.older : false;
          const older = !!knownOlder;
          setWindowOlder((previous) => withValue(previous, id, older));
        }
        if (firstSnapshot || !applied.turns.length) {
          reconcileHistory(id, applied.turns, applied.older);
          firstSnapshot = false;
        }
        if (applied.busy !== undefined) streaming = applied.busy;
        if (applied.turns !== turnsRef.current[id]) {
          turnsRef.current = { ...turnsRef.current, [id]: applied.turns };
          setTurns((previous) => ({ ...previous, [id]: applied.turns }));
        }
        unsaved = streaming && applied.turns.length ? { turns: applied.turns, snapshot } : undefined;
        if (!unsaved) void cache.save(id, applied.turns, knownOlder);
        known = applied.turns;
        failures = 0;
      } else {
        // A control-only frame has no anchor to validate a disk preview.
        if (!firstSnapshot && applied.older !== undefined) {
          const older = applied.older;
          knownOlder = older;
          setWindowOlder((previous) => withValue(previous, id, older));
        }
        if (applied.busy !== undefined) {
          streaming = applied.busy;
          if (!streaming) flush();
        }
      }
      setPending((previous) => withoutConfirmedPending(previous, id, applied.turns));
      if (countUserItems(applied.turns) > 0) starting.current.delete(id);
      if (applied.busy !== undefined) setBusy((previous) => withValue(previous, id, applied.busy!));
      if (applied.usageLimit !== undefined) showUsageLimit(id, applied.usageLimit);
      for (const question of applied.questions) showQuestion(id, question);
      if (applied.approvals) showApprovals(id, applied.approvals);
      showRun(id, applied);
      const error = applied.error && !startupCatalogError(starting.current, id, applied.error)
        ? applied.error
        : undefined;
      if (error) monitor.failed();
      setErrors((previous) =>
        error ? withValue(previous, id, error) : withoutKey(previous, id),
      );
      return true;
    };
    runIds.current.delete(id);
    if (!turnsRef.current[id]) {
      // A slow cold cache must neither hold up the watch nor overwrite it.
      void cache.read(id).then((cached) => {
        if (!cached || !valid() || turnsRef.current[id]) return;
        turnsRef.current = { ...turnsRef.current, [id]: cached.turns };
        setTurns((previous) => previous[id] ? previous : { ...previous, [id]: cached.turns });
        if (cached.older)
          setWindowOlder((previous) => withValue(previous, id, "cached" as const));
      });
    }
    const close = () => {
      if (watchId !== null) void closeWatch(watchId);
      watchId = null;
    };
    const start = async () => {
      const pairing = current.current.pairing;
      if (!pairing || !valid()) return;
      const own = ++epoch;
      const active = () => valid() && own === epoch && current.current.pairing === pairing;
      try {
        // A previous first turn is a paging anchor, not a resume token.
        const handle = await openWatch(pairing, "conversation.watch", {
          conversationId: id, tail: TAIL, incremental: true,
        });
        if (!active()) {
          void closeWatch(handle);
          return;
        }
        watchId = handle;
        known = turnsRef.current[id] ?? [];
        firstSnapshot = true;
        while (active()) {
          const frames = await nextUpdates<WatchFrame>(handle, 10_000);
          if (!active()) return;
          if (frames.length && !apply(frames)) break;
        }
      } catch {
        // A lost stream and a patch with no valid baseline both need a read.
      }
      if (!active()) return;
      close();
      failures++;
      if ((starting.current.get(id) ?? 0) > Date.now()) {
        // A newly accepted session may not have reached the routing catalog.
        await read(id, active);
        if (active()) reopen = setTimeout(() => void start(), 200);
      } else monitor.retry("stream-ended");
    };
    const monitor = watchRecovery(
      conversationHint(current.current.catalog, id),
      (state) => {
        if (!valid()) return;
        if (state === "current" && !confirmed) {
          confirmed = true;
          if (__DEV__) console.log(`[mobile] first confirmed transcript after ${Date.now() - opened}ms`);
        }
        setSync({ id, state });
      },
      (relevant) => read(id, () => valid() && relevant()),
      () => {
        epoch++;
        close();
        clearTimeout(reopen);
        // Old peers that only answer reads must not trigger a tight open loop.
        const delay = failures ? Math.min(1_000 * 2 ** (failures - 1), 10_000) : 0;
        reopen = setTimeout(() => void start(), delay);
      },
    );
    recovery.current = monitor;
    void start();
    return () => {
      if (valid()) flush();
      disposed = true;
      monitor.dispose();
      recovery.current = null;
      clearTimeout(reopen);
      close();
      setSync(null);
    };
  }, [watching, foreground, cache, generation, read, reconcileHistory, showApprovals, showQuestion, showRun, showUsageLimit]);
  useEffect(() => {
    recovery.current?.catalog(conversationHint(catalog, watching));
  }, [catalog, watching]);
  const offline = !!connectionState.error && !connectionState.connected;
  const wasOffline = useRef(offline);
  useEffect(() => {
    if (wasOffline.current && connectionState.connected) recovery.current?.retry();
    wasOffline.current = offline;
  }, [offline, connectionState.connected]);
  // The native transcript keeps its own watch, and passes on only the fields
  // its build knows, which approvals are not. While the catalog says the open
  // conversation waits on the user, a second, small watch brings them.
  const waiting = !!watching && (
    watching.startsWith("mono:")
      ? catalog.monos.some((mono) => monoConversationId(mono.id) === watching && mono.status === "needs-you")
      : catalog.sessions.some((session) => session.id === watching && session.waiting === "approval")
  );
  useEffect(() => {
    if (!watching || !desktop || !hasNativeTranscript || !waiting) return;
    const id = watching;
    let disposed = false;
    let watchId: number | null = null;
    const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
    const run = async () => {
      while (!disposed) {
        const pairing = current.current.pairing;
        if (AppState.currentState !== "active" || !pairing) {
          await pause(500);
          continue;
        }
        try {
          watchId = await openWatch(pairing, "conversation.watch", {
            conversationId: id,
            tail: 1,
            incremental: true,
          });
          let first = true;
          while (!disposed && AppState.currentState === "active") {
            const frames = await nextUpdates<WatchFrame>(watchId, 10_000);
            if (disposed) break;
            for (const frame of frames) {
              if (frame.error) continue;
              // The first frame has them, unless this computer never sends any.
              if (first && !frame.approvals) return;
              first = false;
              if (Array.isArray(frame.approvals)) showApprovals(id, frame.approvals);
            }
          }
        } catch {
          if (!disposed) await pause(1000);
        } finally {
          if (watchId !== null) void closeWatch(watchId);
          watchId = null;
        }
      }
    };
    void run();
    return () => {
      disposed = true;
      if (watchId !== null) void closeWatch(watchId);
      watchId = null;
      showApprovals(id, undefined);
    };
  }, [watching, desktop, waiting, showApprovals]);
  // Commands under way, by what they ask: asked twice, both get the one answer.
  const inFlight = useRef(new Map<string, Promise<unknown>>());
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const { command, refresh } = connectionActions;
  const mutate = useCallback(<T,>(method: string, params: Record<string, unknown>, settle = true, prompt?: string): Promise<T> => {
    const pairing = current.current.pairing;
    const delivery = method === "conversation.send" || method === "session.start";
    if (delivery && (!mounted.current || !pairing || !current.current.isCurrent(pairing)))
      return Promise.reject(new Error(tNow("workspace.connectionProvider.connectFirst")));
    const computer = pairing?.desktop.fingerprint ?? "";
    // Identical labels on two different prompts are separate operations.
    const signature = JSON.stringify([computer, method, params, prompt]);
    const running = inFlight.current.get(signature);
    if (running) return running as Promise<T>;
    const run = async () => {
      // Kept after a failure, so the user's retry is the same command to the
      // computer, which runs it once.
      const id = commandIdFor(signature);
      let result: T;
      try {
        result = await command<T>(method, params, id);
      } catch (reason) {
        if (!settle || !pairing || !replyLost(reason)) throw reason;
        // It may have run. Find out from that computer; never send it again.
        const scope = receiptScope(computer, String(params.conversationId ?? params.projectId ?? ""));
        try {
          result = await settleReceipt<T>(pairing, id, scope, () => mounted.current, prompt, delivery);
        } catch (unsettled) {
          // A later Stop is for a later turn, not a retry of this one.
          if (method === "session.cancel") forgetCommandId(signature);
          throw unsettled;
        }
      }
      forgetCommandId(signature);
      return result;
    };
    const promise = run().finally(() => inFlight.current.delete(signature));
    inFlight.current.set(signature, promise);
    return promise;
  }, [command]);
  const startSession = useCallback(
    async (projectId: string, text: string, choice?: StartChoice, attachments: Attachment[] = []) => {
      const at = Date.now();
      const result = await mutate<{ sessionId: string }>("session.start", {
        projectId,
        text,
        ...(attachments.length ? { attachments: toWire(attachments) } : {}),
        ...choice,
      });
      // The new route can show its first prompt immediately, before a watch's
      // first frame arrives. Keep it separate from turns so its local ID is
      // never used as a desktop watch cursor, and retire it only on confirmation.
      const id = `pending:${at}`;
      starting.current.set(result.sessionId, Date.now() + STARTUP_GRACE_MS);
      setErrors((previous) => withoutKey(previous, result.sessionId));
      setPending((previous) => ({
        ...previous,
        [result.sessionId]: {
          turn: { id, items: [userItem(id, text, at, attachments)] },
          userCount: 0,
        },
      }));
      setBusy((previous) => withValue(previous, result.sessionId, true));
      // Catalog refresh updates the sidebar; it must not delay opening the chat.
      void refresh();
      return result.sessionId;
    },
    [mutate, refresh],
  );
  // The message shows at once, as its own turn, until the desktop's transcript
  // has one more user message than when it was sent.
  const sendMessage = useCallback(async (conversationId: string, text: string, attachments: Attachment[] = [], prompt?: string) => {
    const owner = current.current.pairing;
    const version = versions.current.get(conversationId);
    const at = Date.now();
    const id = `pending:${at}`;
    const userCount = hasNativeTranscript
      ? (nativeUserCounts.current[conversationId] ?? 0)
      : countUserItems(turnsRef.current[conversationId]);
    const afterUserId = hasNativeTranscript
      ? nativeLastUsers.current[conversationId]
      : lastUser(turnsRef.current[conversationId])?.id;
    setPending((previous) => ({
      ...previous,
      [conversationId]: {
        turn: {
          id,
          items: [
            userItem(id, text, at, attachments),
            // A Mono's chat shows it thinking at once, as the desktop's turn
            // will, so taking that turn over moves nothing on screen.
            ...(conversationId.startsWith("mono:")
              ? [{ type: "header" as const, id: `${id}:header`, live: true, label: tNow("workspace.workspaceProvider.thinking"), entries: [] }]
              : []),
          ],
        },
        userCount,
        ...(afterUserId ? { afterUserId } : {}),
      },
    }));
    try {
      await mutate("conversation.send", {
        conversationId,
        text,
        ...(attachments.length ? { attachments: toWire(attachments) } : {}),
      }, true, prompt);
    } catch (reason) {
      setPending((previous) => previous[conversationId]?.turn.id === id
        ? withoutKey(previous, conversationId)
        : previous);
      throw reason;
    }
    // A late receipt belongs to its original computer and conversation. The
    // connection's command callback may already point at a different peer.
    if (hasNativeTranscript || !mounted.current || !owner || !current.current.isCurrent(owner) ||
        versions.current.get(conversationId) !== version) return;
    // Retire only a confirmed echo. A failed read is not confirmation,
    // and the bounded tail can still have the same number of user items.
    await read(conversationId);
  }, [mutate, read]);
  // Pages in the turns before the earliest one here.
  const loadOlder = useCallback(
    async (conversationId: string) => {
      if (loadingOlder.current.has(conversationId)) return;
      const before = (
        historyRef.current[conversationId]?.turns[0] ?? turnsRef.current[conversationId]?.[0]
      )?.id;
      if (!before) return;
      const version = versions.current.get(conversationId);
      const request = {};
      loadingOlder.current.set(conversationId, request);
      try {
        const page = await command<History>("conversation.older", {
          conversationId,
          before,
          limit: OLDER_PAGE,
        });
        const currentBefore = (historyRef.current[conversationId]?.turns[0] ?? turnsRef.current[conversationId]?.[0])?.id;
        if (loadingOlder.current.get(conversationId) !== request ||
            versions.current.get(conversationId) !== version || currentBefore !== before) return;
        setHistory((previous) => ({
          ...previous,
          [conversationId]: {
            turns: [...page.turns, ...(previous[conversationId]?.turns ?? [])],
            older: page.older,
          },
        }));
      } finally {
        if (loadingOlder.current.get(conversationId) === request) loadingOlder.current.delete(conversationId);
      }
    },
    [command],
  );
  const listModels = useCallback(
    (projectId: string, conversationId?: string) =>
      command<ModelCatalog>("models.list", {
        projectId,
        ...(conversationId ? { conversationId } : {}),
      }),
    [command],
  );
  const configureSession = useCallback(
    async (conversationId: string, choice: Partial<ModelChoice>) => {
      await mutate("session.configure", { conversationId, ...choice });
    },
    [mutate],
  );
  const stop = useCallback(
    async (conversationId: string, visibleRun?: string) => {
      if (visibleRun !== undefined) {
        const owner = current.current.pairing;
        const valid = () => mounted.current && !!owner && current.current.isCurrent(owner) &&
          watchingRef.current === conversationId && runIds.current.get(conversationId) === visibleRun;
        if (!visibleRun || !valid() || current.current.connected === false)
          throw new Error(tNow("workspace.workspaceProvider.turnChanged"));
        const mark = (stopping: boolean) => setRuns((previous) => {
          const run = previous[conversationId];
          return run?.id === visibleRun && run.stopping !== stopping
            ? withValue(previous, conversationId, { ...run, stopping }) : previous;
        });
        mark(true);
        try {
          await mutate("session.cancel", { conversationId, runId: visibleRun });
        } catch (reason) {
          mark(false);
          throw reason;
        }
        // Acceptance can precede cancellation. Only a current read or the
        // watch ending this run releases its pending Stop state.
        if (valid()) await read(conversationId, valid);
        return;
      }
      // The turn on screen, so a Stop that comes late can't end the next one.
      // Unknown for a session stopped from a list, or on an older computer:
      // that stops whichever turn is at work.
      let runId: string | null | undefined;
      if (watchingRef.current === conversationId) {
        const shown = hasNativeTranscript
          ? nativeLastUsers.current[conversationId]
          : lastUser(turnsRef.current[conversationId])?.id;
        const sent = pendingRef.current[conversationId];
        if (!hasNativeTranscript && runIds.current.has(conversationId)) {
          runId = runIds.current.get(conversationId);
          if (runId === null) return;
        } else if (shown || sent || (!hasNativeTranscript && turnsRef.current[conversationId]?.length)) {
          // The native view and cached pages don't carry a run ID. Bind
          // Stop to the last visible prompt or a just-sent local message.
          const latest = await command<Conversation>("conversation.read", {
            conversationId, ...(!hasNativeTranscript && { tail: TAIL }),
          });
          if (latest.runId === null) return;
          const last = lastUser(latest.turns);
          const onScreen = !!last && (last.id === shown ||
            (!!sent && last.text === lastUser([sent.turn])?.text));
          if (latest.runId && !onScreen)
            throw new Error(tNow("workspace.workspaceProvider.turnChanged"));
          runId = latest.runId;
        }
      }
      await mutate("session.cancel", { conversationId, ...(runId ? { runId } : {}) });
      if (!hasNativeTranscript) await read(conversationId);
    },
    [command, mutate, read],
  );
  const recoverUsage = useCallback(async (conversationId: string, state: UsageLimitState, automatic?: boolean) => {
    if (usagePending.current.has(conversationId)) return;
    usagePending.current.add(conversationId);
    try {
      await mutate(automatic === undefined ? "session.resumeUsage" : "session.resumeUsageAtReset", {
        conversationId, token: state.token, ...(automatic === undefined ? {} : { enabled: automatic }),
      });
    } finally {
      usagePending.current.delete(conversationId);
      // Refresh after errors too, so a stale card can be retried with current state.
      if (!hasNativeTranscript) void read(conversationId);
    }
  }, [mutate, read]);

  const answerQuestion = useCallback(
    async (conversationId: string, requestId: number, reply: QuestionReply) => {
      const shown = displayed.current.get(conversationId);
      const token = shown?.requestId === requestId ? shown.token : undefined;
      await mutate("session.answerQuestion", { conversationId, requestId, reply });
      // Only while it still shows: the desktop's clear may have come first.
      if (token === undefined || displayed.current.get(conversationId)?.token !== token) return;
      answered.current.set(conversationId, requestId);
      setQuestions((previous) =>
        previous[conversationId]?.requestId === requestId
          ? withoutKey(previous, conversationId)
          : previous,
      );
    },
    [mutate],
  );
  const decideApproval = useCallback(
    async (conversationId: string, instance: string, decision: ApprovalDecision) => {
      await mutate("session.decideApproval", { conversationId, instance, decision });
      decided.current.add(`${conversationId}\n${instance}`);
      setApprovals((previous) => {
        const left = previous[conversationId]?.filter((approval) => approval.instance !== instance);
        if (!left) return previous;
        return left.length ? withValue(previous, conversationId, left) : withoutKey(previous, conversationId);
      });
    },
    [mutate],
  );
  // Only holds a timed question; a lost one is simply asked again, by a touch.
  const keepQuestionOpen = useCallback(
    async (conversationId: string, requestId: number) => {
      await mutate("session.keepQuestionOpen", { conversationId, requestId }, false);
    },
    [mutate],
  );
  const renameSession = useCallback(
    async (session: SessionSummary, title: string) => {
      await mutate("session.rename", { conversationId: session.id, title });
      const listed = current.current.catalog.sessions.find((row) => row.id === session.id);
      setRenamed((previous) => {
        // Two quick renames can precede the next poll. Keep the original
        // baseline until the desktop reports the intermediate title.
        const prior = previous[session.id];
        const from = prior?.title === session.title && (!listed || listed.title === prior.from)
          ? prior.from : session.title;
        return { ...previous, [session.id]: { title, from } };
      });
      void refresh();
    },
    [mutate, refresh],
  );
  const editMono = useCallback(
    async (mono: Mono, change: MonoChange) => {
      const next: Partial<Record<MonoField, unknown>> = {};
      if (change.name !== undefined) next.name = change.name.trim();
      if (change.mascot !== undefined) next.mascot = change.mascot;
      if (change.color !== undefined) next.color = change.color;
      if (change.subsessions !== undefined) next.subsessions = change.subsessions;
      if (change.addProject || change.removeProject)
        next.projectIds = [
          ...mono.projectIds.filter((id) => id !== change.removeProject),
          ...(change.addProject && !mono.projectIds.includes(change.addProject) ? [change.addProject] : []),
        ];
      const fields = Object.keys(next) as MonoField[];
      const listed = current.current.catalog.monos.find((row) => row.id === mono.id);
      setMonoEdits((previous) => {
        const edits = { ...previous[mono.id] };
        for (const field of fields) {
          const prior = edits[field];
          const from = prior && listed && sameValue(listed[field], prior.from)
            ? prior.from : mono[field];
          edits[field] = { value: next[field], from };
        }
        return { ...previous, [mono.id]: edits };
      });
      try {
        await command("mono.update", { monoId: mono.id, ...change });
      } catch (reason) {
        // Undone, unless a later change has replaced it meanwhile.
        setMonoEdits((previous) => {
          const edits = { ...previous[mono.id] };
          for (const field of fields)
            if (sameValue(edits[field]?.value, next[field])) delete edits[field];
          return { ...previous, [mono.id]: edits };
        });
        throw reason;
      }
      void refresh();
    },
    [command, refresh],
  );
  const clearMono = useCallback(async (method: "mono.reset" | "mono.delete", monoId: string) => {
    await command(method, { monoId });
    clearConversation(monoConversationId(monoId));
  }, [command, clearConversation]);
  const removeSession = useCallback(
    async (method: "session.delete" | "session.archive", conversationId: string) => {
      setDeleted((previous) => new Set(previous).add(conversationId));
      try {
        await mutate(method, { conversationId });
        clearConversation(conversationId);
      } catch (reason) {
        setDeleted((previous) => {
          const next = new Set(previous);
          next.delete(conversationId);
          return next;
        });
        throw reason;
      }
      void refresh();
    },
    [mutate, refresh, clearConversation],
  );
  const deleteSession = useCallback(
    (conversationId: string) => removeSession("session.delete", conversationId),
    [removeSession],
  );
  const archiveSession = useCallback(
    (conversationId: string) => removeSession("session.archive", conversationId),
    [removeSession],
  );
  const listSessions = useCallback(
    (projectId: string, query: string, offset: number, filters?: SessionListFilters) =>
      command<SessionPage>("sessions.list", {
        projectId,
        query,
        offset,
        limit: SESSION_PAGE,
        ...filters,
      }),
    [command],
  );
  const { selection } = connectionState;
  const selectedProjectIds = useMemo(
    () => new Set(selection?.projectIds ?? []),
    [selection?.projectIds],
  );
  const selectedMonoIds = useMemo(
    () => new Set(MONOS_ENABLED ? (selection?.monoIds ?? []) : []),
    [selection?.monoIds],
  );
  const projects = useMemo(
    () => catalog.projects.filter((project) => selectedProjectIds.has(project.id)),
    [catalog.projects, selectedProjectIds],
  );
  const projectsSlice = useMemo<WorkspaceProjects>(
    () => ({ projects, allProjects: catalog.projects }),
    [projects, catalog.projects],
  );
  const monos = useMemo(
    () =>
      catalog.monos
        .filter((mono) => selectedMonoIds.has(mono.id))
        .map((mono) => {
          const edits = monoEdits[mono.id];
          if (!edits) return mono;
          const shown = { ...mono };
          for (const [field, edit] of Object.entries(edits) as [MonoField, { value: unknown; from: unknown }][])
            if (sameValue(mono[field], edit.from)) Object.assign(shown, { [field]: edit.value });
          return shown;
        }),
    [catalog.monos, selectedMonoIds, monoEdits],
  );
  const monosSlice = useMemo<WorkspaceMonos>(() => ({ monos }), [monos]);
  const selectedSessions = useMemo(
    () =>
      catalog.sessions.filter(
        (session) => includesSession(selectedProjectIds, selectedMonoIds, session),
      ),
    [catalog.sessions, selectedProjectIds, selectedMonoIds],
  );
  // The sessions the workspace already lists, read as a session is opened.
  const listedRef = useRef<ReadonlySet<string>>(new Set());
  useLayoutEffect(() => {
    listedRef.current = new Set(selectedSessions.map((session) => session.id));
  }, [selectedSessions]);
  // Only a session the workspace doesn't list yet (one paged in) changes it:
  // opening a listed one must not re-render every screen as it is pushed.
  const rememberSession = useCallback((session: SessionSummary) => {
    if (listedRef.current.has(session.id)) return;
    setRemembered((previous) => {
      const known = previous[session.id];
      return known && sameValue(known, session) ? previous : { ...previous, [session.id]: session };
    });
  }, []);
  const nativeTranscriptStatus = useCallback((id: string, status: NativeTranscriptStatus) => {
    nativeUserCounts.current[id] = status.userCount;
    nativeLastUsers.current[id] = status.lastUserId ?? null;
    if (status.ready === false && !status.error) return;
    const error = status.error && !startupCatalogError(starting.current, id, status.error)
      ? status.error : null;
    setErrors((previous) => error ? withValue(previous, id, error) : withoutKey(previous, id));
    if (status.ready === false) return;
    setBusy((previous) => withValue(previous, id, status.busy));
    showQuestion(id, status.question, status.questionGeneration);
    showUsageLimit(id, status.usageLimit);
    if (status.userCount > 0) starting.current.delete(id);
    if (!status.pendingId) {
      setPending((previous) => {
        const sent = previous[id];
        const confirmed = sent?.afterUserId
          ? !!status.lastUserId && status.lastUserId !== sent.afterUserId
          : !!sent && status.userCount > sent.userCount;
        return confirmed ? withoutKey(previous, id) : previous;
      });
    }
  }, [showQuestion, showUsageLimit]);
  const edited = useCallback(
    (session: SessionSummary) => {
      if (deleted.has(session.id)) return null;
      const rename = renamed[session.id];
      return rename && rename.from === session.title ? { ...session, title: rename.title } : session;
    },
    [deleted, renamed],
  );
  const sessions = useMemo(() => {
    const known = new Set(selectedSessions.map((session) => session.id));
    return [
      ...selectedSessions,
      ...Object.values(remembered).filter((session) =>
        !known.has(session.id) && includesSession(selectedProjectIds, selectedMonoIds, session),
      ),
    ].flatMap((session) => edited(session) ?? []);
  }, [selectedSessions, remembered, edited, selectedProjectIds, selectedMonoIds]);
  const sessionsSlice = useMemo<WorkspaceSessions>(
    () => ({ sessions, edited }),
    [sessions, edited],
  );
  const actions = useMemo<WorkspaceActions>(
    () => ({
      watch,
      clearMono,
      startSession,
      sendMessage,
      stop,
      answerQuestion,
      decideApproval,
      keepQuestionOpen,
      recoverUsage,
      listSessions,
      rememberSession,
      loadOlder,
      listModels,
      configureSession,
      renameSession,
      editMono,
      deleteSession,
      archiveSession,
      nativeTranscriptStatus,
    }),
    [
      watch,
      clearMono,
      startSession,
      sendMessage,
      stop,
      answerQuestion,
      decideApproval,
      keepQuestionOpen,
      recoverUsage,
      listSessions,
      rememberSession,
      loadOlder,
      listModels,
      configureSession,
      renameSession,
      editMono,
      deleteSession,
      archiveSession,
      nativeTranscriptStatus,
    ],
  );
  const live = useMemo<Live>(
    () => ({ messages, turns, pending, history, windowOlder, retainWindow }),
    [messages, turns, pending, history, windowOlder, retainWindow],
  );
  const status = useMemo<Status>(
    () => ({ busy, runs, errors, questions, approvals, usageLimits, sync, retry }),
    [busy, runs, errors, questions, approvals, usageLimits, sync, retry],
  );
  return (
    <WorkspaceActionsContext value={actions}>
      <WorkspaceProjectsContext value={projectsSlice}>
        <WorkspaceMonosContext value={monosSlice}>
          <WorkspaceSessionsContext value={sessionsSlice}>
            <StatusContext value={status}>
              <ComposerDraftContext value={drafts}>
                <LiveContext value={live}>{children}</LiveContext>
              </ComposerDraftContext>
            </StatusContext>
          </WorkspaceSessionsContext>
        </WorkspaceMonosContext>
      </WorkspaceProjectsContext>
    </WorkspaceActionsContext>
  );
}
export function useWorkspaceActions() {
  const actions = use(WorkspaceActionsContext);
  if (!actions)
    throw new Error("useWorkspaceActions must be used inside WorkspaceProvider");
  return actions;
}
export function useWorkspaceProjects() {
  const projects = use(WorkspaceProjectsContext);
  if (!projects)
    throw new Error("useWorkspaceProjects must be used inside WorkspaceProvider");
  return projects;
}
export function useWorkspaceMonos() {
  const monos = use(WorkspaceMonosContext);
  if (!monos)
    throw new Error("useWorkspaceMonos must be used inside WorkspaceProvider");
  return monos;
}
export function useWorkspaceSessions() {
  const sessions = use(WorkspaceSessionsContext);
  if (!sessions)
    throw new Error("useWorkspaceSessions must be used inside WorkspaceProvider");
  return sessions;
}
export function useWorkspace(): Workspace {
  const actions = use(WorkspaceActionsContext);
  const projects = use(WorkspaceProjectsContext);
  const monos = use(WorkspaceMonosContext);
  const sessions = use(WorkspaceSessionsContext);
  if (!actions || !projects || !monos || !sessions)
    throw new Error("useWorkspace must be used inside WorkspaceProvider");
  return useMemo(
    () => ({ ...projects, ...monos, ...sessions, ...actions }),
    [projects, monos, sessions, actions],
  );
}
/** The open conversations as they stream in. Re-renders with every frame. */
function useLive() {
  const live = use(LiveContext);
  if (!live) throw new Error("useLive must be used inside WorkspaceProvider");
  return live;
}
/**
 * Watches a conversation while mounted, and says whether it works and why it
 * could not be read. Re-renders only when those change, not as turns stream
 * in: read the turns with useConversationTurns, in the transcript itself.
 * The watch opens only once `watching`, say once a pushed screen is moving.
 */
export function useConversation(id: string | null, watching = true) {
  const { watch } = useWorkspaceActions();
  const status = use(StatusContext);
  if (!status) throw new Error("useConversation must be used inside WorkspaceProvider");
  useEffect(() => {
    if (watching && id) return watch(id);
  }, [id, watch, watching]);
  const sync = !id || hasNativeTranscript ? "current" : status.sync?.id === id ? status.sync.state : "checking";
  return {
    sync,
    retry: status.retry,
    busy: id ? !!status.busy[id] : false,
    run: id && watching && sync === "current" && status.busy[id] ? status.runs[id] : undefined,
    error: id ? (status.errors[id] ?? null) : null,
    question: id ? (status.questions[id] ?? null) : null,
    approvals: id ? (status.approvals[id] ?? NO_APPROVALS) : NO_APPROVALS,
    usageLimit: id ? (status.usageLimits[id] ?? null) : null,
  };
}
/** A conversation's turns as they stream in. Re-renders with every frame. */
export function useConversationTurns(id: string | null) {
  const { loadOlder } = useWorkspaceActions();
  const { messages, turns, pending, history, windowOlder, retainWindow } = useLive();
  useEffect(() => id ? retainWindow(id) : undefined, [id, retainWindow]);
  const current = id ? turns[id] : undefined;
  const earlier = id ? history[id] : undefined;
  const sent = id ? pending[id] : undefined;
  // Stable while nothing changes, so the list's rows keep their identity.
  const merged = useMemo(
    () => withPending(withHistory(earlier?.turns, current ?? []), sent),
    [earlier, current, sent],
  );
  const hasOlder = id ? (earlier ? earlier.older : windowOlder[id] ?? false) : false;
  return {
    messages: id ? (messages[id] ?? []) : [],
    turns: id ? merged : [],
    hasOlder,
    loadOlder: useCallback(
      () => (id && hasOlder !== "cached" ? loadOlder(id) : Promise.resolve()),
      [id, hasOlder, loadOlder],
    ),
  };
}
/** Local sends only. Streamed turns are owned by the native view. */
export function useNativeTranscript(id: string) {
  const { pending } = useLive();
  const { nativeTranscriptStatus } = useWorkspaceActions();
  return {
    pending: pending[id] ?? null,
    onStatus: useCallback((status: NativeTranscriptStatus) => nativeTranscriptStatus(id, status), [id, nativeTranscriptStatus]),
  };
}
export function monoConversationId(monoId: string) {
  return "mono:" + monoId;
}

function countUserItems(turns: Turn[] | undefined) {
  let count = 0;
  for (const turn of turns ?? []) {
    for (const item of turn.items) if (item.type === "user") count++;
  }
  return count;
}

/** The latest user message, named as the native transcript's status names it. */
function lastUser(turns: Turn[] | undefined): { id: string; text?: string } | null {
  for (const turn of (turns ?? []).toReversed()) {
    const item = turn.items.findLast((entry) => entry.type === "user");
    if (item) return { id: `${turn.id}/${item.id}`, text: item.text };
  }
  return null;
}

/** Paged-in history ahead of the watched turns, without any turn twice. */
function withHistory(earlier: Turn[] | undefined, turns: Turn[]): Turn[] {
  if (!earlier?.length) return turns;
  const watched = new Set(turns.map((turn) => turn.id));
  return [...earlier.filter((turn) => !watched.has(turn.id)), ...turns];
}

function confirmsSend(turns: Turn[], send: PendingSend) {
  if (!send.afterUserId) return countUserItems(turns) > send.userCount;
  const latest = lastUser(turns);
  return !!latest && latest.id !== send.afterUserId && latest.text === lastUser([send.turn])?.text;
}

function withPending(turns: Turn[], send: PendingSend | undefined): Turn[] {
  return send && !confirmsSend(turns, send) ? [...turns, send.turn] : turns;
}

function withoutConfirmedPending(
  pending: Record<string, PendingSend>,
  id: string,
  turns: Turn[],
): Record<string, PendingSend> {
  const sent = pending[id];
  return sent && confirmsSend(turns, sent) ? withoutKey(pending, id) : pending;
}

function startupCatalogError(starting: Map<string, number>, id: string, message: string) {
  return (starting.get(id) ?? 0) > Date.now() &&
    message === "This workspace item is no longer available";
}

/** The record with `key` set, or the same record when it already was. */
/** The message as shown until the desktop's transcript has it. */
function userItem(id: string, text: string, at: number, attachments: Attachment[]): TurnItem {
  return {
    type: "user",
    id,
    text,
    at,
    ...(attachments.length ? { attachments: attachments.length } : {}),
  };
}

function withValue<T>(record: Record<string, T>, key: string, value: T): Record<string, T> {
  return record[key] === value ? record : { ...record, [key]: value };
}

function withoutKey<T>(record: Record<string, T>, key: string): Record<string, T> {
  if (!(key in record)) return record;
  const { [key]: _, ...rest } = record;
  return rest;
}

/**
 * The poll sends the whole transcript every second. Keeping the turns that did
 * not change lets memoized rows skip re-rendering their markdown.
 */
function keepUnchanged(previous: Turn[] | undefined, next: Turn[]): Turn[] {
  if (!previous) return next;
  const known = new Map(previous.map((turn) => [turn.id, turn]));
  const merged = next.map((turn) => {
    const before = known.get(turn.id);
    return before && JSON.stringify(before) === JSON.stringify(turn) ? before : turn;
  });
  return merged.length === previous.length && merged.every((turn, i) => turn === previous[i])
    ? previous
    : merged;
}

/** Plain turns for a desktop that only sends messages. */
function turnsFromMessages(messages: Message[]): Turn[] {
  const turns: Turn[] = [];
  for (const message of messages) {
    const item =
      message.role === "user"
        ? { type: "user" as const, id: message.id, text: message.text }
        : { type: "text" as const, id: message.id, text: message.text };
    const current = turns.at(-1);
    if (!current || message.role === "user") turns.push({ id: message.id, items: [item] });
    else current.items.push(item);
  }
  return turns;
}

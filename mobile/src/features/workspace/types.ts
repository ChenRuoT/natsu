// Trimmed-down versions of the desktop shapes (RecentProject, Mono, SessionSummary).
// These will be filled from the paired desktop once sync exists.

import type { MascotStatus } from "@/features/mascots/PixelMascot";

// The desktop's HarnessId (src/features/sessions/model/session.ts).
export type Harness =
  | "claude"
  | "codex"
  | "cursor"
  | "grok"
  | "opencode"
  | "pi"
  | "omp"
  | "fx"
  | "hermes"
  | "antigravity"
  | "devin"
  | "dsh";

export type Project = {
  id: string;
  name: string;
  path: string;
  machine: string;
  branch: string;
  /** Group color, as on the desktop rail. */
  color: string;
  /** Explicit mascot pick; otherwise hashed from the path. */
  mascot?: string;
  /** Uncommitted changes in the working tree. */
  changes?: ChangedFile[];
  additions: number;
  deletions: number;
  busy?: boolean;
  /** All visible project sessions with an unread reply. Absent on legacy peers. */
  unreadSessions?: number;
  defaultHarness?: Harness;
  defaultModel?: string;
  /** The default model as the desktop names it. */
  defaultModelName?: string;
  /** The permission mode a new desktop tab would start with. */
  defaultRuntimeMode?: RuntimeMode;
};

// Trimmed from the desktop's GitChangedFile (src/platform/tauri/fs.ts) and
// UnifiedLine (src/features/source-control/model/unifiedDiff.ts).
export type ChangeStatus = "modified" | "added" | "deleted" | "untracked";

export type DiffLine = {
  kind: "add" | "del" | "context" | "hunk";
  text: string;
  oldNumber: number | null;
  newNumber: number | null;
  /** Its syntax colours as runs of [text, index into the file's palette]. */
  runs?: [string, number][];
};

export type ChangedFile = {
  /** Path relative to the project root. */
  relative: string;
  status: ChangeStatus;
  additions: number;
  deletions: number;
  /** Whether some or all of it is staged, and whether some is not; absent from an older desktop. */
  staged?: boolean;
  unstaged?: boolean;
  /** Whether a diff can be opened for this file; absent from an older desktop. */
  hasDiff?: boolean;
  /** Unified diff, hunk headers included. Omitted by lightweight project.changes responses. */
  lines?: DiffLine[];
  /** The colours its lines' runs index, when the desktop could highlight it. */
  palette?: string[];
};

export type FileDiffResponse = {
  relative?: string;
  status?: ChangeStatus;
  lines: DiffLine[];
  palette?: string[];
  binary?: boolean;
  tooLarge?: boolean;
};

/** An entry in one of a project's folders, as the Files page lists it. */
export type FileEntry = { name: string; isDir: boolean; ignored: boolean };

/**
 * A file as the desktop sends it for reading. With `highlighted`, each line
 * comes as runs of [text, index into `palette`] in the desktop's syntax colours.
 */
export type FileContents = {
  /** Where the desktop found the file, relative to the root; unset from an
   *  older desktop. */
  path?: string;
  text: string;
  truncated: boolean;
  highlighted?: { palette: string[]; lines: [string, number][][] };
  /** For a file too large to highlight at once: the desktop's background
   *  highlight, whose colours come in a chunk at a time. */
  highlightJob?: string;
};

/** One of a project's other working copies, named by its branch. */
export type Worktree = { path: string; name: string };

export type Mono = {
  id: string;
  name: string;
  mascot: string;
  color: string;
  projectIds: string[];
  unread: number;
  status: MascotStatus;
  waiting?: "approval" | "question";
  /** Latest line in the mono's conversation, for its drawer row. */
  lastMessage: string;
  lastActiveAt: number;
  harness?: Harness;
  model?: string;
  /** What sessions it starts run on when it names no model; unset parts
   *  are its own. Missing on desktops that predate it. */
  subsessions?: MonoSubsessions | null;
};

export type MonoSubsessions = {
  harness?: Harness;
  model?: string;
  effort?: string;
};

// The desktop's RuntimeMode (src/features/sessions/model/session.ts).
export type RuntimeMode = "supervised" | "auto-accept-edits" | "auto" | "full-access";

/** Host revisions advance per session. GPUI sends a matching wall clock
 * from its summary instead. Peers before the compact read support send neither. */
export type ConversationProgress = { revision?: number; updatedAt?: number };

/** Optional current behavior for a message submitted while this turn runs. */
export type FollowUp = "wait" | "queue" | "steer" | "switch";

export type SessionSummary = {
  id: string;
  projectId: string;
  monoId?: string;
  title: string;
  harness: Harness;
  model: string;
  /** The model as the desktop names it, e.g. "Opus 4.1" for "claude:opus". */
  modelName?: string;
  branch: string;
  /** The worktree it works in, when not the project's checkout; absent from an older desktop. */
  worktreePath?: string;
  /** Its permission mode, as the desktop's access picker sets it. */
  runtimeMode?: RuntimeMode;
  updatedAt: number;
  revision?: number;
  /** The owning computer confirms a read of this exact settled reply. */
  unreadReplyId?: string | null;
  busy?: boolean;
  /** What it waits on the user for; absent from an older desktop. */
  waiting?: "approval" | "question";
};

// The desktop's UserQuestionPrompt (src/features/sessions/model/userQuestion.ts):
// what an agent asks the user, answered from the composer's question card.
export type QuestionOption = { id: string; label: string; description?: string };
export type Question = {
  id: string;
  header?: string;
  prompt: string;
  multiSelect: boolean;
  allowCustom: boolean;
  options: QuestionOption[];
};
export type QuestionPrompt = {
  requestId: number;
  title?: string;
  questions: Question[];
  /** When the agent carries on without an answer, if it would. */
  autoResolveAt?: number;
};
export type QuestionReply =
  | { kind: "answered"; answers: Record<string, string[]>; custom?: Record<string, string> }
  | { kind: "skipped" };

/** One request an agent waits to be allowed, as its computer describes it. */
export type ApprovalPrompt = {
  /** Names this request of this turn; a later turn never reuses it. */
  instance: string;
  title: string;
  /** The full command, or the file and its change. */
  detail: string;
  /** False when the detail was cut, or the provider gave none. */
  complete: boolean;
  /** False when this request can't be allowed just once. */
  allowOnce: boolean;
};
export type ApprovalDecision = "allow" | "deny";

/** Phone-local identity for one showing, even when the desktop reuses an ID. */
export type DisplayedQuestionPrompt = QuestionPrompt & { displayId: number };

export type Message = {
  id: string;
  role: "user" | "assistant";
  text: string;
};

// The desktop's MobileTurn (src/features/mobile/model/mobileTranscript.ts): a
// transcript the desktop has already grouped and folded as AgentTranscript does.
export type WorkKind = "research" | "edit" | "run" | "agent" | "other" | "think" | "note";

export type ToolIssue = "failed" | "cancelled" | "rejected";
export type WorkStep = { id: string; label: string; failed?: boolean; issue?: ToolIssue };

export type WorkPhase = {
  id: string;
  kind: WorkKind;
  title: string;
  steps: WorkStep[];
  issues?: ToolIssue[];
  omittedSteps?: number;
};

/** What an opened fold holds, in order: the agent's notes between its work. */
export type FoldEntry =
  | { type: "prose"; id: string; text: string }
  | ({ type: "phase" } & WorkPhase);

export type TurnItem =
  | {
      type: "user";
      id: string;
      text: string;
      at?: number;
      reaction?: string;
      emojiOnly?: boolean;
      attachments?: number;
      compact?: boolean;
    }
  | { type: "text"; id: string; text: string; streaming?: boolean; replyId?: string }
  | {
      type: "header";
      id: string;
      live: boolean;
      label?: string;
      waiting?: string;
      startedAt?: number;
      durationMs?: number;
      model?: string;
      harness?: Harness;
      entries: FoldEntry[];
    }
  | { type: "work"; id: string; live: boolean; phases: WorkPhase[] }
  | { type: "notice"; id: string; text: string; error?: boolean }
  /** Sessions a Mono started, as cards under the reply after the launch. */
  | { type: "sessions"; id: string; sessions: LaunchedSession[] }
  /** A Mono's suggested replies; `chosen` is the reply sent after them. */
  | { type: "choices"; id: string; options: string[]; chosen?: string }
  /** A document a Mono wrote, opened in the reader. */
  | { type: "document"; id: string; documentId: string; title: string; kind: string };

// The desktop's LaunchedSessionState (src/features/monos/model/monoSpawnedSessions.ts).
export type LaunchedSessionState = "working" | "input" | "draft" | "failed" | "stopped" | "done";

/** A session a Mono started, as its card in the Mono's chat. */
export type LaunchedSession = {
  id: string;
  projectId: string;
  /** The project's name, for the card's pill. */
  project: string;
  title: string;
  harness: Harness;
  state: LaunchedSessionState;
};

export type Turn = {
  id: string;
  stampAt?: number;
  items: TurnItem[];
  completedAt?: number;
  footer?: boolean;
  /** What the footer's copy button copies: the turn's replies, as on desktop. */
  copyText?: string;
  /** Token accounting for the footer's metrics button; Monos leave it out. */
  metrics?: TurnMetrics;
  durationMs?: number;
};

// The desktop's TurnMetrics (src/features/sessions/model/session.ts).
export type TurnMetrics = {
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  cacheWriteTokens?: number;
  cacheHitPercent?: number;
  /** From sending the prompt to the model's first output, in ms. */
  firstTokenMs?: number;
  /** The output tokens whose writing could be timed, and the ms it took. */
  timedOutputTokens?: number;
  timedOutputMs?: number;
};

/** Desktop-owned usage recovery state; mobile only renders these capabilities. */
export type UsageLimitState = {
  token: string;
  resetsAt?: number | null;
  resumeAtReset: boolean;
  canResume: boolean;
  canAutoResume: boolean;
  resetLabel: string;
  limitation: string;
};

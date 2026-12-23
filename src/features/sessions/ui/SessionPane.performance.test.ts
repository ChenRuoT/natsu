// @vitest-environment happy-dom
import {
  act,
  createElement,
  memo,
  type ComponentType,
} from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Block, Session } from "../model/session";
import * as promptOutlineModel from "../model/promptOutline";
import * as transcriptFindModel from "../model/transcriptFind";
import { SessionPane, type SessionPaneProps } from "./SessionPane";

const probes = vi.hoisted(() => ({
  composerRenders: 0,
  promptOutlineRenders: 0,
  transcriptFindRenders: 0,
  markdownRenders: [] as string[],
  emptyRuns: [] as never[],
  mono: null as null | {
    id: string;
    sessionId: string;
    name: string;
    mascot: "cat";
    color: string;
    projects: string[];
  },
}));

function instrumentMemoAware<P extends object>(
  Component: ComponentType<P>,
  onRender: () => void,
): ComponentType<P> {
  const maybeMemo = Component as unknown as {
    $$typeof?: symbol;
    type?: ComponentType<P>;
    compare?: ((prev: P, next: P) => boolean) | null;
  };
  if (maybeMemo.$$typeof === Symbol.for("react.memo") && maybeMemo.type) {
    const Inner = maybeMemo.type;
    const InstrumentedInner = (props: P) => {
      onRender();
      return createElement(Inner, props);
    };
    return memo(
      InstrumentedInner,
      maybeMemo.compare ?? undefined,
    ) as unknown as ComponentType<P>;
  }
  return (props: P) => {
    onRender();
    return createElement(Component, props);
  };
}

vi.mock("./Composer", async (original) => {
  const actual = await original<typeof import("./Composer")>();
  return {
    ...actual,
    Composer: instrumentMemoAware(actual.Composer, () => {
      probes.composerRenders += 1;
    }),
  };
});

vi.mock("./PromptOutline", async (original) => {
  const actual = await original<typeof import("./PromptOutline")>();
  return {
    ...actual,
    PromptOutline: instrumentMemoAware(actual.PromptOutline, () => {
      probes.promptOutlineRenders += 1;
    }),
  };
});

vi.mock("./TranscriptFind", async (original) => {
  const actual = await original<typeof import("./TranscriptFind")>();
  return {
    ...actual,
    TranscriptFind: instrumentMemoAware(actual.TranscriptFind, () => {
      probes.transcriptFindRenders += 1;
    }),
  };
});

vi.mock("./AgentMarkdown", () => ({
  AgentMarkdown: ({ text }: { text: string }) => {
    probes.markdownRenders.push(text);
    return createElement("div", null, text);
  },
}));

vi.mock("../model/promptOutline", async (original) => {
  const actual = await original<typeof promptOutlineModel>();
  return {
    ...actual,
    promptBlocks: vi.fn(actual.promptBlocks),
  };
});

vi.mock("../model/transcriptFind", async (original) => {
  const actual = await original<typeof transcriptFindModel>();
  return {
    ...actual,
    findTranscriptBlocks: vi.fn(actual.findTranscriptBlocks),
  };
});

vi.mock("../hooks/useTranscriptLayout", () => ({
  useTranscriptLayout: () => "full",
}));

vi.mock("../hooks/useTranscriptAnchor", () => ({
  useTranscriptAnchor: () => false,
}));

vi.mock("../hooks/useFileDrop", () => ({
  useFileDrop: () => false,
}));

vi.mock("../../orchestration/model/orchestration", async (original) => ({
  ...(await original<
    typeof import("../../orchestration/model/orchestration")
  >()),
  orchestrator: {
    subscribe: () => () => {},
    snapshot: () => probes.emptyRuns,
    hydrate: async () => {},
  },
}));

vi.mock("../../swarm/model/engine", async (original) => ({
  ...(await original<typeof import("../../swarm/model/engine")>()),
  swarm: {
    subscribe: () => () => {},
    snapshot: () => probes.emptyRuns,
    hydrate: async () => {},
  },
}));

vi.mock("../../monos/model/mono", async (original) => ({
  ...(await original<typeof import("../../monos/model/mono")>()),
  monoForSession: () => probes.mono,
}));

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal(
    "requestAnimationFrame",
    vi.fn(() => 1),
  );
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  localStorage.clear();
  probes.composerRenders = 0;
  probes.promptOutlineRenders = 0;
  probes.transcriptFindRenders = 0;
  probes.markdownRenders = [];
  probes.mono = null;
  vi.mocked(promptOutlineModel.promptBlocks).mockClear();
  vi.mocked(transcriptFindModel.findTranscriptBlocks).mockClear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const noop = () => {};
const stableRecents: SessionPaneProps["recents"] = [];
const stableModelSettings: Record<string, string> = {};
const stableCompactContext = () => false;

function makeSession(overrides: Partial<Session> = {}): Session {
  return {
    id: "session-perf",
    title: "Performance Session",
    cwd: "/repo",
    harness: "codex",
    model: "gpt-5",
    modelSettings: stableModelSettings,
    runtimeMode: "supervised",
    busy: true,
    blocks: [
      { id: "u-1", role: "user", text: "First prompt" },
      { id: "a-1", role: "assistant", text: "Settled answer 1" },
      { id: "u-2", role: "user", text: "Second prompt" },
      {
        id: "a-2",
        role: "assistant",
        text: "Streaming chunk 0",
        streaming: true,
      },
    ],
    ...overrides,
  };
}

function makeProps(session: Session): SessionPaneProps {
  return {
    session,
    visible: true,
    focused: true,
    inSplit: false,
    composerFocused: false,
    recents: stableRecents,
    onFocus: noop,
    onClose: noop,
    onCwdChange: noop,
    onBranchChange: noop,
    onWorkspaceModeChange: noop,
    onWorktreeBaseChange: noop,
    onModelChange: noop,
    onModelSettingsChange: noop,
    onRuntimeModeChange: noop,
    onSubmit: noop,
    onSaveDraft: noop,
    onRemoveDraft: noop,
    onStop: noop,
    onCompactContext: stableCompactContext,
    onPlaceSessionInFolder: noop,
    onDeleteQueuedMessage: noop,
    onEditQueuedMessage: noop,
    onQueuedMessageEditingChange: noop,
    onSteerQueuedMessage: noop,
    onResumeQueue: noop,
    onUsageLimitResume: noop,
    onUsageLimitResumeAtReset: noop,
    onUsageLimitDismiss: noop,
    onApproval: noop,
    onQuestionReply: noop,
    onOpenFile: noop,
    onOpenDiff: noop,
    onOpenPlan: noop,
    onBuildPlan: noop,
    onNewTerminal: noop,
  };
}

function resetProbes() {
  probes.composerRenders = 0;
  probes.promptOutlineRenders = 0;
  probes.transcriptFindRenders = 0;
  probes.markdownRenders = [];
  vi.mocked(promptOutlineModel.promptBlocks).mockClear();
  vi.mocked(transcriptFindModel.findTranscriptBlocks).mockClear();
}

it("does not re-render Composer, PromptOutline, closed TranscriptFind, or settled TranscriptBlock on streaming deltas", () => {
  const initial = makeSession();
  act(() => root.render(createElement(SessionPane, makeProps(initial))));

  expect(probes.composerRenders).toBeGreaterThan(0);
  expect(probes.promptOutlineRenders).toBeGreaterThan(0);
  expect(probes.transcriptFindRenders).toBeGreaterThan(0);
  expect(probes.markdownRenders).toContain("Settled answer 1");

  resetProbes();

  // Simulate multiple 30 Hz streaming text deltas on the active assistant block.
  let current = initial;
  for (let delta = 1; delta <= 5; delta += 1) {
    const nextBlocks = current.blocks.slice();
    nextBlocks[nextBlocks.length - 1] = {
      ...nextBlocks[nextBlocks.length - 1],
      text: `Streaming chunk ${delta}`,
    };
    current = { ...current, blocks: nextBlocks };
    act(() => root.render(createElement(SessionPane, makeProps(current))));
  }

  expect(probes.composerRenders).toBe(0);
  expect(probes.promptOutlineRenders).toBe(0);
  expect(probes.transcriptFindRenders).toBe(0);
  expect(promptOutlineModel.promptBlocks).not.toHaveBeenCalled();
  expect(transcriptFindModel.findTranscriptBlocks).not.toHaveBeenCalled();
  expect(probes.markdownRenders).not.toContain("Settled answer 1");
  expect(probes.markdownRenders).toContain("Streaming chunk 5");

  // Adding a new user prompt updates PromptOutline.
  const withNewPrompt: Session = {
    ...current,
    blocks: [
      ...current.blocks,
      { id: "u-3", role: "user", text: "Third prompt" },
    ],
  };
  act(() => root.render(createElement(SessionPane, makeProps(withNewPrompt))));
  expect(probes.promptOutlineRenders).toBe(1);
  expect(promptOutlineModel.promptBlocks).toHaveBeenCalledTimes(1);
});

it("keeps settled TranscriptBlock memoized during streaming in Mono and draft sessions", () => {
  // 1. Draft session: onSendDraft and onRemoveDraft are passed to AgentTranscript.
  const draftBlock: Block = {
    id: "draft-1",
    role: "user",
    text: "Saved draft",
    draft: true,
  };
  const draftSession = makeSession({
    blocks: [
      { id: "u-1", role: "user", text: "First prompt" },
      { id: "a-1", role: "assistant", text: "Settled draft answer" },
      draftBlock,
      { id: "u-2", role: "user", text: "Second prompt" },
      {
        id: "a-2",
        role: "assistant",
        text: "Draft stream 0",
        streaming: true,
      },
    ],
  });
  act(() => root.render(createElement(SessionPane, makeProps(draftSession))));
  expect(probes.markdownRenders).toContain("Settled draft answer");

  resetProbes();

  const updatedDraftBlocks = draftSession.blocks.slice();
  updatedDraftBlocks[updatedDraftBlocks.length - 1] = {
    ...updatedDraftBlocks[updatedDraftBlocks.length - 1],
    text: "Draft stream 1",
  };
  act(() =>
    root.render(
      createElement(
        SessionPane,
        makeProps({ ...draftSession, blocks: updatedDraftBlocks }),
      ),
    ),
  );

  expect(probes.markdownRenders).not.toContain("Settled draft answer");
  expect(probes.markdownRenders).toContain("Draft stream 1");

  // 2. Mono session: onRetryMessage is passed to AgentTranscript.
  probes.mono = {
    id: "mono-1",
    sessionId: "session-perf",
    name: "Natsu",
    mascot: "cat",
    color: "#6ba",
    projects: [],
  };
  const monoSession = makeSession({
    busy: false,
    blocks: [
      { id: "u-1", role: "user", text: "First prompt" },
      { id: "a-1", role: "assistant", text: "Settled mono answer" },
      { id: "u-2", role: "user", text: "Second prompt" },
      { id: "a-2", role: "assistant", text: "Mono reply 0" },
    ],
  });
  act(() => root.render(createElement(SessionPane, makeProps(monoSession))));
  expect(probes.markdownRenders).toContain("Settled mono answer");

  resetProbes();

  const updatedMonoBlocks = monoSession.blocks.slice();
  updatedMonoBlocks[updatedMonoBlocks.length - 1] = {
    ...updatedMonoBlocks[updatedMonoBlocks.length - 1],
    text: "Mono reply 1",
  };
  act(() =>
    root.render(
      createElement(
        SessionPane,
        makeProps({ ...monoSession, blocks: updatedMonoBlocks }),
      ),
    ),
  );

  expect(probes.markdownRenders).not.toContain("Settled mono answer");
  expect(probes.markdownRenders).toContain("Mono reply 1");
});

it("re-renders Composer immediately when busy, queuedMessages, usageLimit, canSaveDraft, or draftBlock changes", () => {
  const initial = makeSession({ busy: true });
  act(() => root.render(createElement(SessionPane, makeProps(initial))));

  resetProbes();
  const idle = { ...initial, busy: false };
  act(() => root.render(createElement(SessionPane, makeProps(idle))));
  expect(probes.composerRenders).toBe(1);

  resetProbes();
  const queued = {
    ...idle,
    queuedMessages: [
      { id: "q-1", text: "Queued follow-up", attachments: [] },
    ],
  };
  act(() => root.render(createElement(SessionPane, makeProps(queued))));
  expect(probes.composerRenders).toBe(1);

  resetProbes();
  const limited = {
    ...queued,
    usageLimit: {
      provider: "codex" as const,
      message: "Limit reached",
      resetsAt: Date.now() + 60_000,
    },
  };
  act(() => root.render(createElement(SessionPane, makeProps(limited))));
  expect(probes.composerRenders).toBe(1);

  // Adding a draftBlock hides the docked Composer; removing it mounts Composer again.
  resetProbes();
  const withDraft = {
    ...limited,
    blocks: [
      ...limited.blocks,
      { id: "draft-2", role: "user" as const, text: "Draft", draft: true },
    ],
  };
  act(() => root.render(createElement(SessionPane, makeProps(withDraft))));
  expect(container.querySelector("[data-session-composer]")).toBeNull();

  resetProbes();
  act(() => root.render(createElement(SessionPane, makeProps(limited))));
  expect(container.querySelector("[data-session-composer]")).not.toBeNull();
  expect(probes.composerRenders).toBe(1);
});

it("updates TranscriptFind live search results when find is opened during streaming", () => {
  const initial = makeSession();
  act(() => root.render(createElement(SessionPane, makeProps(initial))));

  resetProbes();
  act(() =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        metaKey: true,
        bubbles: true,
      }),
    ),
  );
  const input = container.querySelector<HTMLInputElement>(
    '[role="search"] input',
  )!;
  expect(input).toBeTruthy();

  act(() => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "needle");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(container.textContent).toContain("No results");

  const nextBlocks = initial.blocks.slice();
  nextBlocks[nextBlocks.length - 1] = {
    ...nextBlocks[nextBlocks.length - 1],
    text: "Streaming delta with needle",
  };
  act(() =>
    root.render(
      createElement(SessionPane, makeProps({ ...initial, blocks: nextBlocks })),
    ),
  );

  expect(transcriptFindModel.findTranscriptBlocks).toHaveBeenCalled();
  expect(container.textContent).toContain("1 of 1");
});

it("skips TranscriptFind match scanning when find is open with a blank query", () => {
  const initial = makeSession();
  act(() => root.render(createElement(SessionPane, makeProps(initial))));

  act(() =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        metaKey: true,
        bubbles: true,
      }),
    ),
  );
  resetProbes();

  const nextBlocks = initial.blocks.slice();
  nextBlocks[nextBlocks.length - 1] = {
    ...nextBlocks[nextBlocks.length - 1],
    text: "Streaming delta while query is empty",
  };
  act(() =>
    root.render(
      createElement(SessionPane, makeProps({ ...initial, blocks: nextBlocks })),
    ),
  );

  expect(transcriptFindModel.findTranscriptBlocks).not.toHaveBeenCalled();
});

import {
  act,
  createContext,
  useContext,
  useRef,
  type ReactElement,
  type ReactNode,
} from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CodeView, type CodeRow, type HighlightRuns } from "@/features/files/CodeView";
import { FileScreen } from "@/features/files/FileScreen";
import type { FileContents } from "@/features/workspace/types";

type ListRole = "gutter" | "code" | "wrapped";

const CellContext = createContext<{ role: ListRole; index: number } | null>(null);

const mocks = vi.hoisted(() => ({
  command: vi.fn(),
  back: vi.fn(),
  scheme: "dark" as "light" | "dark",
  wrap: false,
  toggleWrap: vi.fn(),
  visibleIndices: [0, 1, 2, 3, 4, 5],
  listCaptures: {
    gutter: [] as Array<{
      data: unknown;
      extraData: unknown;
      getItemLayout: unknown;
      renderItem: unknown;
    }>,
    code: [] as Array<{
      data: unknown;
      extraData: unknown;
      getItemLayout: unknown;
      renderItem: unknown;
    }>,
    wrapped: [] as Array<{
      data: unknown;
      extraData: unknown;
      getItemLayout: unknown;
      renderItem: unknown;
    }>,
  },
  cellRenders: {
    gutter: new Map<number, number>(),
    code: new Map<number, number>(),
    wrapped: new Map<number, number>(),
  },
}));

function resetCaptures() {
  mocks.listCaptures.gutter.length = 0;
  mocks.listCaptures.code.length = 0;
  mocks.listCaptures.wrapped.length = 0;
  mocks.cellRenders.gutter.clear();
  mocks.cellRenders.code.clear();
  mocks.cellRenders.wrapped.clear();
}

const cellContextCache = new Map<string, { role: ListRole; index: number }>();
function getCellContextValue(role: ListRole, index: number) {
  const key = `${role}:${index}`;
  let entry = cellContextCache.get(key);
  if (!entry) {
    entry = { role, index };
    cellContextCache.set(key, entry);
  }
  return entry;
}

function recordCellRender(role: ListRole, index: number) {
  const map = mocks.cellRenders[role];
  map.set(index, (map.get(index) ?? 0) + 1);
}

function MockFlatList<T>({
  data,
  extraData,
  renderItem,
  getItemLayout,
  keyExtractor,
  showsVerticalScrollIndicator,
  ListFooterComponent,
}: {
  data: T[];
  extraData?: unknown;
  renderItem: (info: { item: T; index: number }) => ReactElement | null;
  getItemLayout?: (data: unknown, index: number) => { length: number; offset: number; index: number };
  keyExtractor?: (item: T, index: number) => string;
  showsVerticalScrollIndicator?: boolean;
  ListFooterComponent?: ReactElement | null;
}) {
  const role: ListRole =
    getItemLayout === undefined
      ? "wrapped"
      : showsVerticalScrollIndicator === false
        ? "gutter"
        : "code";
  mocks.listCaptures[role].push({ data, extraData, getItemLayout, renderItem });

  // Mirror React Native FlatList's memoized cell update gate: only re-run
  // renderItem when data, extraData, or renderItem changes.
  const prevRef = useRef<{
    data: T[];
    extraData: unknown;
    renderItem: unknown;
    nodes: ReactNode[];
  } | null>(null);

  const shouldRebuild =
    !prevRef.current ||
    prevRef.current.data !== data ||
    prevRef.current.extraData !== extraData ||
    prevRef.current.renderItem !== renderItem;

  const nodes = shouldRebuild
    ? mocks.visibleIndices
        .filter((index) => index < data.length)
        .map((index) => {
          const item = data[index];
          const key = keyExtractor ? keyExtractor(item, index) : String(index);
          return (
            <CellContext.Provider key={key} value={getCellContextValue(role, index)}>
              {renderItem({ item, index })}
            </CellContext.Provider>
          );
        })
    : prevRef.current!.nodes;

  prevRef.current = { data, extraData, renderItem, nodes };

  return (
    <div data-list={role}>
      {nodes}
      {ListFooterComponent}
    </div>
  );
}

vi.mock("expo-sqlite/kv-store", () => ({
  default: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({ command: mocks.command }),
  useConnectionActions: () => ({ command: mocks.command }),
}));
vi.mock("@/features/sessions/Markdown", () => ({
  Markdown: ({ text }: { text: string }) => <div data-markdown>{text}</div>,
}));
vi.mock("@/features/files/FileMissing", () => ({
  FileMissing: ({ message }: { message: string }) => <div data-missing>{message}</div>,
}));
vi.mock("@/features/files/codeScreen", () => ({
  CodeHeaderTitle: ({ name, children }: { name: string; children?: ReactNode }) => (
    <div>
      {name}
      {children}
    </div>
  ),
  HeaderBlur: () => null,
  HeaderButton: () => null,
  HeaderButtons: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useWrapPreference: () => [mocks.wrap, mocks.toggleWrap] as const,
}));
vi.mock("@/ui/ContentPane", () => ({
  useContentWidth: () => 390,
}));
vi.mock("expo-router", () => ({
  router: { back: mocks.back },
  Stack: { Screen: () => null },
}));
vi.mock("expo-router/react-navigation", () => ({
  useHeaderHeight: () => 56,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("react-native-gesture-handler", () => ({
  GestureHandlerRootView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    FlatList: MockFlatList,
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  },
  scrollTo: vi.fn(),
  useAnimatedRef: () => ({ current: null }),
  useAnimatedScrollHandler: () => () => {},
  useSharedValue: <T,>(initial: T) => {
    let value = initial;
    return {
      get: () => value,
      set: (next: T) => {
        value = next;
      },
    };
  },
}));
vi.mock("react-native", () => ({
  ActivityIndicator: () => <div data-loading="true" />,
  FlatList: MockFlatList,
  Platform: {
    OS: "ios",
    select: <T,>(options: { ios?: T; default?: T }) => options.ios ?? options.default,
  },
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  StyleSheet: { create: (styles: unknown) => styles },
  Text: ({ children, style }: { children?: ReactNode; style?: unknown }) => {
    const color =
      style && typeof style === "object" && !Array.isArray(style) && "color" in style
        ? String((style as { color?: string }).color ?? "")
        : undefined;
    return <span data-color={color}>{children}</span>;
  },
  View: ({ children }: { children?: ReactNode }) => {
    const cell = useContext(CellContext);
    if (cell) {
      // Only count the top-level cell container render by resetting nested Views.
      recordCellRender(cell.role, cell.index);
      return (
        <CellContext.Provider value={null}>
          <div data-cell={`${cell.role}-${cell.index}`}>{children}</div>
        </CellContext.Provider>
      );
    }
    return <div>{children}</div>;
  },
  useColorScheme: () => mocks.scheme,
}));

describe("FileScreen & CodeView decoupled incremental highlighting", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.command.mockReset();
    mocks.scheme = "dark";
    mocks.wrap = false;
    mocks.visibleIndices = [0, 1, 2, 3, 4, 5];
    resetCaptures();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("splits file text once, appends highlights in place without concat, keeps layout/gutter stable, and only re-renders newly highlighted visible cells", async () => {
    const linesText = [
      "const a = 1;",
      "const b = 2;",
      "const c = 3;",
      "const d = 4;",
      "const e = 5;",
      "const f = 6;",
      "const g = 7;",
      "const h = 8;",
    ];
    const fullText = linesText.join("\n");
    const palette = ["#f97583", "#79b8ff"];

    const makeRuns = (line: string): HighlightRuns => [
      ["const", 0],
      [line.slice(5), 1],
    ];

    const chunk1 = linesText.slice(0, 2).map(makeRuns);
    const chunk2 = linesText.slice(2, 4).map(makeRuns);
    const chunk3 = linesText.slice(4, 8).map(makeRuns);

    let pollCount = 0;
    mocks.command.mockImplementation(async (name: string, params: Record<string, unknown>) => {
      if (name === "project.file") {
        return {
          path: "src/large.ts",
          text: fullText,
          truncated: false,
          highlightJob: "job-1",
        } satisfies FileContents;
      }
      if (name === "project.fileHighlight") {
        pollCount += 1;
        if (pollCount === 1) {
          expect(params.from).toBe(0);
          return { palette, lines: chunk1, done: false };
        }
        if (pollCount === 2) {
          expect(params.from).toBe(2);
          // Same palette values in a fresh array from JSON parsing.
          return { palette: [...palette], lines: chunk2, done: false };
        }
        expect(params.from).toBe(4);
        return { palette: [...palette], lines: chunk3, done: true };
      }
      throw new Error(`Unexpected command ${name}`);
    });

    const splitSpy = vi.spyOn(String.prototype, "split");
    const concatSpy = vi.spyOn(Array.prototype, "concat");
    const someSpy = vi.spyOn(Array.prototype, "some");
    const reduceSpy = vi.spyOn(Array.prototype, "reduce");

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<FileScreen projectId="proj-1" path="src/large.ts" />);
    });

    // After initial load + immediate first poll (chunk 1: lines 0..1 highlighted)
    expect(pollCount).toBe(1);
    const initialRowsRef = mocks.listCaptures.code[0]?.data;
    const initialLayoutRef = mocks.listCaptures.code[0]?.getItemLayout;
    expect(initialRowsRef).toBeDefined();
    expect(mocks.listCaptures.gutter.every((c) => c.extraData === undefined)).toBe(true);

    // GutterCell rendered once per visible row on mount.
    for (const idx of mocks.visibleIndices) {
      expect(mocks.cellRenders.gutter.get(idx)).toBe(1);
    }

    // Lines 0..1 got highlighted in chunk 1; lines 2..5 are still plain text.
    const line0 = host.querySelector('[data-cell="code-0"]');
    const line2 = host.querySelector('[data-cell="code-2"]');
    expect(line0?.querySelector('span[data-color="#f97583"]')?.textContent).toBe("const");
    expect(line2?.querySelector("span[data-color]")).toBeNull();

    const codeRendersAfterChunk1 = new Map(mocks.cellRenders.code);
    const someCallsAfterMount = someSpy.mock.calls.filter(([,]) => true).length;
    const reduceCallsAfterMount = reduceSpy.mock.calls.length;

    // Advance 250ms -> chunk 2 arrives (lines 2..3 highlighted)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(pollCount).toBe(2);

    // GutterCell must NOT re-render on highlight polls.
    for (const idx of mocks.visibleIndices) {
      expect(mocks.cellRenders.gutter.get(idx)).toBe(1);
    }
    // Already-highlighted lines (0, 1) and still-unhighlighted lines (4, 5) skip re-render!
    expect(mocks.cellRenders.code.get(0)).toBe(codeRendersAfterChunk1.get(0));
    expect(mocks.cellRenders.code.get(1)).toBe(codeRendersAfterChunk1.get(1));
    expect(mocks.cellRenders.code.get(4)).toBe(codeRendersAfterChunk1.get(4));
    expect(mocks.cellRenders.code.get(5)).toBe(codeRendersAfterChunk1.get(5));
    // Newly highlighted visible lines (2, 3) re-rendered once!
    expect(mocks.cellRenders.code.get(2)).toBe((codeRendersAfterChunk1.get(2) ?? 0) + 1);
    expect(mocks.cellRenders.code.get(3)).toBe((codeRendersAfterChunk1.get(3) ?? 0) + 1);
    expect(
      host.querySelector('[data-cell="code-2"] span[data-color="#f97583"]')?.textContent,
    ).toBe("const");

    const codeRendersAfterChunk2 = new Map(mocks.cellRenders.code);

    // Advance 250ms -> chunk 3 arrives (lines 4..7 highlighted, done: true)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(pollCount).toBe(3);

    // GutterCell STILL 1 render total (0 re-renders across all polls).
    for (const idx of mocks.visibleIndices) {
      expect(mocks.cellRenders.gutter.get(idx)).toBe(1);
    }
    // Lines 0..3 (already highlighted) skipped re-render; lines 4..5 re-rendered once.
    for (const idx of [0, 1, 2, 3]) {
      expect(mocks.cellRenders.code.get(idx)).toBe(codeRendersAfterChunk2.get(idx));
    }
    expect(mocks.cellRenders.code.get(4)).toBe((codeRendersAfterChunk2.get(4) ?? 0) + 1);
    expect(mocks.cellRenders.code.get(5)).toBe((codeRendersAfterChunk2.get(5) ?? 0) + 1);

    // rows and getItemLayout references remained identical across every poll.
    for (const capture of mocks.listCaptures.code) {
      expect(capture.data).toBe(initialRowsRef);
      expect(capture.getItemLayout).toBe(initialLayoutRef);
    }
    for (const capture of mocks.listCaptures.gutter) {
      expect(capture.data).toBe(initialRowsRef);
      expect(capture.getItemLayout).toBe(initialLayoutRef);
      expect(capture.extraData).toBeUndefined();
    }

    // file.text.split("\n") ran exactly once; concat was never called with chunk arrays.
    const newlineSplits = splitSpy.mock.calls.filter(([sep]) => (sep as unknown) === "\n");
    expect(newlineSplits).toHaveLength(1);
    const chunkConcats = concatSpy.mock.calls.filter(
      ([arg]) => arg === chunk1 || arg === chunk2 || arg === chunk3,
    );
    expect(chunkConcats).toHaveLength(0);
    // signs (rows.some) and codeWidth (rows.reduce) did not re-run on chunks 2 & 3.
    expect(reduceSpy.mock.calls.length).toBe(reduceCallsAfterMount);
    // Note: FileScreen palette check calls value.palette.some, NOT rows.some;
    // verify rows.some itself wasn't called again on chunks 2 & 3.
    expect(someSpy.mock.instances.filter((inst) => inst === initialRowsRef)).toHaveLength(1);
    expect(someCallsAfterMount).toBeGreaterThanOrEqual(1);

    await act(async () => {
      root.unmount();
    });
  });

  it("updates only newly highlighted WrappedLines in wrapped mode", async () => {
    mocks.wrap = true;
    const rows: CodeRow[] = [
      { number: 1, text: "line 1" },
      { number: 2, text: "line 2" },
      { number: 3, text: "line 3" },
      { number: 4, text: "line 4" },
    ];
    mocks.visibleIndices = [0, 1, 2, 3];
    const palette = ["#79b8ff"];
    const highlightLines: HighlightRuns[] = [];

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <CodeView
          rows={rows}
          palette={palette}
          highlightLines={highlightLines}
          highlightVersion={0}
          wrap
          resetKey="a.ts"
        />,
      );
    });
    expect(mocks.cellRenders.wrapped.get(0)).toBe(1);
    expect(mocks.cellRenders.wrapped.get(1)).toBe(1);
    expect(mocks.cellRenders.wrapped.get(2)).toBe(1);
    expect(mocks.cellRenders.wrapped.get(3)).toBe(1);

    // Chunk 1: highlight lines 0 and 1 in place.
    highlightLines.push([["line 1", 0]], [["line 2", 0]]);
    await act(async () => {
      root.render(
        <CodeView
          rows={rows}
          palette={palette}
          highlightLines={highlightLines}
          highlightVersion={1}
          wrap
          resetKey="a.ts"
        />,
      );
    });
    expect(mocks.cellRenders.wrapped.get(0)).toBe(2);
    expect(mocks.cellRenders.wrapped.get(1)).toBe(2);
    expect(mocks.cellRenders.wrapped.get(2)).toBe(1);
    expect(mocks.cellRenders.wrapped.get(3)).toBe(1);

    // Chunk 2: highlight lines 2 and 3 in place.
    highlightLines.push([["line 3", 0]], [["line 4", 0]]);
    await act(async () => {
      root.render(
        <CodeView
          rows={rows}
          palette={palette}
          highlightLines={highlightLines}
          highlightVersion={2}
          wrap
          resetKey="a.ts"
        />,
      );
    });
    expect(mocks.cellRenders.wrapped.get(0)).toBe(2);
    expect(mocks.cellRenders.wrapped.get(1)).toBe(2);
    expect(mocks.cellRenders.wrapped.get(2)).toBe(2);
    expect(mocks.cellRenders.wrapped.get(3)).toBe(2);

    await act(async () => {
      root.unmount();
    });
  });

  it("supports static highlighted files, light/dark GITHUB_LIGHT mapping, and DiffScreen row.runs", async () => {
    mocks.scheme = "light";
    const diffRows: CodeRow[] = [
      { number: null, text: "@@ -1,1 +1,1 @@", hunk: true },
      {
        number: 1,
        text: "const x = 1;",
        sign: "+",
        runs: [
          ["const", 0],
          [" x = 1;", 1],
        ],
      },
    ];
    mocks.visibleIndices = [0, 1];

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(
        <CodeView
          rows={diffRows}
          palette={["#f97583", "#79b8ff"]}
          wrap={false}
          resetKey="diff.ts"
        />,
      );
    });

    // In light mode, #f97583 -> #d73a49 and #79b8ff -> #005cc5.
    const code1 = host.querySelector('[data-cell="code-1"]');
    expect(code1?.querySelector('span[data-color="#d73a49"]')?.textContent).toBe("const");
    expect(code1?.querySelector('span[data-color="#005cc5"]')?.textContent).toBe(" x = 1;");

    // Switching to dark mode restores github-dark colors.
    mocks.scheme = "dark";
    await act(async () => {
      root.render(
        <CodeView
          rows={diffRows}
          palette={["#f97583", "#79b8ff"]}
          wrap={false}
          resetKey="diff.ts"
        />,
      );
    });
    expect(code1?.querySelector('span[data-color="#f97583"]')?.textContent).toBe("const");
    expect(code1?.querySelector('span[data-color="#79b8ff"]')?.textContent).toBe(" x = 1;");

    // Static highlighted FileScreen (<= 120 KB, no highlightJob).
    mocks.command.mockResolvedValueOnce({
      path: "src/small.ts",
      text: "let y = 2;",
      truncated: false,
      highlighted: {
        palette: ["#f97583"],
        lines: [[["let", 0], [" y = 2;", 0]]],
      },
    } satisfies FileContents);

    await act(async () => {
      root.render(<FileScreen projectId="proj-1" path="src/small.ts" />);
    });
    expect(
      host.querySelector('[data-cell="code-0"] span[data-color="#f97583"]')?.textContent,
    ).toBe("let");

    await act(async () => {
      root.unmount();
    });
  });

  it("clears accumulated highlights on file switch without crosstalk to the new file", async () => {
    mocks.visibleIndices = [0, 1];
    const fileA: FileContents = {
      path: "src/a.ts",
      text: "alpha\nbeta",
      truncated: false,
      highlightJob: "job-a",
    };
    const fileB: FileContents = {
      path: "src/b.ts",
      text: "gamma\ndelta",
      truncated: false,
      highlightJob: "job-b",
    };

    let resolveFileBHighlight!: (value: {
      palette: string[];
      lines: HighlightRuns[];
      done: boolean;
    }) => void;

    mocks.command.mockImplementation(async (name: string, params: Record<string, unknown>) => {
      if (name === "project.file") {
        return params.path === "src/a.ts" ? fileA : fileB;
      }
      if (name === "project.fileHighlight" && params.job === "job-a") {
        return {
          palette: ["#f97583"],
          lines: [[["alpha", 0]], [["beta", 0]]],
          done: false,
        };
      }
      if (name === "project.fileHighlight" && params.job === "job-b") {
        return new Promise((resolve) => {
          resolveFileBHighlight = resolve;
        });
      }
      throw new Error(`Unexpected command ${name}`);
    });

    const host = document.createElement("div");
    const root = createRoot(host);

    await act(async () => {
      root.render(<FileScreen projectId="proj-1" path="src/a.ts" />);
    });
    expect(
      host.querySelector('[data-cell="code-0"] span[data-color="#f97583"]')?.textContent,
    ).toBe("alpha");

    // Switch to file B while file B's highlight is still pending.
    await act(async () => {
      root.render(<FileScreen projectId="proj-1" path="src/b.ts" />);
    });

    // File B must render plain text ("gamma"), NEVER File A's "#f97583" / "alpha" runs!
    const cell0 = host.querySelector('[data-cell="code-0"]');
    expect(cell0?.textContent).toBe("gamma");
    expect(cell0?.querySelector("span[data-color]")).toBeNull();

    // Now File B's highlight arrives.
    await act(async () => {
      resolveFileBHighlight({
        palette: ["#85e89d"],
        lines: [[["gamma", 0]]],
        done: true,
      });
    });
    expect(
      host.querySelector('[data-cell="code-0"] span[data-color="#85e89d"]')?.textContent,
    ).toBe("gamma");

    await act(async () => {
      root.unmount();
    });
  });
});

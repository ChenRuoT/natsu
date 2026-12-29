import { describe, expect, it } from "vitest";

import {
  numberWords,
  parseInline,
  parseMarkdown,
  parseMarkdownIncremental,
  type IncrementalMarkdownState,
  type MarkdownBlock,
} from "@/features/sessions/markdownParser";
import { closeOpenMarkers } from "@/features/sessions/wordReveal";
import {
  formatWorkingDuration,
  hasTurnMetrics,
  turnMetricsSheet,
} from "@/features/sessions/transcriptFormat";

describe("reply markdown", () => {
  it("reads the blocks agents write", () => {
    const blocks = parseMarkdown(
      [
        "## Summary",
        "",
        "Fixed the **bug** in `app.ts`.",
        "",
        "- first",
        "- second",
        "",
        "1. one",
        "2. two",
        "",
        "```ts",
        "const a = 1;",
        "```",
        "",
        "> quoted",
        "",
        "| a | b |",
        "| - | - |",
        "| 1 | 2 |",
      ].join("\n"),
    );
    expect(blocks.map((block) => block.type)).toEqual([
      "heading",
      "paragraph",
      "list",
      "list",
      "code",
      "quote",
      "table",
    ]);
    expect(blocks[4]).toEqual({ type: "code", lang: "ts", text: "const a = 1;" });
    expect(blocks[3]).toMatchObject({ ordered: true, start: 1 });
    expect(blocks[6]).toMatchObject({ rows: { length: 2 } });
  });

  it("keeps an unclosed fence open while the reply streams", () => {
    expect(parseMarkdown("```\nlet x")).toEqual([{ type: "code", lang: "", text: "let x" }]);
  });

  it("reads emphasis without breaking snake_case or stray stars", () => {
    expect(parseInline("a **b** and *c* in snake_case_name")).toEqual([
      { type: "text", text: "a " },
      { type: "strong", children: [{ type: "text", text: "b" }] },
      { type: "text", text: " and " },
      { type: "em", children: [{ type: "text", text: "c" }] },
      { type: "text", text: " in snake_case_name" },
    ]);
    expect(parseInline("2 * 3 * 4")).toEqual([{ type: "text", text: "2 * 3 * 4" }]);
  });

  it("reads links, bare URLs and inline code", () => {
    expect(parseInline("see [docs](https://a.dev) or https://b.dev.")).toEqual([
      { type: "text", text: "see " },
      { type: "link", href: "https://a.dev", children: [{ type: "text", text: "docs" }] },
      { type: "text", text: " or " },
      { type: "link", href: "https://b.dev", children: [{ type: "text", text: "https://b.dev" }] },
      { type: "text", text: "." },
    ]);
    expect(parseInline("`a*b*c`")).toEqual([{ type: "code", text: "a*b*c" }]);
  });
});

describe("incremental streaming markdown", () => {
  function fullParse(source: string, streaming: boolean) {
    const blocks = parseMarkdown(streaming ? closeOpenMarkers(source) : source);
    const { count, ranges } = numberWords(blocks);
    return { blocks, count, ranges };
  }

  it("supports numberWords with a non-zero startOffset", () => {
    const first = parseMarkdown("One two");
    const second = parseMarkdown("Three **four**");
    const firstResult = numberWords(first);
    const secondResult = numberWords(second, firstResult.count);
    expect(firstResult).toEqual({ count: 2, ranges: [[0, 2]] });
    expect(secondResult).toEqual({ count: 4, ranges: [[2, 4]] });
    expect(second[0]).toEqual({
      type: "paragraph",
      inline: [
        { type: "text", text: "Three ", word: 2 },
        { type: "strong", children: [{ type: "text", text: "four", word: 3 }] },
      ],
    });
  });

  it("matches full parse at every streaming step and preserves committed block references", () => {
    const fullReply = [
      "## Summary",
      "",
      "Fixed the **bug** in `app.ts` and [docs](https://a.dev).",
      "",
      "---",
      "",
      "- first item",
      "  - nested child",
      "",
      "- second item across blank line",
      "",
      "1. ordered one",
      "2. ordered two",
      "",
      "> quoted line",
      "> second quoted line",
      "",
      "| col a | col b |",
      "| --- | --- |",
      "| val 1 | val 2 |",
      "| val 3 | val 4 |",
      "",
      "```ts",
      "const x = 1;",
      "const y = **notBold**;",
      "```",
      "",
      "Final paragraph with **bold** and `inline`.",
    ].join("\n");

    let state: IncrementalMarkdownState | null = null;
    const pinnedRefs = new Map<number, MarkdownBlock>();

    // Stream in small chunks (3 chars at a time) to exercise mid-token, mid-delimiter,
    // delayed list continuation, delayed table divider, and unclosed fence boundaries.
    for (let end = 1; end <= fullReply.length; end += 3) {
      const slice = fullReply.slice(0, end);
      state = parseMarkdownIncremental(state, slice, true);
      const expected = fullParse(slice, true);

      expect(state.blocks).toEqual(expected.blocks);
      expect(state.ranges).toEqual(expected.ranges);
      expect(state.count).toBe(expected.count);

      for (let i = 0; i < state.committedBlocks.length; i++) {
        expect(state.blocks[i]).toBe(state.committedBlocks[i]);
        const pinned = pinnedRefs.get(i);
        if (pinned) {
          expect(state.blocks[i]).toBe(pinned);
        } else {
          pinnedRefs.set(i, state.blocks[i]);
        }
      }
    }

    // Ensure most blocks were committed during streaming.
    expect(state!.committedBlocks.length).toBeGreaterThanOrEqual(7);

    // Transition streaming: true -> false reuses committed block references.
    const finalized = parseMarkdownIncremental(state, fullReply, false);
    const expectedFinal = fullParse(fullReply, false);
    expect(finalized.blocks).toEqual(expectedFinal.blocks);
    expect(finalized.ranges).toEqual(expectedFinal.ranges);
    expect(finalized.count).toBe(expectedFinal.count);
    for (let i = 0; i < state!.committedBlocks.length; i++) {
      expect(finalized.blocks[i]).toBe(pinnedRefs.get(i));
    }
  });

  it("handles CRLF line endings including chunks split between \\r and \\n", () => {
    const fullReply =
      "## Title\r\n\r\nFirst **para**\r\n\r\n- item one\r\n\r\n- item two\r\n\r\nDone.\r\n";
    let state: IncrementalMarkdownState | null = null;

    for (let end = 1; end <= fullReply.length; end += 1) {
      const slice = fullReply.slice(0, end);
      state = parseMarkdownIncremental(state, slice, true);
      const expected = fullParse(slice, true);
      expect(state.blocks).toEqual(expected.blocks);
      expect(state.ranges).toEqual(expected.ranges);
      expect(state.count).toBe(expected.count);
    }

    expect(state!.committedBlocks.length).toBeGreaterThanOrEqual(3);
  });

  it.each([
    ["para\n# heading\nmore", "para\ncontinued"],
    ["- a\n\ntext\nmore", "- a\n\n- b"],
    ["- a\n\ntext\nmore", "- a\n\n  nested"],
    ["> a\n\ntext\nmore", "> a\n"],
  ])("re-parses when the line after the committed blocks is rewritten: %j to %j", (first, next) => {
    const state = parseMarkdownIncremental(null, first, true);
    expect(state.committedBlocks).toHaveLength(1);
    for (const streaming of [true, false]) {
      const { blocks, count, ranges } = parseMarkdownIncremental(state, next, streaming);
      expect({ blocks, count, ranges }).toEqual(fullParse(next, streaming));
    }
  });

  it("ends equal to a full parse for generated replies, streamed and rewritten", () => {
    const pieces = [
      "- a", "- b `c", "  - in", "    deep", "1. x", "2) y", "> q", ">", "a | b", "| --- | --- |",
      "|--|--|", "```", "````", "~~~", "```ts", "# h", "## `h", "---", "***", "**bo", "ld** x",
      "`co", "de`", "[l](https://a.dev)", "[r][1]", "[1]: https://a.dev", "text", "  ", "\t", "",
    ];
    let seed = 7;
    const random = (limit: number) => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return Math.floor((seed / 2147483648) * limit);
    };
    const reply = () =>
      Array.from({ length: 1 + random(12) }, () => pieces[random(pieces.length)])
        .map((line) => line + ["\n", "\n", "\n\n", "\r\n"][random(4)])
        .join("");
    for (let round = 0; round < 1500; round++) {
      const source = reply();
      let state: IncrementalMarkdownState | null = null;
      for (let end = 0; end < source.length; end += 1 + random(6)) {
        const shown = source.slice(0, end);
        state = parseMarkdownIncremental(state, shown, true);
        const { blocks, count, ranges } = parseMarkdownIncremental(state, shown, false);
        expect({ blocks, count, ranges }, JSON.stringify(shown)).toEqual(fullParse(shown, false));
      }
      const next = source.slice(0, random(source.length)) + reply();
      for (const final of [source, next]) {
        const { blocks, count, ranges } = parseMarkdownIncremental(state, final, false);
        expect({ blocks, count, ranges }, JSON.stringify([source, final])).toEqual(
          fullParse(final, false),
        );
      }
    }
  });

  it("resets cleanly on non-monotonic updates and removes temporary markers when streaming ends", () => {
    const first = "## One\n\nBody paragraph\n\nTail line 1\nwith **open";
    let state = parseMarkdownIncremental(null, first, true);
    expect(state.committedBlocks.length).toBe(2);
    const committedHeading = state.blocks[0];
    const committedBody = state.blocks[1];

    // Streaming ends with unclosed bold marker still in tail: committed prefix is preserved
    // while tail is re-parsed without closeOpenMarkers.
    const ended = parseMarkdownIncremental(state, first, false);
    expect(ended.blocks[0]).toBe(committedHeading);
    expect(ended.blocks[1]).toBe(committedBody);
    expect(ended.blocks).toEqual(fullParse(first, false).blocks);

    // Truncation / message replacement discards stale cache and re-parses from scratch.
    const replaced = parseMarkdownIncremental(ended, "New message only", false);
    expect(replaced.committedBlocks).toEqual([]);
    expect(replaced.blocks).toEqual(fullParse("New message only", false).blocks);
    expect(replaced.ranges).toEqual([[0, 3]]);
    expect(replaced.count).toBe(3);

    // Identical input returns cached state reference.
    expect(parseMarkdownIncremental(replaced, "New message only", false)).toBe(replaced);
  });
});

describe("turn labels", () => {
  it("matches the desktop's fold line", () => {
    expect(formatWorkingDuration(64_000, "Claude Opus", true)).toBe(
      "Claude Opus worked for 1m 4s",
    );
    expect(formatWorkingDuration(null)).toBe("Working…");
    expect(formatWorkingDuration(5_000, "Sonnet")).toBe("Sonnet working for 5s");
  });
});

describe("turn metrics", () => {
  it("splits into rates and full token counts", () => {
    expect(
      turnMetricsSheet(
        {
          cacheHitPercent: 91.6,
          inputTokens: 12_345,
          outputTokens: 2_400,
          cacheReadTokens: 1_200_000,
          firstTokenMs: 1_240,
          timedOutputTokens: 2_000,
          timedOutputMs: 20_000,
        },
        60_000,
      ),
    ).toEqual({
      highlights: [
        { label: "Cache hit", value: "92", unit: "%" },
        { label: "First token", value: "1.2s" },
        { label: "Output speed", value: "100", unit: "tok/s" },
        { label: "Duration", value: "1m" },
      ],
      tokens: [
        { label: "Input", value: "12,345" },
        { label: "Output", value: "2,400" },
        { label: "Cache read", value: "1,200,000" },
      ],
    });
    // The turn's duration includes tools and waiting, so it gives no speed.
    expect(turnMetricsSheet({ outputTokens: 2_400 }, 60_000).highlights).toEqual([
      { label: "Duration", value: "1m" },
    ]);
    expect(hasTurnMetrics({ inputTokens: 0 })).toBe(false);
  });
});

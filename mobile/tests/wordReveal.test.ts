import { describe, expect, it } from "vitest";

import {
  numberWords,
  parseMarkdown,
  parseMarkdownIncremental,
  type IncrementalMarkdownState,
  type MarkdownBlock,
} from "@/features/sessions/markdownParser";
import {
  cadenceFadeMs,
  closeOpenMarkers,
  fadeEase,
  nextCadence,
  revealEnd,
  WordClock,
} from "@/features/sessions/wordReveal";

describe("streamed text reveal", () => {
  it("holds back a word still being written, as on desktop", () => {
    expect(revealEnd("Hello wor", 9, true)).toBe(6);
    expect(revealEnd("Hello wor", 9, false)).toBe(9);
    expect(revealEnd("Hello world ", 12, true)).toBe(12);
  });

  it("fades faster for a fast stream and slower for a slow one", () => {
    expect(cadenceFadeMs(20)).toBe(120);
    expect(cadenceFadeMs(100)).toBe(300);
    expect(cadenceFadeMs(5000)).toBe(400);
    // One long stall only moves the average part of the way.
    expect(nextCadence(160, 60_000)).toBe(160 * 0.7 + 1000 * 0.3);
  });

  it("eases in on the desktop's curve", () => {
    expect(fadeEase(0)).toBeCloseTo(0);
    expect(fadeEase(1)).toBeCloseTo(1);
    expect(fadeEase(0.5)).toBeGreaterThan(0.5);
  });

  it("closes emphasis and code a stream has left open", () => {
    expect(closeOpenMarkers("Fixed the **bu")).toBe("Fixed the **bu**");
    expect(closeOpenMarkers("Run `npm te")).toBe("Run `npm te`");
    expect(closeOpenMarkers("```ts\nconst a = **")).toBe("```ts\nconst a = **");
    expect(closeOpenMarkers("all **done**")).toBe("all **done**");
  });
});

describe("word fading", () => {
  it("numbers words in reading order, leaving code and links whole", () => {
    const blocks = parseMarkdown("One **two** `x` [link](https://a.dev)\n\n- three four");
    const { count, ranges } = numberWords(blocks);
    expect(count).toBe(4);
    expect(ranges).toEqual([
      [0, 2],
      [2, 4],
    ]);
  });

  it("leaves words there on open alone and fades the ones after", () => {
    const clock = new WordClock();
    expect(clock.stamp(3, 1000, false)).toBe(false);
    expect(clock.fading(1000, 200)).toBe(false);
    expect(clock.stamp(5, 2000, false)).toBe(true);
    expect(clock.firstFading(2050, 200)).toBe(3);
    expect(clock.alpha(1, 2050, 200)).toBe(1);
    expect(clock.alpha(4, 2000, 200)).toBe(0);
    expect(clock.alpha(4, 2100, 200)).toBeGreaterThan(0);
    expect(clock.fading(2300, 200)).toBe(false);
  });

  it("fades a reply that arrives whole when asked to", () => {
    const clock = new WordClock();
    expect(clock.stamp(4, 0, true)).toBe(true);
    expect(clock.firstFading(10, 200)).toBe(0);
  });

  it("keeps WordClock indices continuous across incremental streaming updates to completion", () => {
    const chunks = [
      "## Plan\n\n",
      "First paragraph with **bo",
      "ld** words.\n\n",
      "```ts\nconst a = **1;\n",
      "```\n\n",
      "Closing line with `code",
      "` done.",
    ];
    const clock = new WordClock();
    let state: IncrementalMarkdownState | null = null;
    let source = "";
    let previousCount = 0;

    for (let step = 0; step < chunks.length; step++) {
      source += chunks[step];
      state = parseMarkdownIncremental(state, source, true);
      const expectedBlocks = parseMarkdown(closeOpenMarkers(source));
      const expected = numberWords(expectedBlocks);

      expect(state.count).toBe(expected.count);
      expect(state.ranges).toEqual(expected.ranges);
      expect(state.count).toBeGreaterThanOrEqual(previousCount);

      const now = step * 100;
      clock.stamp(state.count, now, true);
      if (previousCount > 0 && now >= 300) {
        expect(clock.alpha(0, now, 200)).toBe(1);
      }
      previousCount = state.count;
    }

    // Complete streaming and verify final counts and committed references.
    const committedBeforeFinish = state!.committedBlocks;
    const finished = parseMarkdownIncremental(state, source, false);
    const expectedFinal = numberWords(parseMarkdown(source));
    expect(finished.count).toBe(expectedFinal.count);
    expect(finished.ranges).toEqual(expectedFinal.ranges);
    for (let i = 0; i < committedBeforeFinish.length; i++) {
      expect(finished.blocks[i]).toBe(committedBeforeFinish[i]);
    }
  });

  it("reuses committed block references across 300 streaming updates without quadratic JSON.stringify", () => {
    // Build a ~30 KB multi-block reply (~135 blocks) similar to a long agent response.
    const sections: string[] = [];
    for (let i = 0; i < 45; i++) {
      sections.push(
        `## Section ${i + 1}\n\n` +
          `Paragraph ${i + 1} explains **incremental** parsing in \`markdownParser.ts\` with stable references.\n\n` +
          `- item ${i + 1}a with details\n- item ${i + 1}b with more context\n\n`,
      );
    }
    const fullText = sections.join("");
    const totalUpdates = 300;
    const stepSize = Math.ceil(fullText.length / totalUpdates);

    let state: IncrementalMarkdownState | null = null;
    let previousBlocks: MarkdownBlock[] = [];
    let refHits = 0;
    let refMisses = 0;
    let stringifyCalls = 0;
    const signatures = new WeakMap<MarkdownBlock, string>();
    const signature = (block: MarkdownBlock) => {
      let value = signatures.get(block);
      if (value === undefined) {
        stringifyCalls += 1;
        value = JSON.stringify(block);
        signatures.set(block, value);
      }
      return value;
    };

    for (let step = 1; step <= totalUpdates; step++) {
      const slice = fullText.slice(0, Math.min(fullText.length, step * stepSize));
      state = parseMarkdownIncremental(state, slice, step < totalUpdates);
      const shared = Math.min(previousBlocks.length, state.blocks.length);
      for (let i = 0; i < shared; i++) {
        if (previousBlocks[i] === state.blocks[i]) {
          refHits += 1;
        } else {
          refMisses += 1;
          signature(previousBlocks[i]);
          signature(state.blocks[i]);
        }
      }
      previousBlocks = state.blocks;
    }

    const totalComparisons = refHits + refMisses;
    expect(totalComparisons).toBeGreaterThan(10_000);
    // Over 95% of block comparisons hit O(1) reference equality.
    expect(refHits / totalComparisons).toBeGreaterThan(0.95);
    // Stringify calls stay linear in update count rather than quadratic in block count.
    expect(stringifyCalls).toBeLessThan(totalUpdates * 4);
  });
});

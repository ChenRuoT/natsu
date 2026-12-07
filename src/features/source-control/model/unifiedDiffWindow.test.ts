import { describe, expect, it } from "vitest";
import {
  layoutRows,
  UNIFIED_FOLD_PX,
  UNIFIED_LINE_PX,
  windowRows,
} from "./unifiedDiffWindow";

describe("windowRows", () => {

  it("renders nothing when the viewport is still above the file", () => {
    const rows = Array.from({ length: 10 }, (_, index) => ({
      type: "line" as const,
      stage: false,
      height: UNIFIED_LINE_PX,
      line: {
        kind: "context" as const,
        text: `l${index}`,
        oldNumber: index + 1,
        newNumber: index + 1,
      },
    }));
    expect(windowRows(rows, -2000, -1600, 100)).toEqual({
      start: 0,
      end: 0,
      padTop: 0,
      padBottom: 10 * UNIFIED_LINE_PX,
    });
  });

  it("returns an empty slice when the view is below the last row", () => {
    const rows = [
      {
        type: "fold" as const,
        id: "fold-0",
        hidden: 12,
        height: UNIFIED_FOLD_PX,
      },
    ];
    const window = windowRows(rows, 400, 800, 0);
    expect(window).toEqual({
      start: 1,
      end: 1,
      padTop: UNIFIED_FOLD_PX,
      padBottom: 0,
    });
  });

  it("reuses cumulative layout for exact mixed-height boundaries", () => {
    const rows = [
      {
        type: "line" as const,
        stage: false,
        height: UNIFIED_LINE_PX,
        line: {
          kind: "context" as const,
          text: "one",
          oldNumber: 1,
          newNumber: 1,
        },
      },
      {
        type: "fold" as const,
        id: "fold-0",
        hidden: 10,
        height: UNIFIED_FOLD_PX,
      },
      {
        type: "line" as const,
        stage: false,
        height: UNIFIED_LINE_PX,
        line: {
          kind: "context" as const,
          text: "two",
          oldNumber: 12,
          newNumber: 12,
        },
      },
    ];
    const layout = layoutRows(rows);
    expect(layout.offsets).toEqual([
      0,
      UNIFIED_LINE_PX,
      UNIFIED_LINE_PX + UNIFIED_FOLD_PX,
      UNIFIED_LINE_PX * 2 + UNIFIED_FOLD_PX,
    ]);
    expect(windowRows(rows, UNIFIED_LINE_PX, 40, 0, layout)).toEqual({
      start: 1,
      end: 2,
      padTop: UNIFIED_LINE_PX,
      padBottom: UNIFIED_LINE_PX,
    });
  });
});

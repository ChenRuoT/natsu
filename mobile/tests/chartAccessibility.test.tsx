import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AccessibleGraphic } from "@/features/visuals/AccessibleGraphic";
import {
  Cartesian,
  ContributionGraph,
  Donut,
  Gauge,
  Heatmap,
  Progress,
  Trend,
} from "@/features/visuals/charts";
import {
  summarizeCanvas,
  summarizeCartesian,
  summarizeContributionGraph,
  summarizeDonut,
  summarizeGauge,
  summarizeHeatmap,
  summarizeProgress,
  summarizeTrend,
} from "@/features/visuals/chartSummary";
import { VisualTree } from "@/features/visuals/VisualTree";
import { translate, type TFunction } from "@/i18n/i18n";

const layoutCallbacks = vi.hoisted(
  () => [] as ((event: { nativeEvent: { layout: { width: number; height: number } } }) => void)[],
);

vi.mock("react-native", () => ({
  View: ({
    children,
    accessible,
    accessibilityRole,
    accessibilityLabel,
    accessibilityValue,
    accessibilityElementsHidden,
    importantForAccessibility,
    onLayout,
  }: {
    children?: ReactNode;
    accessible?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityValue?: { min?: number; max?: number; now?: number };
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
    onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
  }) => {
    if (onLayout) layoutCallbacks.push(onLayout);
    return (
      <div
        data-accessible={accessible === undefined ? undefined : String(accessible)}
        data-role={accessibilityRole}
        data-label={accessibilityLabel}
        data-value={accessibilityValue ? JSON.stringify(accessibilityValue) : undefined}
        data-hidden={
          accessibilityElementsHidden === undefined
            ? undefined
            : String(accessibilityElementsHidden)
        }
        data-important={importantForAccessibility}
      >
        {children}
      </div>
    );
  },
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Image: () => null,
  StyleSheet: {
    create: <T,>(styles: T) => styles,
    hairlineWidth: 1,
    absoluteFill: {},
  },
}));

vi.mock("react-native-svg", () => {
  const Svg = ({ children }: { children?: ReactNode }) => <svg data-svg="true">{children}</svg>;
  const passthrough =
    (tag: string) =>
    ({ children }: { children?: ReactNode }) => <span data-svg-node={tag}>{children}</span>;
  return {
    default: Svg,
    G: passthrough("g"),
    Path: passthrough("path"),
    Rect: passthrough("rect"),
    Circle: passthrough("circle"),
    Line: passthrough("line"),
    Polyline: passthrough("polyline"),
    Text: passthrough("text"),
  };
});

vi.mock("@/ui/theme", () => ({
  radii: { row: 12 },
  useColors: () => ({
    content: "#ffffff",
    accent: "#4c9ef5",
  }),
  useScheme: () => "dark",
  withAlpha: (color: string) => color,
  themedStyles:
    <T,>(factory: (colors: { content: string; accent: string }) => T) =>
    () =>
      factory({ content: "#ffffff", accent: "#4c9ef5" }),
}));

const tEn: TFunction = (key, params) => translate("en", key, params);
const tZh: TFunction = (key, params) => translate("zh-CN", key, params);

describe("chart summary builders", () => {
  it("summarizes Cartesian charts for empty, single-series, multi-series, and non-finite edge cases", () => {
    expect(
      summarizeCartesian({ kind: "bar", series: [], labels: [] }, tEn),
    ).toBe("Bar chart, no data");
    expect(
      summarizeCartesian(
        { kind: "line", series: [{ label: "Errors", values: [Number.NaN] }], labels: ["Mon"] },
        tEn,
      ),
    ).toBe("Line chart, no data");
    expect(
      summarizeCartesian(
        {
          kind: "bar",
          series: [{ label: "Latency", values: [12, 48, 30] }],
          labels: ["Mon", "Tue", "Wed"],
        },
        tEn,
      ),
    ).toBe("Bar chart: Latency, 3 points, range 12 to 48, latest 30");
    expect(
      summarizeCartesian(
        {
          kind: "area",
          series: [{ label: "  ", values: [5, 10] }],
          labels: ["A", "B"],
        },
        tEn,
      ),
    ).toBe("Area chart, 2 points, range 5 to 10, latest 10");
    expect(
      summarizeCartesian(
        {
          kind: "line",
          series: [
            { label: "CPU", values: [20, 40, 60] },
            { label: "Memory", values: [30, 50, 70] },
          ],
          labels: ["1m", "2m", "3m"],
        },
        tEn,
      ),
    ).toBe("Line chart, 2 series (CPU, Memory), 3 points, range 20 to 70");
    expect(
      summarizeCartesian(
        {
          kind: "bar",
          series: [
            { label: "", values: [1, 2] },
            { label: "", values: [3, 4] },
          ],
          labels: ["A", "B"],
        },
        tZh,
      ),
    ).toBe("柱状图，2 组数据，共 2 个数据点，范围 1 至 4");
  });

  it("summarizes Trend sparklines for empty, single-point, up, down, and flat series", () => {
    expect(summarizeTrend({ values: [] }, tEn)).toBe("Trend chart, no data");
    expect(summarizeTrend({ values: [42] }, tEn)).toBe("Trend chart, no data");
    expect(summarizeTrend({ values: [10, 15, 25] }, tEn)).toBe(
      "Trend chart, trending up, 3 points, range 10 to 25, latest 25",
    );
    expect(summarizeTrend({ values: [25, 20, 10] }, tEn)).toBe(
      "Trend chart, trending down, 3 points, range 10 to 25, latest 10",
    );
    expect(summarizeTrend({ values: [12, 18, 12] }, tEn)).toBe(
      "Trend chart, steady, 3 points, range 12 to 18, latest 12",
    );
    expect(summarizeTrend({ values: [1, 5] }, tZh)).toBe(
      "趋势图，呈上升趋势，共 2 个数据点，范围 1 至 5，最新 5",
    );
  });

  it("summarizes Gauge with percentage, custom unit, and unnamed fallback", () => {
    expect(
      summarizeGauge({ label: "CPU", value: 72, min: 0, max: 100, unit: "%" }, tEn),
    ).toBe("CPU gauge: 72%, range 0 to 100");
    expect(
      summarizeGauge({ label: "Latency", value: 14.5, min: 0, max: 50, unit: "ms" }, tEn),
    ).toBe("Latency gauge: 14.5 ms, range 0 to 50");
    expect(
      summarizeGauge({ label: "", value: 3, min: 0, max: 10 }, tEn),
    ).toBe("Gauge: 3, range 0 to 10");
  });

  it("summarizes Donut for empty, named, unnamed, and custom figure value", () => {
    expect(summarizeDonut({ slices: [] }, tEn)).toBe("Donut chart, no data");
    expect(
      summarizeDonut(
        {
          label: "Tokens",
          slices: [
            { label: "Input", value: 300 },
            { label: "Output", value: 150 },
          ],
        },
        tEn,
      ),
    ).toBe("Donut chart: Tokens, total 450, 2 categories");
    expect(
      summarizeDonut(
        {
          value: "$12.50",
          slices: [{ label: "API", value: 12.5 }],
        },
        tEn,
      ),
    ).toBe("Donut chart, total $12.50, 1 categories");
  });

  it("summarizes Heatmap for empty and populated grids", () => {
    expect(summarizeHeatmap({ values: [] }, tEn)).toBe("Heatmap, no data");
    expect(summarizeHeatmap({ values: [[], []] }, tEn)).toBe("Heatmap, no data");
    expect(
      summarizeHeatmap(
        {
          values: [
            [0, 4, 8],
            [2, 6, 12],
          ],
        },
        tEn,
      ),
    ).toBe("Heatmap, 2 rows by 3 columns, values 0 to 12");
  });

  it("summarizes Progress with and without detail and clamps out-of-range values", () => {
    expect(
      summarizeProgress({ label: "Upload", value: 3, max: 4, detail: "3 of 4 files" }, tEn),
    ).toBe("Upload, 75%, 3 of 4 files");
    expect(
      summarizeProgress({ label: "Build", value: 150, max: 100 }, tEn),
    ).toBe("Build, 100%");
    expect(
      summarizeProgress({ label: "Idle", value: -5, max: 0 }, tEn),
    ).toBe("Idle, 0%");
  });

  it("summarizes ContributionGraph for empty data, full range, and narrowed visible weeks", () => {
    expect(summarizeContributionGraph({ levels: [] }, tEn)).toBe(
      "Contribution graph, no activity data",
    );
    // 2 weeks (14 days): week 1 has peak 4 (2 active days), week 2 has peak 2 (1 active day).
    const levels = [0, 4, 1, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0];
    expect(summarizeContributionGraph({ levels }, tEn)).toBe(
      "Contribution graph, 2 weeks, 3 active days, peak level 4 of 4",
    );
    expect(summarizeContributionGraph({ levels, visibleWeeks: 1 }, tEn)).toBe(
      "Contribution graph, 1 weeks, 1 active days, peak level 2 of 4",
    );
    expect(summarizeContributionGraph({ levels, visibleWeeks: 1 }, tZh)).toBe(
      "贡献图，1 周，1 个活跃日，最高活跃等级 2/4",
    );
  });

  it("summarizes VisualTree canvas with empty shapes, unlabeled shapes, and label shapes", () => {
    expect(summarizeCanvas({ shapes: [] }, tEn)).toBe("Vector diagram, empty");
    expect(
      summarizeCanvas(
        {
          shapes: [
            { kind: "rect", x: 0, y: 0, width: 10, height: 10, color: "accent" },
            { kind: "circle", x: 5, y: 5, radius: 4, color: "positive" },
          ],
        },
        tEn,
      ),
    ).toBe("Vector diagram, 2 shapes");
    expect(
      summarizeCanvas(
        {
          shapes: [
            { kind: "rect", x: 0, y: 0, width: 10, height: 10, color: "accent" },
            { kind: "label", x: 4, y: 8, text: "Client", color: "ink" },
            { kind: "label", x: 20, y: 8, text: "Host", color: "ink" },
          ],
        },
        tEn,
      ),
    ).toBe("Vector diagram, 3 shapes: Client, Host");
  });
});

describe("accessible chart and canvas components", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    layoutCallbacks.length = 0;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("AccessibleGraphic sets accessible props on outer container and hides SVG descendants", () => {
    act(() => {
      root.render(
        <AccessibleGraphic accessibilityLabel="Summary text" accessibilityRole="image">
          <svg data-svg="true" />
        </AccessibleGraphic>,
      );
    });
    const outer = container.querySelector('[data-accessible="true"]')!;
    expect(outer.getAttribute("data-role")).toBe("image");
    expect(outer.getAttribute("data-label")).toBe("Summary text");
    const inner = outer.querySelector('[data-important="no-hide-descendants"]')!;
    expect(inner.getAttribute("data-hidden")).toBe("true");
  });

  it("renders Cartesian, Trend, Gauge, Heatmap, and ContributionGraph with localized summaries and hidden SVGs", () => {
    const levels = Array.from({ length: 28 }, (_, i) => (i === 25 ? 3 : 0));
    act(() => {
      root.render(
        <>
          <Cartesian
            kind="bar"
            series={[{ label: "Requests", values: [10, 20] }]}
            labels={["Mon", "Tue"]}
            height={160}
          />
          <Trend values={[1, 2, 4]} tint="#4c9ef5" />
          <Gauge label="Disk" value={60} min={0} max={100} unit="%" tint="#4c9ef5" />
          <Heatmap values={[[1, 2], [3, 4]]} rows={["A", "B"]} columns={["1", "2"]} tint="#4c9ef5" />
          <ContributionGraph levels={levels} />
        </>,
      );
    });
    // Trigger layout for all Measured containers.
    act(() => {
      for (const cb of layoutCallbacks) {
        cb({ nativeEvent: { layout: { width: 320, height: 160 } } });
      }
    });

    const graphics = [...container.querySelectorAll('[data-accessible="true"]')];
    expect(graphics).toHaveLength(5);
    expect(graphics.map((el) => el.getAttribute("data-label"))).toEqual([
      "Bar chart: Requests, 2 points, range 10 to 20, latest 20",
      "Trend chart, trending up, 3 points, range 1 to 4, latest 4",
      "Disk gauge: 60%, range 0 to 100",
      "Heatmap, 2 rows by 2 columns, values 1 to 4",
      "Contribution graph, 4 weeks, 1 active days, peak level 3 of 4",
    ]);
    for (const graphic of graphics) {
      expect(graphic.getAttribute("data-role")).toBe("image");
      expect(graphic.querySelector('[data-important="no-hide-descendants"]')).not.toBeNull();
    }
  });

  it("renders Progress as a progressbar with accessibilityValue and hidden inner SVG", () => {
    act(() => {
      root.render(
        <Progress label="Sync" value={30} max={100} detail="30 MB" tint="#4c9ef5" />,
      );
    });
    const bar = container.querySelector('[data-role="progressbar"]')!;
    expect(bar.getAttribute("data-accessible")).toBe("true");
    expect(bar.getAttribute("data-label")).toBe("Sync, 30%, 30 MB");
    expect(JSON.parse(bar.getAttribute("data-value")!)).toEqual({
      min: 0,
      max: 100,
      now: 30,
    });
    expect(bar.querySelector('[data-important="no-hide-descendants"]')).not.toBeNull();
  });

  it("renders Donut with an accessible ring summary, hidden swatches, and readable native legend", () => {
    act(() => {
      root.render(
        <Donut
          label="Usage"
          slices={[
            { label: "Claude", value: 80 },
            { label: "Codex", value: 20 },
          ]}
        />,
      );
    });
    const ring = container.querySelector('[data-accessible="true"]')!;
    expect(ring.getAttribute("data-label")).toBe("Donut chart: Usage, total 100, 2 categories");
    const swatches = container.querySelectorAll('[data-accessible="false"][data-important="no"]');
    expect(swatches).toHaveLength(2);
    expect(container.textContent).toContain("Claude");
    expect(container.textContent).toContain("Codex");
  });

  it("wraps VisualTree canvas Svg in AccessibleGraphic with label text and shape count", () => {
    act(() => {
      root.render(
        <VisualTree
          node={{
            kind: "canvas",
            width: 200,
            height: 100,
            shapes: [
              { kind: "rect", x: 0, y: 0, width: 50, height: 50, color: "accent" },
              { kind: "label", x: 10, y: 20, text: "Pipeline", color: "ink" },
            ],
          }}
        />,
      );
    });
    const graphic = container.querySelector('[data-accessible="true"]')!;
    expect(graphic.getAttribute("data-role")).toBe("image");
    expect(graphic.getAttribute("data-label")).toBe("Vector diagram, 2 shapes: Pipeline");
    expect(graphic.querySelector('[data-important="no-hide-descendants"]')).not.toBeNull();
  });
});

import type { TFunction } from "@/i18n/i18n";

import { compact, Scale } from "./scale";
import type { Series, Shape, Slice } from "./types";

function formatGaugeValue(value: number, unit?: string | null): string {
  if (unit === "%") return `${compact(value, 1)}%`;
  if (unit) return `${compact(value, 0.1)} ${unit}`;
  return compact(value, 0.1);
}

/** WCAG 2.2 G95 brief description for bar, line, and area charts. */
export function summarizeCartesian(
  {
    kind,
    series,
    labels,
  }: {
    kind: "bar" | "line" | "area";
    series: Series[];
    labels: string[];
  },
  t: TFunction,
): string {
  const type =
    kind === "bar"
      ? t("workspace.charts.barChart")
      : kind === "line"
        ? t("workspace.charts.lineChart")
        : t("workspace.charts.areaChart");

  const count = Math.max(labels.length, ...series.map((s) => s.values.length), 0);
  const allValues = series.flatMap((s) => s.values).filter(Number.isFinite);
  if (count === 0 || allValues.length === 0) {
    return t("workspace.charts.cartesianEmpty", { type });
  }

  const scale = Scale.nice(allValues, kind !== "line");
  const min = compact(Math.min(...allValues), scale.step / 10);
  const max = compact(Math.max(...allValues), scale.step / 10);

  if (series.length === 1) {
    const firstSeries = series[0];
    const finiteSeries = firstSeries.values.filter(Number.isFinite);
    const latest = compact(finiteSeries[finiteSeries.length - 1], scale.step / 10);
    const name = firstSeries.label.trim();
    if (name) {
      return t("workspace.charts.cartesianSingleNamed", {
        type,
        name,
        count,
        min,
        max,
        latest,
      });
    }
    return t("workspace.charts.cartesianSingle", {
      type,
      count,
      min,
      max,
      latest,
    });
  }

  const names = series
    .map((s) => s.label.trim())
    .filter(Boolean)
    .slice(0, 3);
  if (names.length > 0) {
    return t("workspace.charts.cartesianMultiNamed", {
      type,
      seriesCount: series.length,
      names: names.join(", "),
      count,
      min,
      max,
    });
  }
  return t("workspace.charts.cartesianMulti", {
    type,
    seriesCount: series.length,
    count,
    min,
    max,
  });
}

/** WCAG 2.2 G94 short equivalent for sparkline trends. */
export function summarizeTrend(
  { values }: { values: number[] },
  t: TFunction,
): string {
  const finite = values.filter(Number.isFinite);
  if (finite.length < 2) {
    return t("workspace.charts.trendEmpty");
  }
  const first = finite[0];
  const last = finite[finite.length - 1];
  const low = Math.min(...finite);
  const high = Math.max(...finite);
  const direction =
    last > first
      ? t("workspace.charts.trendUp")
      : last < first
        ? t("workspace.charts.trendDown")
        : t("workspace.charts.trendFlat");

  return t("workspace.charts.trendSummary", {
    direction,
    count: finite.length,
    min: compact(low, 0.1),
    max: compact(high, 0.1),
    latest: compact(last, 0.1),
  });
}

/** WCAG 2.2 G94 short equivalent for radial gauges. */
export function summarizeGauge(
  {
    label,
    value,
    min,
    max,
    unit,
  }: {
    label: string;
    value: number;
    min: number;
    max: number;
    unit?: string | null;
  },
  t: TFunction,
): string {
  const formattedValue = formatGaugeValue(Number.isFinite(value) ? value : 0, unit);
  const formattedMin = compact(Number.isFinite(min) ? min : 0, 1);
  const formattedMax = compact(Number.isFinite(max) ? max : 0, 1);
  const name = label.trim();
  if (name) {
    return t("workspace.charts.gaugeNamed", {
      label: name,
      value: formattedValue,
      min: formattedMin,
      max: formattedMax,
    });
  }
  return t("workspace.charts.gaugeUnnamed", {
    value: formattedValue,
    min: formattedMin,
    max: formattedMax,
  });
}

/** WCAG 2.2 G95 concise total summary for the donut ring graphic. */
export function summarizeDonut(
  {
    slices,
    label,
    value,
  }: {
    slices: Slice[];
    label?: string | null;
    value?: string | null;
  },
  t: TFunction,
): string {
  if (slices.length === 0) {
    return t("workspace.charts.donutEmpty");
  }
  const total = slices.reduce(
    (sum, s) => sum + Math.max(Number.isFinite(s.value) ? s.value : 0, 0),
    0,
  );
  const figure =
    value ??
    (Math.abs(total) >= 1e4
      ? Math.round(total).toLocaleString()
      : compact(total, 0.1));
  const name = label?.trim();
  if (name) {
    return t("workspace.charts.donutNamed", {
      label: name,
      total: figure,
      count: slices.length,
    });
  }
  return t("workspace.charts.donutUnnamed", {
    total: figure,
    count: slices.length,
  });
}

/** WCAG 2.2 G95 brief description for heatmaps. */
export function summarizeHeatmap(
  {
    values,
  }: {
    values: number[][];
    rows?: string[];
    columns?: string[];
  },
  t: TFunction,
): string {
  const rowCount = values.length;
  const colCount = Math.max(0, ...values.map((r) => r.length));
  const finite = values.flat().filter(Number.isFinite);
  if (rowCount === 0 || colCount === 0 || finite.length === 0) {
    return t("workspace.charts.heatmapEmpty");
  }
  const min = compact(Math.min(...finite), 0.1);
  const max = compact(Math.max(...finite), 0.1);
  return t("workspace.charts.heatmapSummary", {
    rows: rowCount,
    columns: colCount,
    min,
    max,
  });
}

/** WCAG 2.2 G94 short equivalent for progress bars. */
export function summarizeProgress(
  {
    label,
    value,
    max,
    detail,
  }: {
    label: string;
    value: number;
    max: number;
    detail?: string | null;
  },
  t: TFunction,
): string {
  const safeValue = Number.isFinite(value) ? value : 0;
  const safeMax = Number.isFinite(max) && max > 0 ? max : 1;
  const ratio = Math.min(Math.max(safeValue / safeMax, 0), 1);
  const percent = (ratio * 100).toFixed(0);
  const name = label.trim();
  const note = detail?.trim();
  if (note) {
    return t("workspace.charts.progressDetail", {
      label: name,
      percent,
      detail: note,
    });
  }
  return t("workspace.charts.progressSummary", {
    label: name,
    percent,
  });
}

/** WCAG 2.2 G95 brief description for Mono contribution graphs. */
export function summarizeContributionGraph(
  {
    levels,
    visibleWeeks,
  }: {
    levels: number[];
    visibleWeeks?: number;
  },
  t: TFunction,
): string {
  if (levels.length === 0) {
    return t("workspace.charts.contributionEmpty");
  }
  const totalWeeks = Math.ceil(levels.length / 7);
  const shownWeeks =
    visibleWeeks !== undefined && visibleWeeks > 0
      ? Math.min(visibleWeeks, totalWeeks)
      : totalWeeks;
  const skipDays = (totalWeeks - shownWeeks) * 7;
  const visibleLevels = levels
    .slice(skipDays)
    .filter((level) => Number.isFinite(level) && level >= 0);
  const activeDays = visibleLevels.filter((level) => level > 0).length;
  const peak = visibleLevels.reduce((highest, level) => Math.max(highest, level), 0);
  return t("workspace.charts.contributionSummary", {
    weeks: shownWeeks,
    activeDays,
    peak,
  });
}

/** WCAG 2.2 G95 brief description for raw vector canvas nodes. */
export function summarizeCanvas(
  { shapes }: { shapes: Shape[] },
  t: TFunction,
): string {
  if (shapes.length === 0) {
    return t("workspace.visualTree.canvasEmpty");
  }
  const labels = shapes
    .filter((shape): shape is Extract<Shape, { kind: "label" }> => shape.kind === "label")
    .map((shape) => shape.text.trim())
    .filter(Boolean);
  if (labels.length > 0) {
    return t("workspace.visualTree.canvasLabeled", {
      count: shapes.length,
      labels: labels.join(", "),
    });
  }
  return t("workspace.visualTree.canvasShapes", {
    count: shapes.length,
  });
}

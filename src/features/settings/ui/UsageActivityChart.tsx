import { useState, type KeyboardEvent, type PointerEvent } from "react";
import { useLocale, useT } from "../../../shared/i18n/i18n";
import { linearScale, type Scale } from "../model/chartScale";
import {
  activityBuckets,
  bucketValue,
  type UsageActivity,
  type UsageMetric,
  type UsageRange,
} from "../model/usageStatistics";
import {
  ChartTooltip,
  Segmented,
  TooltipRow,
  useWidth,
} from "./usageChartParts";

const tones = [
  "bg-content/[0.06]",
  "bg-[var(--usage-accent)]/25",
  "bg-[var(--usage-accent)]/45",
  "bg-[var(--usage-accent)]/70",
  "bg-[var(--usage-accent)]",
];
export type ChartMode = "trend" | "heatmap";

export function defaultChartMode(range: UsageRange): ChartMode {
  return range === "365d" ? "heatmap" : "trend";
}

/** Glacier counts volume and proportions, Mist counts money: docs/brand.md. */
export function metricAccent(metric: UsageMetric) {
  return metric === "cost"
    ? "[--usage-accent:var(--color-brand-mist)]"
    : "[--usage-accent:var(--color-brand-glacier)]";
}

/** Formats a metric's value; `axis` drops the padding a round tick has no use for. */
export function useMetricFormat(metric: UsageMetric) {
  const locale = useLocale();
  const compact = new Intl.NumberFormat(locale, {
    notation: "compact",
    maximumFractionDigits: 1,
  });
  const percent = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  const usd = { style: "currency", currency: "USD" } as const;
  const cents = new Intl.NumberFormat(locale, {
    ...usd,
    currencyDisplay: "narrowSymbol",
  });
  const fine = new Intl.NumberFormat(locale, {
    ...usd,
    currencyDisplay: "narrowSymbol",
    maximumSignificantDigits: 2,
  });
  const round = new Intl.NumberFormat(locale, {
    ...usd,
    currencyDisplay: "narrowSymbol",
    minimumFractionDigits: 0,
    maximumFractionDigits: 6,
  });
  return (value: number, axis = false) =>
    metric === "cache"
      ? percent.format(value) + "%"
      : metric === "cost"
        ? (axis ? round : value >= 1 || value === 0 ? cents : fine).format(
            value,
          )
        : compact.format(value);
}

type Sample = {
  at: number;
  time: string;
  value: number | null;
  /** The emphasised model's part of `value`. */
  part: number | null;
  models: { key: string; value: number }[];
};

/** Columns for an amount that adds up; a line for a rate, which does not. */
function Trend({
  samples,
  scale,
  label,
  format,
  tick,
  emphasis,
  modelLabel,
  stacked,
  emptyText,
}: {
  samples: Sample[];
  scale: Scale;
  label: string;
  format: (value: number, axis?: boolean) => string;
  tick: (at: number, index: number) => string | null;
  emphasis: string | null;
  modelLabel: (key: string) => string;
  /** The values add up, so an emphasised model is a part of each column. */
  stacked: boolean;
  emptyText: string;
}) {
  const t = useT();
  const [frame, width] = useWidth<HTMLDivElement>(640);
  const [hover, setHover] = useState<number | null>(null);
  const left = 44,
    right = width - 4,
    top = 8,
    bottom = 152,
    height = 174;
  const band = (right - left) / samples.length;
  const gap = band >= 8 ? Math.min(6, band * 0.3) : band >= 3 ? 1 : 0;
  const bar = Math.min(24, band - gap);
  const x = (i: number) => left + band * (i + 0.5);
  const y = (v: number) => bottom - scale.at(v) * (bottom - top);
  const column = (i: number, v: number) => {
    const h = Math.max(v > 0 ? 1.5 : 0, bottom - y(v));
    const r = Math.min(3, bar / 2, h);
    const x0 = x(i) - bar / 2;
    return `M${x0},${bottom}v${-(h - r)}q0,${-r} ${r},${-r}h${bar - 2 * r}q${r},0 ${r},${r}v${h - r}z`;
  };
  // Labels are skipped evenly once they would touch.
  const labels = samples
    .map((sample, i) => ({ i, text: tick(sample.at, i) }))
    .filter((entry) => entry.text !== null);
  const spacing =
    labels.length > 1 ? (labels[1].i - labels[0].i) * band : right - left;
  const every = Math.max(1, Math.ceil(58 / spacing));
  const drawn = emphasis
    ? samples.map((sample) => sample.part)
    : samples.map((sample) => sample.value);
  const blank = samples.every((sample) => !sample.value);
  const isolated = (i: number) => drawn[i - 1] == null && drawn[i + 1] == null;
  const line = drawn
    .map((v, i) =>
      v == null ? "" : `${drawn[i - 1] == null ? "M" : "L"}${x(i)},${y(v)}`,
    )
    .join("");
  const active = hover === null ? null : samples[hover];
  // A rate has no parts, so an emphasised model replaces the overall figure.
  const shown = emphasis && !stacked ? active?.part : active?.value;
  const move = (event: PointerEvent<SVGRectElement>) => {
    const bounds = event.currentTarget.getBoundingClientRect();
    setHover(
      Math.max(
        0,
        Math.min(
          samples.length - 1,
          Math.floor(
            ((event.clientX - bounds.left) / bounds.width) * samples.length,
          ),
        ),
      ),
    );
  };
  const step = (event: KeyboardEvent) => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (event.key === "Escape") setHover(null);
    if (!by) return;
    event.preventDefault();
    setHover((current) =>
      Math.max(
        0,
        Math.min(samples.length - 1, (current ?? samples.length - 1) + by),
      ),
    );
  };
  return (
    <div
      ref={frame}
      data-chart-plot
      tabIndex={0}
      className="relative rounded-md outline-none focus-visible:ring-1 focus-visible:ring-content/25"
      onKeyDown={step}
      onFocus={() => setHover((current) => current ?? samples.length - 1)}
      onBlur={() => setHover(null)}
      onPointerLeave={() => setHover(null)}
    >
      <svg
        role="img"
        aria-label={label}
        viewBox={`0 0 ${width} ${height}`}
        className="block w-full"
        style={{ height }}
      >
        {(blank ? [scale.min] : scale.ticks).map((v) => (
          <g key={v}>
            <line
              x1={left}
              x2={right}
              y1={y(v)}
              y2={y(v)}
              className={
                v === scale.min ? "stroke-content/15" : "stroke-stroke"
              }
            />
            <text
              x={left - 8}
              y={y(v) + 3.5}
              textAnchor="end"
              className="fill-content/45 text-[10px] tabular-nums"
            >
              {format(v, true)}
            </text>
          </g>
        ))}
        {hover !== null && (
          <rect
            x={left + band * hover}
            y={top}
            width={band}
            height={bottom - top}
            rx={3}
            className="fill-content/[0.06]"
          />
        )}
        {stacked ? (
          samples.map((sample, i) => (
            <g key={sample.at}>
              {emphasis && sample.value ? (
                <path d={column(i, sample.value)} className="fill-content/15" />
              ) : null}
              {drawn[i] ? (
                <path
                  d={column(i, drawn[i]!)}
                  data-mark
                  fill="var(--usage-accent)"
                />
              ) : null}
            </g>
          ))
        ) : (
          <>
            <path
              d={line}
              fill="none"
              strokeWidth={2}
              strokeLinejoin="round"
              strokeLinecap="round"
              stroke="var(--usage-accent)"
            />
            {drawn.map(
              (v, i) =>
                v != null &&
                (samples.length <= 31 || hover === i || isolated(i)) && (
                  <circle
                    key={samples[i].at}
                    data-mark
                    cx={x(i)}
                    cy={y(v)}
                    r={hover === i ? 5 : 4}
                    strokeWidth={2}
                    fill="var(--usage-accent)"
                    className="stroke-background-base"
                  />
                ),
            )}
          </>
        )}
        {labels.map(
          ({ i, text }, n) =>
            n % every === 0 && (
              <text
                key={i}
                x={x(i)}
                y={height - 6}
                textAnchor={
                  x(i) < left + 16
                    ? "start"
                    : x(i) > right - 16
                      ? "end"
                      : "middle"
                }
                className="fill-content/45 text-[10px] tabular-nums"
              >
                {text}
              </text>
            ),
        )}
        <rect
          data-chart-hit
          x={left}
          y={top}
          width={right - left}
          height={height - top}
          fill="transparent"
          onPointerMove={move}
          onPointerDown={move}
        />
      </svg>
      {blank && (
        <p
          className="pointer-events-none absolute inset-x-0 text-center text-[12px] text-content-muted"
          style={{ top: (top + bottom) / 2 - 9, paddingLeft: left }}
        >
          {emptyText}
        </p>
      )}
      {active && hover !== null && (
        <ChartTooltip x={x(hover)} y={top} width={width}>
          <div className="text-content-secondary">{active.time}</div>
          <div className="mb-1 text-[13px] font-semibold tabular-nums">
            {shown == null ? t("settings.statistics.missing") : format(shown)}
          </div>
          {active.models.slice(0, 5).map((model) => (
            <TooltipRow
              key={model.key}
              mark={
                <i
                  className={`h-0.5 w-2.5 shrink-0 rounded-full ${
                    model.key === emphasis
                      ? "bg-[var(--usage-accent)]"
                      : "bg-content/25"
                  }`}
                />
              }
              name={modelLabel(model.key)}
              value={format(model.value)}
            />
          ))}
          {active.models.length > 5 && (
            <div className="pl-[18px] text-content-muted">
              {t("settings.statistics.moreModels", {
                count: active.models.length - 5,
              })}
            </div>
          )}
        </ChartTooltip>
      )}
    </div>
  );
}

function Calendar({
  samples,
  range,
  locale,
  peak,
  metric,
  format,
}: {
  samples: Sample[];
  range: UsageRange;
  locale: string;
  peak: number;
  metric: UsageMetric;
  format: (value: number) => string;
}) {
  const t = useT();
  const [frame, width] = useWidth<HTMLDivElement>(640);
  const [hover, setHover] = useState<{
    index: number;
    x: number;
    y: number;
  } | null>(null);
  const year = range === "365d",
    month = range === "30d",
    hourly = range === "24h";
  const offset = new Date(samples[0].at).getDay();
  const weekCount = Math.ceil((samples.length + offset) / 7);
  const cols = year ? weekCount : month ? 7 : samples.length;
  const weekday = new Intl.DateTimeFormat(locale, { weekday: "short" });
  const monthName = new Intl.DateTimeFormat(locale, { month: "short" });
  const shortDate = new Intl.DateTimeFormat(locale, {
    month: "numeric",
    day: "numeric",
  });
  const clock = new Intl.DateTimeFormat(locale, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  const title = (sample: Sample) =>
    sample.time +
    " · " +
    (sample.value === null
      ? t("settings.statistics.missing")
      : format(sample.value));
  const labels = [];
  const axis = (row: number, col: number, text: string) => (
    <span
      key={row + "-" + col}
      className="self-center whitespace-nowrap pr-1.5 text-[10px] leading-none text-content-muted"
      style={{ gridRow: row, gridColumn: col }}
    >
      {text}
    </span>
  );
  if (year || month) {
    for (let day = 0; day < 7; day++) {
      const name = weekday.format(new Date(2024, 0, 7 + day));
      if (month) labels.push(axis(1, day + 2, name));
      else if (day % 2 === 1) labels.push(axis(day + 2, 1, name));
    }
  }
  const cells = samples.map((sample, i) => {
    const { at, value } = sample;
    const date = new Date(at);
    const week = Math.floor((i + offset) / 7);
    const day = date.getDay();
    const row = year ? day : month ? week : 0;
    const col = year ? week : month ? day : i;
    if (
      year &&
      (date.getDate() === 1 || (i === 0 && date.getDate() <= 7)) &&
      week < cols - 1
    ) {
      labels.push(axis(1, col + 2, monthName.format(at)));
    } else if (month && (i === 0 || day === 0))
      labels.push(axis(row + 2, 1, shortDate.format(at)));
    else if (range === "7d") labels.push(axis(1, col + 2, weekday.format(at)));
    else if (hourly && i % 4 === 0)
      labels.push(axis(1, col + 2, clock.format(at)));
    const intensity =
      metric === "cache"
        ? (value ?? 0) / 100
        : Math.log1p(value ?? 0) / Math.log1p(peak || 1);
    const level = Math.min(4, Math.max(0, Math.ceil(4 * intensity)));
    return (
      <div
        key={at}
        style={{ gridColumn: col + 2, gridRow: row + 2 }}
        role="img"
        aria-label={title(sample)}
        onPointerEnter={(event) => {
          const cell = event.currentTarget.getBoundingClientRect();
          const bounds = event.currentTarget
            .closest("[data-chart-plot]")!
            .getBoundingClientRect();
          setHover({
            index: i,
            x: cell.left + cell.width / 2 - bounds.left,
            y: cell.top - bounds.top,
          });
        }}
        onPointerLeave={() => setHover(null)}
        className={`rounded-[3px] hover:ring-1 hover:ring-content/40 ${tones[level]} ${value === null ? "border border-dashed border-content/20" : ""}`}
      />
    );
  });
  return (
    <>
      <div ref={frame} data-chart-plot className="relative">
        <div className="overflow-x-auto pb-1" onScroll={() => setHover(null)}>
          <div
            className="grid gap-[3px]"
            style={{
              gridTemplateColumns: `${year || month ? "max-content" : "0px"} repeat(${cols}, ${year ? "minmax(9px, 1fr)" : "minmax(12px, 1fr)"})`,
              gridTemplateRows: `18px repeat(${year ? 7 : month ? weekCount : 1}, ${year ? "12px" : "20px"})`,
            }}
          >
            {labels}
            {cells}
          </div>
        </div>
        {hover && (
          <ChartTooltip x={hover.x} y={hover.y - 6} width={width} above>
            {title(samples[hover.index])}
          </ChartTooltip>
        )}
      </div>
      <div className="mt-2.5 flex items-center justify-end gap-1 text-[10px] text-content-muted">
        <span className="pr-0.5">{t("settings.statistics.less")}</span>
        {tones.map((tone) => (
          <i key={tone} className={`size-2.5 rounded-[3px] ${tone}`} />
        ))}
        <span className="pl-0.5">{t("settings.statistics.more")}</span>
        {samples.some((s) => s.value === null) && (
          <>
            <i className="ml-2 size-2.5 rounded-[3px] border border-dashed border-content/20" />
            {t("settings.statistics.missing")}
          </>
        )}
      </div>
    </>
  );
}

export function UsageActivityChart({
  metric,
  label,
  mode,
  onModeChange,
  activity,
  modelActivity,
  emphasis,
  modelLabel,
  start,
  range,
  end,
}: {
  metric: UsageMetric;
  /** The metric's name, which titles the plot. */
  label: string;
  mode: ChartMode;
  onModeChange: (mode: ChartMode) => void;
  activity: UsageActivity;
  modelActivity: Map<string, UsageActivity>;
  /** A model to pick out of the totals, by key. */
  emphasis: string | null;
  modelLabel: (key: string) => string;
  start: Date;
  range: UsageRange;
  end: Date;
}) {
  const t = useT(),
    locale = useLocale();
  const format = useMetricFormat(metric);
  const hourly = range === "24h";
  const date = new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
  const day = new Intl.DateTimeFormat(locale, {
    month: "numeric",
    day: "numeric",
  });
  const monthName = new Intl.DateTimeFormat(locale, { month: "short" });
  const clock = new Intl.DateTimeFormat(locale, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  const buckets = activityBuckets(start, range);
  const focus = emphasis ? modelActivity.get(emphasis) : undefined;
  const samples: Sample[] = buckets.map((at, i) => {
    const models: Sample["models"] = [];
    for (const [key, timeline] of modelActivity) {
      const value = bucketValue(timeline.get(at), metric);
      if (value && timeline.has(at)) models.push({ key, value });
    }
    models.sort((a, b) => b.value - a.value);
    return {
      at,
      time:
        date.format(at) +
        (hourly
          ? " · " +
            clock.format(at) +
            " – " +
            clock.format(buckets[i + 1] ?? end.getTime())
          : ""),
      value: bucketValue(activity.get(at), metric),
      part: emphasis ? bucketValue(focus?.get(at), metric) : null,
      models,
    };
  });
  const peak = Math.max(0, ...samples.map((s) => s.value ?? 0));
  const scale: Scale =
    metric === "cache"
      ? { ticks: [0, 50, 100], min: 0, max: 100, at: (v) => v / 100 }
      : linearScale(0, peak || 1, 3);
  const tick = (at: number, index: number) => {
    if (hourly) return index % 6 === 0 ? clock.format(at) : null;
    if (range === "365d")
      return new Date(at).getDate() === 1 ? monthName.format(at) : null;
    return day.format(at);
  };
  return (
    <div className={`px-4 pb-3.5 pt-3 ${metricAccent(metric)}`}>
      <div className="flex flex-wrap items-center justify-between gap-2 pb-3">
        <p className="text-[12px] text-content-muted">
          {date.format(start)} – {date.format(end)}
          <span className="px-1.5">·</span>
          {t(
            hourly
              ? "settings.statistics.activeHours"
              : "settings.statistics.activeDays",
            { count: activity.size },
          )}
          {emphasis && (
            <>
              <span className="px-1.5">·</span>
              <span className="text-content/70">{modelLabel(emphasis)}</span>
            </>
          )}
        </p>
        <Segmented
          label={t("settings.statistics.style")}
          value={mode}
          onChange={onModeChange}
          options={[
            { value: "trend", label: t("settings.statistics.trend") },
            { value: "heatmap", label: t("settings.statistics.heatmap") },
          ]}
        />
      </div>
      {mode === "heatmap" ? (
        <Calendar
          key={range}
          samples={
            emphasis
              ? samples.map((sample) => ({ ...sample, value: sample.part }))
              : samples
          }
          range={range}
          locale={locale}
          peak={peak}
          metric={metric}
          format={format}
        />
      ) : (
        <Trend
          key={range}
          samples={samples}
          scale={scale}
          label={label}
          format={format}
          tick={tick}
          emphasis={emphasis}
          modelLabel={modelLabel}
          stacked={metric !== "cache"}
          emptyText={t(
            metric === "cost"
              ? "settings.statistics.noCost"
              : metric === "cache"
                ? "settings.statistics.missing"
                : "settings.statistics.empty",
          )}
        />
      )}
    </div>
  );
}

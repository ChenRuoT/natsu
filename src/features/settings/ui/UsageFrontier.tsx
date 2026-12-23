import { useState } from "react";
import { useLocale, useT } from "../../../shared/i18n/i18n";
import { linearScale, positiveScale } from "../model/chartScale";
import {
  efficiencyFrontier,
  type Expense,
  type FrontierPoint,
  type ModelEfficiency,
} from "../model/usageStatistics";
import {
  ChartTooltip,
  ProviderMark,
  Section,
  Segmented,
  TooltipRow,
  providerTitle,
  useWidth,
} from "./usageChartParts";

type Box = { x: number; y: number; w: number; h: number };
const overlaps = (a: Box, b: Box) =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/**
 * Puts each name beside its point where it touches no mark or other name. A
 * name with nowhere to go is left out; the tooltip and the model table have it.
 */
function placeLabels(
  points: { x: number; y: number; text: string; first: boolean }[],
  bounds: Box,
  marks: Box[],
) {
  const dots = points.map((p) => ({ x: p.x - 7, y: p.y - 7, w: 14, h: 14 }));
  const taken = [...marks];
  const placed = new Map<number, Box>();
  const order = points
    .map((_, i) => i)
    .sort((a, b) => Number(points[b].first) - Number(points[a].first));
  for (const i of order) {
    const p = points[i];
    const w =
      20 + [...p.text].reduce((n, c) => n + (c > "\u2e7f" ? 11 : 6.3), 0);
    const h = 16;
    const box = [
      { x: p.x + 10, y: p.y - h / 2 },
      { x: p.x - 10 - w, y: p.y - h / 2 },
      { x: p.x + 7, y: p.y - 7 - h },
      { x: p.x - 7 - w, y: p.y - 7 - h },
      { x: p.x + 7, y: p.y + 7 },
      { x: p.x - 7 - w, y: p.y + 7 },
    ]
      .map((at) => ({ ...at, w, h }))
      .find(
        (box) =>
          box.x >= bounds.x &&
          box.x + box.w <= bounds.x + bounds.w &&
          box.y >= bounds.y &&
          box.y + box.h <= bounds.y + bounds.h &&
          !taken.some((other) => overlaps(box, other)) &&
          !dots.some((dot, n) => n !== i && overlaps(box, dot)),
      );
    if (!box) continue;
    taken.push(box);
    placed.set(i, box);
  }
  return placed;
}

/** Widens a domain that spans less than 1.6x, so small gaps are not drawn large. */
function domain(low: number, high: number): [number, number] {
  const pad = Math.max(1.12, Math.sqrt(1.6 / (high / low)));
  return [low / pad, high * pad];
}

export function UsageFrontier({
  models,
  modelCount,
}: {
  models: ModelEfficiency[];
  /** Named models in the period, including those that cannot be placed. */
  modelCount: number;
}) {
  const t = useT(),
    locale = useLocale();
  const [frame, width] = useWidth<HTMLDivElement>(640);
  const [choice, setChoice] = useState<Expense>("cost");
  const [active, setActive] = useState<string | null>(null);
  const priced = models.some((model) => model.cost != null);
  const expense: Expense = priced ? choice : "load";
  const points = efficiencyFrontier(models, expense);
  const edge = points.filter((p) => p.status === "frontier");

  const number = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  const ratio = new Intl.NumberFormat(locale, { maximumSignificantDigits: 2 });
  const usd = new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
    currencyDisplay: "narrowSymbol",
    maximumSignificantDigits: 2,
  });
  const expenseText = (value: number) =>
    expense === "cost" ? usd.format(value) : number.format(value);

  const left = 44,
    right = width - 12,
    top = 30,
    bottom = 238,
    height = 276;
  // An empty plot still needs a finite domain to build its scales from.
  const each = (pick: (p: FrontierPoint) => number) =>
    points.length ? points.map(pick) : [1];
  const lows = each((p) => p.speedLow),
    highs = each((p) => p.speedHigh);
  const ys = linearScale(...domain(Math.min(...lows), Math.max(...highs)));
  const costs = each((p) => p.expense);
  const xs = positiveScale(...domain(Math.min(...costs), Math.max(...costs)));
  const x = (value: number) => left + xs.at(value) * (right - left);
  const y = (value: number) => bottom - ys.at(value) * (bottom - top);
  // Everything below and to the right of the staircase is beaten by a point on it.
  const stairs = edge
    .map((p, i) => `V${y(p.speed)}H${x(edge[i + 1]?.expense ?? xs.max)}`)
    .join("");
  const labels = placeLabels(
    points.map((p) => ({
      x: x(p.expense),
      y: y(p.speed),
      text: p.model,
      first: p.status === "frontier",
    })),
    { x: left + 2, y: top - 22, w: right - left, h: bottom - top + 20 },
    [
      // The staircase and each point's speed range.
      ...edge.flatMap((p, i) => [
        {
          x: x(p.expense) - 2,
          y: y(p.speed),
          w: 4,
          h: i ? y(edge[i - 1].speed) - y(p.speed) : 0,
        },
        {
          x: x(p.expense),
          y: y(p.speed) - 2,
          w: x(edge[i + 1]?.expense ?? xs.max) - x(p.expense),
          h: 4,
        },
      ]),
      ...points.map((p) => ({
        x: x(p.expense) - 2,
        y: y(p.speedHigh),
        w: 4,
        h: y(p.speedLow) - y(p.speedHigh),
      })),
    ],
  );
  const xEvery = Math.max(
    1,
    Math.ceil(52 / ((right - left) / Math.max(1, xs.ticks.length - 1))),
  );
  const shown = points.find((p) => p.key === active);
  const name = (p: ModelEfficiency) =>
    providerTitle(p.provider) + " / " + p.model;
  const verdict = (p: FrontierPoint) =>
    p.status === "sparse"
      ? t("settings.statistics.frontierSparse")
      : p.status === "frontier" || !p.rival
        ? t("settings.statistics.frontierOn")
        : p.status === "near"
          ? t("settings.statistics.frontierNear", { model: p.rival.model })
          : t("settings.statistics.frontierBeaten", {
              model: p.rival.model,
              speed: ratio.format(p.rival.speed / p.speed),
              expense: ratio.format(p.rival[expense]! / p.expense),
            });
  const summary = (p: FrontierPoint) =>
    [
      name(p),
      t("settings.statistics.speedValue", { value: number.format(p.speed) }),
      t(
        expense === "cost"
          ? "settings.statistics.costValue"
          : "settings.statistics.loadValue",
        { value: expenseText(p.expense) },
      ),
      verdict(p),
    ].join(" · ");
  const missing = modelCount - points.length;

  return (
    <Section
      id="usage-frontier"
      title={t("settings.statistics.frontier")}
      description={t("settings.statistics.frontierInfo")}
      action={
        priced ? (
          <Segmented
            label={t("settings.statistics.expense")}
            value={expense}
            onChange={setChoice}
            options={[
              { value: "cost", label: t("settings.statistics.cost") },
              { value: "load", label: t("settings.statistics.expenseTokens") },
            ]}
          />
        ) : null
      }
    >
      <div className="px-4 pb-3.5 pt-3">
        {!points.length ? (
          <p className="py-8 text-center text-[12px] text-content/45">
            {t("settings.statistics.compareEmpty")}
          </p>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pb-1 text-[11px] text-content/55">
              <span className="inline-flex items-center gap-1.5">
                <i className="size-2 rounded-full bg-brand-glacier" />
                {t("settings.statistics.pareto")}
              </span>
              {points.some((p) => p.status === "beaten") && (
                <span className="inline-flex items-center gap-1.5">
                  <i className="size-2 rounded-full bg-content/35" />
                  {t("settings.statistics.beaten")}
                </span>
              )}
              {points.some((p) => p.status === "sparse") && (
                <span className="inline-flex items-center gap-1.5">
                  <i className="size-2 rounded-full border border-content/45" />
                  {t("settings.statistics.sparse")}
                </span>
              )}
              <span className="inline-flex items-center gap-1.5">
                <i className="h-3 w-0.5 rounded-full bg-content/25" />
                {t("settings.statistics.speedRangeLegend")}
              </span>
              <span className="ml-auto text-content/45">
                {t("settings.statistics.better")}
              </span>
            </div>
            <div
              ref={frame}
              data-chart-plot
              className="relative"
              onPointerLeave={() => setActive(null)}
            >
              <svg
                role="group"
                aria-label={t("settings.statistics.axes")}
                viewBox={`0 0 ${width} ${height}`}
                className="block w-full"
                style={{ height }}
              >
                <text x={0} y={12} className="fill-content/45 text-[10px]">
                  {t("settings.statistics.speedAxis")}
                </text>
                <text
                  x={right}
                  y={height - 4}
                  textAnchor="end"
                  className="fill-content/45 text-[10px]"
                >
                  {t(
                    expense === "cost"
                      ? "settings.statistics.costAxis"
                      : "settings.statistics.loadAxis",
                  )}
                </text>
                {ys.ticks.map((v) => (
                  <g key={v}>
                    <line
                      x1={left}
                      x2={right}
                      y1={y(v)}
                      y2={y(v)}
                      className={
                        v === ys.min ? "stroke-content/15" : "stroke-stroke"
                      }
                    />
                    <text
                      x={left - 8}
                      y={y(v) + 3.5}
                      textAnchor="end"
                      className="fill-content/45 text-[10px] tabular-nums"
                    >
                      {number.format(v)}
                    </text>
                  </g>
                ))}
                {xs.ticks.map(
                  (v, i) =>
                    i % xEvery === 0 && (
                      <text
                        key={v}
                        x={x(v)}
                        y={bottom + 15}
                        textAnchor={
                          i === 0
                            ? "start"
                            : i === xs.ticks.length - 1
                              ? "end"
                              : "middle"
                        }
                        className="fill-content/45 text-[10px] tabular-nums"
                      >
                        {expenseText(v)}
                      </text>
                    ),
                )}
                {stairs && (
                  <>
                    <path
                      d={`M${x(edge[0].expense)},${bottom}${stairs}V${bottom}Z`}
                      className="fill-content/[0.035]"
                    />
                    <path
                      d={`M${x(edge[0].expense)},${y(edge[0].speed)}${stairs}`}
                      fill="none"
                      strokeWidth={1.5}
                      strokeLinejoin="round"
                      className="stroke-brand-glacier/60"
                    />
                  </>
                )}
                {points.map((p) => (
                  <line
                    key={p.key}
                    x1={x(p.expense)}
                    x2={x(p.expense)}
                    y1={y(p.speedLow)}
                    y2={y(p.speedHigh)}
                    strokeWidth={2}
                    strokeLinecap="round"
                    className={
                      p.status === "frontier" || p.status === "near"
                        ? "stroke-brand-glacier/40"
                        : "stroke-content/15"
                    }
                  />
                ))}
                {points.map((p) => (
                  <g
                    key={p.key}
                    data-frontier-point={p.status}
                    role="img"
                    tabIndex={0}
                    aria-label={summary(p)}
                    className="focus-visible:outline-2 focus-visible:outline-accent focus-visible:outline-offset-2"
                    onFocus={() => setActive(p.key)}
                    onBlur={() => setActive(null)}
                    onPointerEnter={() => setActive(p.key)}
                    onPointerDown={() => setActive(p.key)}
                  >
                    <circle
                      cx={x(p.expense)}
                      cy={y(p.speed)}
                      r={14}
                      fill="transparent"
                    />
                    <circle
                      cx={x(p.expense)}
                      cy={y(p.speed)}
                      r={active === p.key ? 6.5 : 5}
                      strokeWidth={p.status === "sparse" ? 1.5 : 2}
                      className={`transition-[r] duration-100 ${
                        p.status === "sparse"
                          ? "fill-background-base stroke-content/45"
                          : p.status === "beaten"
                            ? "fill-content/40 stroke-background-base"
                            : "fill-brand-glacier stroke-background-base"
                      }`}
                    />
                  </g>
                ))}
              </svg>
              {points.map((p, i) => {
                const box = labels.get(i);
                return box ? (
                  <span
                    key={p.key}
                    aria-hidden
                    className={`pointer-events-none absolute inline-flex items-center gap-1 whitespace-nowrap text-[11px] leading-4 ${
                      p.status === "frontier" || p.status === "near"
                        ? "font-medium text-content/85"
                        : "text-content/55"
                    }`}
                    style={{ left: box.x, top: box.y }}
                  >
                    <ProviderMark provider={p.provider} className="size-3" />
                    {p.model}
                  </span>
                ) : null;
              })}
              {shown && (
                <ChartTooltip
                  x={x(shown.expense)}
                  y={Math.min(y(shown.speed) - 14, bottom - 120)}
                  width={width}
                >
                  <div className="mb-1 flex items-center gap-1.5 font-medium">
                    <ProviderMark provider={shown.provider} />
                    {shown.model}
                  </div>
                  <TooltipRow
                    name={t("settings.statistics.speed")}
                    value={t("settings.statistics.speedValue", {
                      value: number.format(shown.speed),
                    })}
                  />
                  <TooltipRow
                    name={t("settings.statistics.speedRange")}
                    value={
                      number.format(shown.speedLow) +
                      " – " +
                      number.format(shown.speedHigh)
                    }
                  />
                  <TooltipRow
                    name={t(
                      expense === "cost"
                        ? "settings.statistics.costPerOutput"
                        : "settings.statistics.loadPerOutput",
                    )}
                    value={expenseText(shown.expense)}
                  />
                  <TooltipRow
                    name={t("settings.statistics.timedTurns")}
                    value={shown.turns}
                  />
                  <p className="mt-1.5 border-t border-content/10 pt-1.5 text-content/60">
                    {verdict(shown)}
                  </p>
                </ChartTooltip>
              )}
            </div>
          </>
        )}
        {missing > 0 && (
          <p className="pt-2 text-[11px] text-content/45">
            {t(
              expense === "cost"
                ? "settings.statistics.frontierMissingCost"
                : "settings.statistics.frontierMissing",
              { count: missing },
            )}
          </p>
        )}
      </div>
    </Section>
  );
}

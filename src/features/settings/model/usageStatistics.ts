import type { TurnMetrics } from "../../sessions/model/session";

export type UsageTurn = {
  id: string;
  at: number;
  provider: string;
  model: string | null;
  duration: number | null;
  metrics: TurnMetrics;
};

export type Rates = Record<string, { input: string; output: string }>;

export type UsageRange = "24h" | "7d" | "30d" | "365d";
const bucketCounts = { "24h": 24, "7d": 7, "30d": 30, "365d": 365 };
const hour = 60 * 60 * 1000;

export function rangeStart(end: Date, range: UsageRange) {
  if (range === "24h") return new Date(end.getTime() - 24 * hour);
  const start = new Date(end);
  start.setHours(0, 0, 0, 0);
  start.setDate(start.getDate() - bucketCounts[range] + 1);
  return start;
}

export function activityBuckets(start: Date, range: UsageRange) {
  const count = bucketCounts[range];
  return Array.from({ length: count }, (_, index) => {
    if (range === "24h") return start.getTime() + index * hour;
    const day = new Date(start);
    day.setDate(day.getDate() + index);
    return day.getTime();
  });
}

function totals() {
  return {
    input: 0,
    output: 0,
    reads: 0,
    eligible: 0,
    reported: 0,
    estimated: 0,
    turns: 0,
    priced: 0,
    /** Output of priced turns, the denominator for cost per unit of output. */
    pricedOutput: 0,
  };
}
export type UsageTotals = ReturnType<typeof totals>;

export function summarize(
  rows: UsageTurn[],
  end: Date,
  range: UsageRange,
  rates: Rates,
) {
  const since = rangeStart(end, range).getTime();
  const activity = new Map<number, UsageTotals>();
  const models = new Map<string, UsageTotals>();
  const modelActivity = new Map<string, UsageActivity>();
  /** Output tokens per second of every timed turn, by model. */
  const speeds = new Map<string, number[]>();
  const total = totals();
  // Forked transcripts retain the original user block and submission time.
  const unique = new Map(
    rows.map((row) => [JSON.stringify([row.id, row.at]), row]),
  );
  for (const row of unique.values()) {
    if (row.at < since || row.at > end.getTime()) continue;
    const m = row.metrics;
    const reads = m.cacheReadTokens ?? 0;
    const input =
      (m.inputTokens ?? 0) +
      (m.cacheWriteTokens ?? 0) +
      (row.provider === "codex" ? 0 : reads);
    const output = m.outputTokens ?? 0;
    const key = JSON.stringify([row.provider, row.model]);
    const rate = rates[key];
    const estimated =
      rate &&
      row.model &&
      [rate.input, rate.output].every(
        (v) =>
          typeof v === "string" &&
          v.trim() &&
          Number.isFinite(Number(v)) &&
          Number(v) >= 0,
      )
        ? (input * Number(rate.input) + output * Number(rate.output)) / 1e6
        : null;
    const cost = m.costUsd ?? estimated;
    const model = models.get(key) ?? totals();
    models.set(key, model);
    const bucket =
      range === "24h"
        ? since + Math.min(23, Math.floor((row.at - since) / hour)) * hour
        : new Date(row.at).setHours(0, 0, 0, 0);
    const period = activity.get(bucket) ?? totals();
    activity.set(bucket, period);
    const timeline = modelActivity.get(key) ?? new Map<number, UsageTotals>();
    modelActivity.set(key, timeline);
    const modelPeriod = timeline.get(bucket) ?? totals();
    timeline.set(bucket, modelPeriod);
    for (const item of [model, total, period, modelPeriod]) {
      item.input += input;
      item.output += output;
      item.turns++;
      if (m.cacheHitPercent != null || reads > 0) {
        item.eligible += input;
        item.reads += reads;
      }
      if (cost != null) {
        item.priced++;
        item.pricedOutput += output;
        if (m.costUsd != null) item.reported += cost;
        else item.estimated += cost;
      }
    }
    if (row.duration != null && row.duration > 0 && output > 0) {
      const samples = speeds.get(key) ?? [];
      speeds.set(key, samples);
      samples.push(output / (row.duration / 1000));
    }
  }
  return { total, activity, models, modelActivity, speeds };
}

export type UsageMetric = "input" | "output" | "cache" | "cost";
export function bucketValue(
  bucket: UsageTotals | undefined,
  metric: UsageMetric,
) {
  if (metric === "cache")
    return bucket?.eligible ? (100 * bucket.reads) / bucket.eligible : null;
  if (!bucket) return 0;
  if (metric === "cost")
    return bucket.priced ? bucket.reported + bucket.estimated : null;
  return bucket[metric];
}
export type UsageActivity = Map<number, UsageTotals>;

function quantile(sorted: number[], q: number) {
  const at = (sorted.length - 1) * q;
  const low = Math.floor(at);
  const high = Math.ceil(at);
  return sorted[low] + (sorted[high] - sorted[low]) * (at - low);
}

/**
 * How a model ran here, with the size of the task divided out. Per-turn cost
 * and duration mostly restate how much was asked of the model, so both figures
 * are taken per unit of output instead.
 */
export type ModelEfficiency = {
  key: string;
  provider: string;
  model: string;
  /** Timed turns behind the speed figures. */
  turns: number;
  /** Median output tokens per second of a turn, tool time included. */
  speed: number;
  speedLow: number;
  speedHigh: number;
  /** USD per thousand output tokens over priced turns. */
  cost: number | null;
  /** Input tokens read for each output token. */
  load: number | null;
};

export function modelEfficiency(
  models: Map<string, UsageTotals>,
  speeds: Map<string, number[]>,
): ModelEfficiency[] {
  const result: ModelEfficiency[] = [];
  for (const [key, samples] of speeds) {
    const [provider, model] = JSON.parse(key) as [string, string | null];
    const usage = models.get(key);
    if (!model || !usage) continue;
    const sorted = [...samples].sort((a, b) => a - b);
    result.push({
      key,
      provider,
      model,
      turns: sorted.length,
      speed: quantile(sorted, 0.5),
      speedLow: quantile(sorted, 0.25),
      speedHigh: quantile(sorted, 0.75),
      cost: usage.pricedOutput
        ? ((usage.reported + usage.estimated) / usage.pricedOutput) * 1000
        : null,
      load: usage.output ? usage.input / usage.output : null,
    });
  }
  return result;
}

export type Expense = "cost" | "load";
/** Fewer timed turns than this is too little to rank a model on. */
export const FRONTIER_MIN_TURNS = 3;
/** A lead smaller than this ratio is within the noise of a few dozen turns. */
export const FRONTIER_MARGIN = 1.1;

export type FrontierPoint = ModelEfficiency & {
  expense: number;
  /**
   * `frontier`: no ranked model is at least as fast and as lean.
   * `near`: one is, but by less than the margin on both counts.
   * `beaten`: one is, clearly. `sparse`: too few turns to rank either way.
   */
  status: "frontier" | "near" | "beaten" | "sparse";
  /** The model with the largest lead over this one, when any leads on both. */
  rival: ModelEfficiency | null;
};

/**
 * Faster is better and a lower expense is better. Sorted by expense, so the
 * `frontier` points trace the staircase from lean and slow to costly and fast.
 */
export function efficiencyFrontier(
  points: ModelEfficiency[],
  expense: Expense,
): FrontierPoint[] {
  const placed = points
    .map((point) => ({ point, expense: point[expense] }))
    .filter(
      (entry): entry is { point: ModelEfficiency; expense: number } =>
        entry.expense != null && entry.expense > 0,
    );
  const ranked = placed.filter(
    ({ point }) => point.turns >= FRONTIER_MIN_TURNS,
  );
  return placed
    .map(({ point, expense: own }): FrontierPoint => {
      if (point.turns < FRONTIER_MIN_TURNS)
        return { ...point, expense: own, status: "sparse", rival: null };
      let rival: ModelEfficiency | null = null;
      let lead = 0;
      for (const other of ranked) {
        if (
          other.point === point ||
          other.expense > own ||
          other.point.speed < point.speed ||
          (other.expense === own && other.point.speed === point.speed)
        )
          continue;
        const by = Math.max(
          other.point.speed / point.speed,
          own / other.expense,
        );
        if (by > lead) {
          lead = by;
          rival = other.point;
        }
      }
      return {
        ...point,
        expense: own,
        status: !rival
          ? "frontier"
          : lead >= FRONTIER_MARGIN
            ? "beaten"
            : "near",
        rival,
      };
    })
    .sort((a, b) => a.expense - b.expense || b.speed - a.speed);
}

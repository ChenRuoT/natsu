import { describe, expect, it } from "vitest";
import { linearScale, logScale, positiveScale } from "./chartScale";
import {
  bucketValue,
  efficiencyFrontier,
  modelEfficiency,
  rangeStart,
  activityBuckets,
  summarize,
  type ModelEfficiency,
  type UsageTurn,
} from "./usageStatistics";

describe("usage statistics", () => {
  const turn: UsageTurn = {
    id: "a",
    at: 10,
    provider: "codex",
    model: "m",
    duration: 2000,
    metrics: {
      inputTokens: 100,
      cacheReadTokens: 30,
      outputTokens: 10,
      cacheHitPercent: 30,
    },
  };
  it("weights reported cache reads and counts shared fork history once", () => {
    const rows = [
      turn,
      turn,
      {
        ...turn,
        id: "b",
        provider: "claude",
        metrics: {
          inputTokens: 50,
          cacheReadTokens: 30,
          cacheWriteTokens: 20,
          cacheHitPercent: 30,
        },
      },
      { ...turn, id: "c", metrics: { inputTokens: 500 } },
      { ...turn, id: "old", at: 1 },
    ];
    expect(summarize(rows, new Date(86400005), "24h", {}).total).toMatchObject({
      input: 700,
      output: 10,
      turns: 3,
      eligible: 200,
      reads: 60,
      priced: 0,
    });
  });
  it("uses an explicit zero cost before an estimate and prices only complete rates", () => {
    const rows = [
      turn,
      { ...turn, id: "b", metrics: { ...turn.metrics, costUsd: 0 } },
    ];
    const key = JSON.stringify(["codex", "m"]);
    expect(
      summarize(rows, new Date(86400000), "24h", {
        [key]: { input: "1", output: "10" },
      }).total,
    ).toMatchObject({
      estimated: 0.0002,
      reported: 0,
      priced: 2,
      pricedOutput: 20,
    });
    expect(
      summarize(rows, new Date(86400000), "24h", {
        [key]: { input: "", output: "10" },
      }).total.priced,
    ).toBe(1);
  });
  it("uses the same weighted cache denominator and known costs in each chart bucket", () => {
    const rows = [
      turn,
      {
        ...turn,
        id: "b",
        metrics: {
          inputTokens: 900,
          cacheReadTokens: 0,
          cacheHitPercent: 0,
          costUsd: 0.05,
        },
      },
    ];
    const { activity } = summarize(rows, new Date(86400000), "24h", {});
    const bucket = activity.get(0);
    expect(bucketValue(bucket, "cache")).toBe(3);
    expect(bucketValue(bucket, "input")).toBe(1000);
    expect(bucketValue(bucket, "output")).toBe(10);
    expect(bucketValue(bucket, "cost")).toBe(0.05);
    expect(bucketValue(undefined, "cache")).toBeNull();
    const unpriced = summarize(
      [turn],
      new Date(86400000),
      "24h",
      {},
    ).activity.get(0);
    expect(bucketValue(unpriced, "cost")).toBeNull();
  });

  it("uses 24 elapsed hours and includes both window endpoints", () => {
    const end = new Date(2026, 0, 1, 15, 30);
    const start = rangeStart(end, "24h");
    const hour = 3600000;
    expect(end.getTime() - start.getTime()).toBe(24 * hour);
    const buckets = activityBuckets(start, "24h");
    const rows = [-1, 0, hour, 24 * hour, 24 * hour + 1].map((offset) => ({
      ...turn,
      at: start.getTime() + offset,
    }));
    expect(buckets).toHaveLength(24);
    expect([...summarize(rows, end, "24h", {}).activity.keys()]).toEqual([
      buckets[0],
      buckets[1],
      buckets[23],
    ]);
  });

  it.each([
    ["7d", 7],
    ["30d", 30],
    ["365d", 365],
  ] as const)(
    "includes today and exactly %s of calendar dates",
    (range, count) => {
      const end = new Date(2024, 2, 1, 15);
      const start = rangeStart(end, range);
      const buckets = activityBuckets(start, range);
      expect(buckets).toHaveLength(count);
      expect(start).toEqual(new Date(2024, 2, 2 - count));
      expect(buckets[count - 1]).toBe(new Date(2024, 2, 1).getTime());
      const rows = [
        start.getTime() - 1,
        start.getTime(),
        end.getTime(),
        end.getTime() + 1,
      ].map((at) => ({ ...turn, at }));
      expect([...summarize(rows, end, range, {}).activity.keys()]).toEqual([
        buckets[0],
        buckets[count - 1],
      ]);
    },
  );

  it("measures speed and expense per unit of output, whatever the turn size", () => {
    const day = new Date(86400000);
    const sized = (id: string, scale: number, seconds: number): UsageTurn => ({
      ...turn,
      id,
      duration: seconds * 1000,
      metrics: {
        inputTokens: 400 * scale,
        outputTokens: 10 * scale,
        costUsd: 0.002 * scale,
      },
    });
    const { models, speeds } = summarize(
      [
        sized("small", 1, 1),
        sized("large", 100, 50),
        sized("slow", 10, 20),
        // Neither an untimed turn nor one without output has a speed.
        { ...sized("untimed", 1, 1), duration: null },
        { ...turn, id: "silent", metrics: { inputTokens: 5 } },
      ],
      day,
      "24h",
      {},
    );
    expect(modelEfficiency(models, speeds)).toEqual([
      {
        key: JSON.stringify(["codex", "m"]),
        provider: "codex",
        model: "m",
        turns: 3,
        speed: 10,
        speedLow: 7.5,
        speedHigh: 15,
        cost: 0.2,
        load: (400 * 112 + 5) / (10 * 112),
      },
    ]);
    const unnamed = summarize([{ ...turn, model: null }], day, "24h", {});
    expect(modelEfficiency(unnamed.models, unnamed.speeds)).toEqual([]);
  });

  it("ranks a model as beaten only by a clear lead on speed or expense", () => {
    const model = (
      name: string,
      speed: number,
      cost: number | null,
      turns = 10,
    ): ModelEfficiency => ({
      key: name,
      provider: "p",
      model: name,
      turns,
      speed,
      speedLow: speed,
      speedHigh: speed,
      cost,
      load: 100,
    });
    const points = efficiencyFrontier(
      [
        model("quick", 40, 0.4),
        model("lean", 20, 0.1),
        model("beaten", 15, 0.3),
        model("close", 38, 0.42),
        model("sparse", 90, 0.01, 2),
        model("unpriced", 50, null),
      ],
      "cost",
    );
    expect(points.map((p) => [p.model, p.status, p.rival?.model])).toEqual([
      ["sparse", "sparse", undefined],
      ["lean", "frontier", undefined],
      ["beaten", "beaten", "lean"],
      ["quick", "frontier", undefined],
      ["close", "near", "quick"],
    ]);
    // Every model reads the same input per output, so only speed separates them.
    expect(
      efficiencyFrontier([model("a", 20, null), model("b", 30, null)], "load")
        .filter((p) => p.status === "frontier")
        .map((p) => p.model),
    ).toEqual(["b"]);
  });

  it("builds round axis ticks that cover the data", () => {
    expect(linearScale(0, 103365472, 3).ticks).toEqual([0, 5e7, 1e8, 1.5e8]);
    expect(linearScale(16.2, 33.9).ticks).toEqual([15, 20, 25, 30, 35]);
    expect(linearScale(0, 0).ticks.length).toBeGreaterThan(1);
    const log = logScale(0.012, 0.9);
    expect(log.ticks).toEqual([0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1]);
    expect(log.at(0.01)).toBe(0);
    expect(log.at(1)).toBeCloseTo(1);
    expect(positiveScale(100, 500).ticks).toEqual([100, 200, 300, 400, 500]);
    expect(positiveScale(2, 300).ticks).toEqual([
      2, 5, 10, 20, 50, 100, 200, 500,
    ]);
  });
});

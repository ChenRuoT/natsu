import { expect, test } from "@playwright/test";

test("statistics opens from the rail and prices a saved turn", async ({
  page,
}) => {
  test.setTimeout(120_000);
  await page.goto("/tests/browser/workspace-performance.html", {
    waitUntil: "domcontentloaded",
  });
  await page
    .getByRole("button", { name: "Statistics (WIP)", exact: true })
    .first()
    .waitFor();
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const base = api.invoke;
    api.invoke = (cmd, args) =>
      cmd === "session_usage_turns"
        ? Promise.resolve([
            {
              id: "turn",
              at: Date.now() - 60000,
              provider: "codex",
              model: "fixture",
              duration: 2000,
              metrics: {
                inputTokens: 1e6,
                cacheReadTokens: 5e5,
                cacheHitPercent: 50,
                outputTokens: 100,
              },
            },
          ])
        : base(cmd, args);
  });
  await page
    .getByRole("button", { name: "Statistics (WIP)", exact: true })
    .first()
    .click();
  await expect(page.getByText("50.0%", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Estimate missing costs" }).click();
  await page.getByLabel("codex fixture input rate").fill("2");
  await page.getByLabel("codex fixture output rate").fill("0");
  await expect(page.getByText("1 of 1 turns priced")).toBeVisible();

  const chart = page.getByRole("region", { name: "Usage activity" });
  const trend = chart.getByRole("radio", { name: "Trend", exact: true });
  const heat = chart.getByRole("radio", { name: "Heatmap", exact: true });
  const cells = chart.locator('[data-chart-plot] div[role="img"]');
  // The newest bucket holds the fixture turn.
  const hoverNewest = async () => {
    const plot = chart.locator("[data-chart-hit]");
    const bounds = (await plot.boundingBox())!;
    await plot.hover({ position: { x: bounds.width - 0.5, y: 20 } });
  };
  for (const [name, count] of [
    ["24 hours", 24],
    ["7 days", 7],
    ["30 days", 30],
    ["365 days", 365],
  ] as const) {
    const range = page.getByRole("radio", { name, exact: true });
    await range.click();
    await expect(range).toHaveAttribute("aria-checked", "true");
    if (name !== "365 days") {
      await expect(trend).toHaveAttribute("aria-checked", "true");
      await expect(
        chart.getByRole("img", { name: "Input tokens" }),
      ).toBeVisible();
      await expect(chart.locator("[data-mark]")).toHaveCount(1);
      await hoverNewest();
      await expect(chart.getByRole("tooltip")).toContainText("fixture");
      await expect(chart.getByRole("tooltip")).toContainText("1M");
      await heat.click();
    } else {
      await expect(heat).toHaveAttribute("aria-checked", "true");
    }
    await expect(cells).toHaveCount(count);
  }
  await expect(chart.getByText("Mon", { exact: true })).toBeVisible();
  await expect(chart.getByText("Wed", { exact: true })).toBeVisible();
  await expect(chart.getByText("Fri", { exact: true })).toBeVisible();
  await cells.first().hover();
  await expect(chart.getByRole("tooltip")).toHaveText(
    (await cells.first().getAttribute("aria-label"))!,
  );
  const [first, nextWeek] = await Promise.all([
    cells.first().boundingBox(),
    cells.nth(7).boundingBox(),
  ]);
  expect(nextWeek!.y).toBe(first!.y);
  expect(nextWeek!.x).toBeGreaterThan(first!.x);
  for (const [name, suffix] of [
    ["Turn cost", "$2.00"],
    ["Cache hit rate", "50%"],
  ] as const) {
    const tab = chart.getByRole("tab", { name });
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
    await expect(chart.locator(`div[aria-label$="${suffix}"]`)).toHaveCount(1);
    await trend.click();
    await expect(chart.getByRole("img", { name, exact: true })).toBeVisible();
    await expect(chart.locator("[data-mark]")).toHaveCount(1);
    await hoverNewest();
    await expect(chart.getByRole("tooltip")).toContainText(suffix);
    await heat.click();
  }

  // One turn is too little to rank a model, so it is drawn but not judged.
  const frontier = page.getByRole("region", { name: "Efficiency frontier" });
  await expect(
    frontier.getByRole("group", {
      name: "Output speed against the expense of each unit of output",
    }),
  ).toBeVisible();
  const point = frontier.locator("[data-frontier-point]");
  await expect(point).toHaveCount(1);
  await expect(point).toHaveAttribute("data-frontier-point", "sparse");
  await expect(point).toHaveAttribute(
    "aria-label",
    "Codex / fixture · 50 tokens/s · $20 per 1K output tokens · Too few timed turns to compare.",
  );
  await point.focus();
  await expect(frontier.getByRole("tooltip")).toContainText("fixture");
  await frontier.getByRole("radio", { name: "Tokens", exact: true }).click();
  await expect(point).toHaveAttribute(
    "aria-label",
    /10,000 input tokens per output token/,
  );
});

test("provider and model selection scope the chart, model table and frontier", async ({
  page,
}) => {
  await page.goto("/tests/browser/usage-preview.html?range=30d");
  const filter = page.getByRole("radiogroup", { name: "提供方", exact: true });
  const chart = page.getByRole("region", { name: "用量趋势" });
  const frontier = page.getByRole("region", { name: "效率前沿" });
  const rows = page.locator("tbody tr");
  const marks = chart.locator("[data-mark]");
  const fills = () =>
    marks.evaluateAll((nodes) => [
      ...new Set(nodes.map((node) => getComputedStyle(node).fill)),
    ]);
  await expect(rows).toHaveCount(3);
  await expect(frontier.locator("[data-frontier-point]")).toHaveCount(3);

  // Volume is drawn in one colour, and cost in another.
  const volume = await fills();
  expect(volume).toHaveLength(1);
  const all = await marks.count();
  await chart.getByRole("tab", { name: /回合费用/ }).click();
  const cost = await fills();
  expect(cost).toHaveLength(1);
  expect(cost).not.toEqual(volume);
  await chart.getByRole("tab", { name: /输入 tokens/ }).click();

  // A selected model is picked out of the totals without recolouring them.
  const model = page.getByRole("button", { name: /codex-demo/ });
  await model.click();
  await expect(model).toHaveAttribute("aria-pressed", "true");
  await expect(chart).toContainText("codex-demo");
  expect(await marks.count()).toBeLessThan(all);
  expect(await fills()).toEqual(volume);
  const hit = chart.locator("[data-chart-hit]");
  const bounds = (await hit.boundingBox())!;
  await hit.hover({ position: { x: bounds.width - 0.5, y: 20 } });
  await expect(chart.getByRole("tooltip")).toBeVisible();
  await page.keyboard.press("Escape");

  for (const [provider, name] of [
    ["Codex", "codex-demo"],
    ["Claude Code", "sonnet-demo"],
  ]) {
    await filter.getByRole("radio", { name: provider, exact: true }).click();
    await expect(rows).toHaveCount(1);
    await expect(rows).toContainText(name);
    await expect(rows.getByRole("progressbar")).toHaveAttribute(
      "aria-valuenow",
      "100",
    );
    const points = frontier.locator("[data-frontier-point]");
    await expect(points).toHaveCount(1);
    await expect(points).toHaveAttribute("aria-label", new RegExp(name));
  }
  // The emphasised model left with its provider.
  await expect(page.getByRole("button", { pressed: true })).toHaveCount(0);
  await filter.getByRole("radio", { name: "全部提供方" }).click();
  await expect(rows).toHaveCount(3);
  expect(await marks.count()).toBeLessThan(all);
});

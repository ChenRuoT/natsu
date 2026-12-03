import { expect, test } from "@playwright/test";

// Rendered rect of the open Models flyout, which hangs off the Model row.
async function openModelFlyout(
  page: import("@playwright/test").Page,
  query = "",
) {
  await page.goto(`/tests/browser/model-picker.html${query}`);
  await page.getByRole("button", { name: /Sonnet|Grok/ }).first().click();
  if (query.includes("effort")) {
    // Reach Model the way a pointer does, through the Effort row above it.
    await page.getByRole("menuitem", { name: /^Effort/ }).hover();
    await page.waitForTimeout(200);
  }
  await page.getByRole("menuitem", { name: /^Model/ }).hover();
  const flyout = page.getByRole("dialog", { name: "Models" });
  await expect(flyout).toBeVisible();
  // Let the entrance animation and any re-measure settle.
  await page.waitForTimeout(400);
  const box = await flyout.boundingBox();
  if (!box) throw new Error("flyout has no box");
  return box;
}

for (const [name, query, height] of [
  ["bottom-pinned", "", 800],
  ["top-floating", "?top=1", 800],
  ["bottom-pinned-short", "", 560],
  ["bottom-pinned-shorter", "", 480],
  ["bottom-pinned-tiny", "", 360],
  ["effort-bottom-pinned", "?effort=1", 800],
  ["effort-bottom-pinned-short", "?effort=1", 560],
  ["effort-bottom-pinned-shorter", "?effort=1", 480],
] as const) {
  test(`model flyout keeps its full height when ${name}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width: 1000, height });
    const box = await openModelFlyout(page, query);
    await page.screenshot({ path: testInfo.outputPath(`${name}.png`) });
    const viewport = page.viewportSize()!;
    // The flyout is a fixed-height list; it must neither shrink nor leave the
    // window.
    expect(box.height).toBeGreaterThan(Math.min(400, height - 20));
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.y + box.height).toBeLessThanOrEqual(viewport.height);
  });
}

// A flyout squeezed by a short window used to measure itself small and stay
// that way, hanging from the Model row down to the window's edge.
test("model flyout recovers its height when the window grows", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1000, height: 300 });
  await openModelFlyout(page, "");
  await page.setViewportSize({ width: 1000, height: 800 });
  await page.waitForTimeout(400);
  const box = (await page
    .getByRole("dialog", { name: "Models" })
    .boundingBox())!;
  expect(box.height).toBeGreaterThan(400);
  expect(box.y + box.height).toBeLessThanOrEqual(800);
});

// Opens at full height, is squeezed by a later re-placement, then recovers.
test("model flyout survives shrinking and regrowing the window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1000, height: 800 });
  const opened = await openModelFlyout(page, "?effort=1");
  expect(opened.height).toBeGreaterThan(400);
  const flyout = page.getByRole("dialog", { name: "Models" });
  await page.setViewportSize({ width: 1000, height: 300 });
  await page.waitForTimeout(400);
  expect((await flyout.boundingBox())!.height).toBeLessThan(300);
  await page.setViewportSize({ width: 1000, height: 800 });
  await page.waitForTimeout(400);
  const box = (await flyout.boundingBox())!;
  expect(box.height).toBeGreaterThan(400);
  expect(box.y + box.height).toBeLessThanOrEqual(800);
});

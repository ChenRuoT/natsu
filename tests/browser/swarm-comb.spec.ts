import { test, expect, type Page } from "@playwright/test";

// Fake timers keep a replayed burst on screen until the test moves time on.
async function replay(page: Page) {
  await page.clock.install();
  await page.goto("/tests/browser/swarm-comb.html", {
    waitUntil: "domcontentloaded",
  });
  await expect(page.locator(".user-message-bubble")).toHaveCount(4);
  await page.clock.pauseAt(Date.now() + 20_000);
  await page.getByRole("button", { name: "Replay" }).click();
  await page.clock.runFor(60);
}

test("a Swarm turn plays its own burst and leaves Orchestrator's alone", async ({
  page,
}) => {
  await replay(page);
  const bubbles = page.locator(".user-message-bubble");
  for (const index of [0, 1, 2]) {
    const bubble = bubbles.nth(index);
    await expect(bubble.locator(".swarm-comb")).toHaveCount(1);
    await expect(bubble.locator(".orchestrator-constellation")).toHaveCount(0);
    // Where a cell rests, whatever moment of the burst this is.
    const comb = await bubble.locator(".swarm-comb").evaluate((el) => ({
      width: el.clientWidth,
      height: el.clientHeight,
      cells: Array.from(el.querySelectorAll<HTMLElement>(".swarm-cell")).map(
        (cell) => ({ x: cell.offsetLeft, y: cell.offsetTop }),
      ),
    }));
    expect(comb.cells.length).toBeGreaterThanOrEqual(3);
    for (const cell of comb.cells) {
      expect(cell.x).toBeGreaterThan(6);
      expect(cell.x).toBeLessThan(comb.width - 6);
      expect(cell.y).toBeGreaterThan(6);
      expect(cell.y).toBeLessThan(comb.height - 6);
    }
    expect(
      await bubble.locator(".swarm-post-head").count(),
    ).toBeGreaterThanOrEqual(comb.cells.length);
    // Every cell stirs cells around it.
    expect(await bubble.locator(".swarm-ripple").count()).toBeGreaterThan(
      comb.cells.length,
    );
  }
  const orchestrator = bubbles.nth(3);
  await expect(orchestrator.locator(".orchestrator-constellation")).toHaveCount(
    1,
  );
  await expect(orchestrator.locator(".swarm-comb")).toHaveCount(0);

  await page.clock.runFor(4000);
  await expect(page.locator(".swarm-comb")).toHaveCount(0);
  await expect(page.locator(".orchestrator-constellation")).toHaveCount(0);
});

test("the Swarm burst stays hidden when motion is reduced", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await replay(page);
  const comb = page.locator(".swarm-comb").first();
  await expect(comb).toHaveCount(1);
  await expect(comb).toBeHidden();
});

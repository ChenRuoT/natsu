import { test, expect } from "@playwright/test";

const noOverflow = (page: import("@playwright/test").Page, width: number) =>
  expect(page.evaluate(() => document.documentElement.scrollWidth)).resolves.toBeLessThanOrEqual(width);

test("post, filter by member, fold long posts and act on a narrow board", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });
  const board = page.getByRole("region", { name: "Swarm board" });
  await expect(board).toContainText("Turn 11/12");
  await expect(board).toContainText("1 working");
  await expect(board).toContainText("it wrote README.md");

  await board.getByRole("button", { name: /Show all/ }).click();
  await expect(board.getByRole("button", { name: "Show less" })).toBeVisible();

  await board.getByLabel("Recipient").selectOption("tests");
  await board.getByLabel("Post to the board").fill("Check the error types too.");
  await board.getByRole("button", { name: "Post", exact: true }).click();
  await expect(board.getByRole("region", { name: "Round 2" })).toContainText("Check the error types too.");

  const members = board.getByRole("navigation", { name: "Members" });
  await members.getByRole("button", { name: /^docs/ }).click();
  await expect(board.getByText("No posts from or to docs")).toBeVisible();
  await expect(board.getByRole("list")).toHaveCount(0);
  await members.getByRole("button", { name: /^docs/ }).click();
  await expect(board.getByRole("listitem")).toHaveCount(5);

  await board.getByRole("button", { name: "+20 turns" }).click();
  await expect(board).toContainText("Turn 11/32");
  await members.getByRole("button", { name: "Retire" }).first().click();
  await expect(members).toContainText("Retired");
  await noOverflow(page, 390);
});

test("rounds divide the board and @mentions of members lead to their posts", async ({ page }) => {
  await page.setViewportSize({ width: 560, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });
  const board = page.getByRole("region", { name: "Swarm board" });
  const round1 = board.getByRole("region", { name: "Round 1" });
  const round2 = board.getByRole("region", { name: "Round 2" });
  await expect(board.getByRole("region", { name: /^Round \d+$/ })).toHaveCount(2);
  await expect(round2).toContainText("1 post");
  await expect(board.locator('ol [role="separator"]')).toHaveCount(0);

  // Only members and the lead are links; paths, code and strangers are plain text.
  const link = (name: string) => board.getByRole("button", { name, exact: true });
  await expect(link("@tests")).toHaveCount(1);
  await expect(round1.getByText("@nobody")).not.toHaveClass(/swarm-mention/);
  await expect(round1.getByText("@types/node", { exact: false })).not.toHaveClass(/swarm-mention/);

  // @tests in post #2 leads to tests' reply, post #3.
  await link("@tests").click();
  await expect(board.locator("[data-post='3']")).toHaveAttribute("data-flash", "");
  await expect(board.locator("[data-post='3']")).toBeInViewport();
  // A member with no post is blue but not a link.
  await expect(board.getByText("@docs")).toHaveClass(/swarm-mention/);
  await expect(link("@docs")).toHaveCount(0);

  // A jump out of a filter that hides the target clears the filter.
  await board.getByRole("navigation", { name: "Members" }).getByRole("button", { name: /^tests/ }).click();
  await expect(board.locator("[data-post='4']")).toHaveCount(0);
  await board.getByRole("button", { name: "@lead", exact: true }).first().click();
  await expect(board.locator("[data-post='4']")).toHaveCount(1);
  await board.screenshot({ path: "test-results/swarm-board-rounds.png" });
});

test("the board puts posts beside members when the card is wide, and below when narrow", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });
  const board = page.getByRole("region", { name: "Swarm board" });
  const rect = (name: "Members" | "Round 1") =>
    board
      .getByRole(name === "Members" ? "navigation" : "region", { name })
      .evaluate((el) => {
        const { x, right, y, bottom } = el.getBoundingClientRect();
        return { x, right, y, bottom };
      });
  expect((await rect("Round 1")).x).toBeGreaterThanOrEqual((await rect("Members")).right - 1);
  await page.locator("[data-board]").evaluate((el) => {
    el.style.width = "350px";
  });
  expect((await rect("Round 1")).y).toBeGreaterThanOrEqual((await rect("Members")).bottom - 1);
  expect(await board.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("the plan card edits limits and briefs before a swarm starts", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });
  const card = page.getByLabel("Swarm", { exact: true }).first();
  await expect(card).toContainText("Swarm · Lead · Codex test");
  await expect(card).toContainText("2 members");
  await card.getByRole("radiogroup", { name: "Running at once" }).getByRole("radio", { name: "2" }).click();
  await card.getByRole("radiogroup", { name: "Turn budget" }).getByRole("radio", { name: "80" }).click();
  await card.getByRole("button", { name: "Details for tests" }).click();
  await expect(card).toContainText("Read-only");
  await expect(card).toContainText("Watches · api");
  await card.getByLabel("Brief for tests").fill("Review api and run the tests.");
  await expect(page.locator("[data-plan]")).toHaveText("2 at once · 80 turns · Review api and run the tests.");
  await expect(card.getByRole("button", { name: "Start swarm" })).toBeEnabled();
  await noOverflow(page, 390);
});

test("a swarm started under Full access says so instead of asking", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });
  const card = page.locator("[data-auto-card]").getByLabel("Swarm", { exact: true });
  await expect(card.locator("[data-swarm-auto-started]")).toContainText(
    "Started without confirmation: this thread is in Full access",
  );
  await expect(card).toContainText("Started automatically · Own checkout per writer");
  await expect(card.getByRole("button", { name: "Start swarm" })).toHaveCount(0);
  await expect(card.getByRole("radiogroup", { name: "Turn budget" })).toHaveCount(0);
  await noOverflow(page, 390);
});

test("proposal cards show preference snapshots, unavailable warnings, and stay immutable when settings change", async ({ page }) => {
  await page.setViewportSize({ width: 560, height: 900 });
  await page.goto("/tests/browser/swarm-board.html", { waitUntil: "domcontentloaded" });

  // Card without a preference snapshot renders no summary line.
  const plainCard = page.getByLabel("Swarm", { exact: true }).first();
  await expect(plainCard.locator("[data-swarm-preferences]")).toHaveCount(0);

  // Mixed snapshot shows available and unavailable entries and opens Settings.
  const mixedSummary = page.locator("[data-pref-card] [data-swarm-preferences]");
  await expect(mixedSummary).toContainText("Preferences");
  await expect(mixedSummary).toContainText("Decision Claude test");
  await expect(mixedSummary).toContainText("Investigation Codex test");
  await expect(mixedSummary).toContainText("Frontend Claude test");
  await expect(mixedSummary).toContainText("Backend Codex test");
  await expect(mixedSummary).toContainText("Execution cursor:legacy (unavailable)");
  await mixedSummary.getByRole("button", { name: "Open settings" }).click();
  await expect(page.locator("[data-opened-prefs]")).toHaveText("1");

  // Changing global preferences later does not alter an existing proposal snapshot.
  await page.locator("[data-mutate-global-prefs]").click();
  await expect(mixedSummary).toContainText("Decision Claude test");

  // Unavailable-only snapshot still renders the warning summary.
  const unavailableSummary = page.locator("[data-unavailable-card] [data-swarm-preferences]");
  await expect(unavailableSummary).toContainText("Execution cursor:legacy (unavailable)");
  await noOverflow(page, 560);

  // Verify zh-CN rendering as well.
  await page.goto("/tests/browser/swarm-board.html?lang=zh-CN", { waitUntil: "domcontentloaded" });
  const zhSummary = page.locator("[data-pref-card] [data-swarm-preferences]");
  await expect(zhSummary).toContainText("偏好");
  await expect(zhSummary).toContainText("决策 Claude test");
  await expect(zhSummary).toContainText("调查 Codex test");
  await expect(zhSummary).toContainText("前端 Claude test");
  await expect(zhSummary).toContainText("后端 Codex test");
  await expect(zhSummary).toContainText("执行 cursor:legacy (当前不可用)");
  await expect(zhSummary.getByRole("button", { name: "打开设置" })).toBeVisible();
});

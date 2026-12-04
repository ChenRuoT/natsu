import { test, expect } from "@playwright/test";

test("a physical Resume click reaches the paused run inside a draggable session card", async ({
  page,
}) => {
  await page.goto("/tests/browser/sidebar-resume.html", {
    waitUntil: "domcontentloaded",
  });
  await page.getByRole("button", { name: "Resume", exact: true }).click();
  await expect(page.locator("output")).toHaveText("1 resumes, 0 selections");
});

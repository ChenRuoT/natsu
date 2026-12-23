import { expect, test } from "@playwright/test";

test("Modal traps Tab/Shift+Tab, inerts #root, supports child popovers, and restores focus", async ({
  page,
}) => {
  await page.goto("/tests/browser/modal-focus.html");

  const openStandard = page.locator("[data-open-standard]");
  await openStandard.focus();
  await openStandard.click();

  const dialog = page.getByRole("dialog", { name: "Standard Modal" });
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAttribute("aria-modal", "true");

  // #root is inert while the modal is open.
  expect(
    await page.evaluate(() => Boolean(document.getElementById("root")?.inert)),
  ).toBe(true);

  // Focus starts inside the dialog (on the Close button).
  const closeButton = dialog.getByRole("button", { name: "Close" });
  await expect(closeButton).toBeFocused();

  // Shift+Tab from first focusable wraps to the last focusable (Confirm).
  await page.keyboard.press("Shift+Tab");
  await expect(dialog.locator("[data-confirm-action]")).toBeFocused();

  // Tab from last focusable wraps back to the first focusable (Close).
  await page.keyboard.press("Tab");
  await expect(closeButton).toBeFocused();

  // Open a child popover inside the modal.
  await dialog.locator("[data-open-popover]").click();
  const popover = page.locator("[data-dialog-popover]");
  await expect(popover).toBeVisible();
  expect(
    await popover.evaluate((el) => (el as HTMLElement).inert),
  ).toBe(false);

  // Escape closes the popover first, keeping the modal open.
  await page.keyboard.press("Escape");
  await expect(popover).toBeHidden();
  await expect(dialog).toBeVisible();

  // Second Escape closes the modal, clears #root inert, and restores focus.
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  expect(
    await page.evaluate(() => Boolean(document.getElementById("root")?.inert)),
  ).toBe(false);
  await expect(openStandard).toBeFocused();
});

test("minimalHeader + hideClose Modal receives initial focus and wraps Tab", async ({
  page,
}) => {
  await page.goto("/tests/browser/modal-focus.html");

  const openMinimal = page.locator("[data-open-minimal]");
  await openMinimal.focus();
  await openMinimal.click();

  const dialog = page.getByRole("dialog", { name: "Minimal Modal" });
  await expect(dialog).toBeVisible();
  await expect(dialog.locator("[data-minimal-first]")).toBeFocused();

  await page.keyboard.press("Tab");
  await expect(dialog.locator("[data-minimal-last]")).toBeFocused();

  await page.keyboard.press("Tab");
  await expect(dialog.locator("[data-minimal-first]")).toBeFocused();

  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(openMinimal).toBeFocused();
});

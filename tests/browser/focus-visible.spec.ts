import { expect, test, type Locator } from "@playwright/test";

async function readFocusOutline(locator: Locator) {
  return locator.evaluate((el) => {
    const style = getComputedStyle(el);
    return {
      matchesFocusVisible: el.matches(":focus-visible"),
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
      outlineOffset: style.outlineOffset,
    };
  });
}

test("UnifiedDiffView scrollable region shows an unclipped inset :focus-visible outline on keyboard focus", async ({
  page,
}) => {
  await page.goto("/tests/browser/unified-diff.html");
  const region = page.getByRole("region", {
    name: "Unified diff",
    exact: true,
  });
  await expect(region).toBeVisible();

  // Trigger keyboard modality, then focus the diff region via Tab/keyboard.
  await page.keyboard.press("Tab");
  await region.focus();

  const darkOutline = await readFocusOutline(region);
  expect(darkOutline.matchesFocusVisible).toBe(true);
  expect(darkOutline.outlineStyle).toBe("solid");
  expect(darkOutline.outlineWidth).toBe("2px");
  expect(darkOutline.outlineOffset).toBe("-2px");

  // Also verify in light theme.
  await page.evaluate(() =>
    (window as unknown as { useLightDiffTheme: () => void }).useLightDiffTheme(),
  );
  await page.keyboard.press("Tab");
  await region.focus();

  const lightOutline = await readFocusOutline(region);
  expect(lightOutline.matchesFocusVisible).toBe(true);
  expect(lightOutline.outlineStyle).toBe("solid");
  expect(lightOutline.outlineWidth).toBe("2px");
  expect(lightOutline.outlineOffset).toBe("-2px");
});

test("SwarmBoard Recipient select shows :focus-visible on Tab while mouse clicks on buttons stay clean", async ({
  page,
}) => {
  await page.goto("/tests/browser/swarm-board.html", {
    waitUntil: "domcontentloaded",
  });
  const board = page.getByRole("region", { name: "Swarm board" });
  const recipient = board.getByLabel("Recipient");
  await expect(recipient).toBeVisible();

  // Clicking a button with a mouse should not trigger :focus-visible.
  const showAll = board.getByRole("button", { name: /Show all/ });
  await showAll.click();
  const showLess = board.getByRole("button", { name: "Show less" });
  const afterClick = await readFocusOutline(showLess);
  expect(afterClick.matchesFocusVisible).toBe(false);

  // Keyboard navigation to the Recipient select should show the 2px outline.
  await page.keyboard.press("Tab");
  await recipient.focus();
  const selectOutline = await readFocusOutline(recipient);
  expect(selectOutline.matchesFocusVisible).toBe(true);
  expect(selectOutline.outlineStyle).toBe("solid");
  expect(selectOutline.outlineWidth).toBe("2px");
});

test("SettingsView opacity sliders and custom dropdown buttons show :focus-visible on keyboard navigation", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => {
    localStorage.setItem("natsu.insetLayout", "1");
    localStorage.setItem("natsu.colorScheme", "dark");
  });
  await page.goto("/tests/browser/workspace-performance.html");
  await expect(page.locator(".inset-shell")).toBeVisible({ timeout: 15_000 });

  const modifier = await page.evaluate(() =>
    /Mac|iPhone|iPad/.test(navigator.platform) ? "Meta" : "Control",
  );
  await page.keyboard.press(`${modifier}+,`);
  const appearanceBtn = page.getByRole("button", {
    name: "Appearance",
    exact: true,
  });
  await expect(appearanceBtn).toBeVisible({ timeout: 10_000 });
  await appearanceBtn.click();

  // Verify clicking a button does not show :focus-visible.
  expect((await readFocusOutline(appearanceBtn)).matchesFocusVisible).toBe(
    false,
  );

  // Verify the custom dropdown trigger button shows 2px :focus-visible outline.
  const themeDropdown = page.getByRole("button", {
    name: /^Workspace theme:/,
  });
  await expect(themeDropdown).toBeVisible();
  await page.keyboard.press("Tab");
  await themeDropdown.focus();
  const dropdownOutline = await readFocusOutline(themeDropdown);
  expect(dropdownOutline.matchesFocusVisible).toBe(true);
  expect(dropdownOutline.outlineStyle).toBe("solid");
  expect(dropdownOutline.outlineWidth).toBe("2px");

  // Switch to Classic layout to reveal the appearance color/opacity sliders.
  const classicRadio = page
    .getByRole("radiogroup", { name: "Layout" })
    .getByRole("radio", { name: "Classic" });
  await expect(classicRadio).toBeVisible();
  await classicRadio.click();

  // Verify .sidebar-opacity-slider range input shows 2px :focus-visible outline.
  const slider = page.locator("input.sidebar-opacity-slider").first();
  await expect(slider).toBeVisible();
  await slider.scrollIntoViewIfNeeded();
  await page.keyboard.press("Tab");
  await slider.focus();
  const sliderOutline = await readFocusOutline(slider);
  expect(sliderOutline.matchesFocusVisible).toBe(true);
  expect(sliderOutline.outlineStyle).toBe("solid");
  expect(sliderOutline.outlineWidth).toBe("2px");
  expect(sliderOutline.outlineOffset).toBe("4px");
});

import { expect, test, type Page } from "@playwright/test";

const project = "/fixture/hydrangea";

async function mockDesktop(
  page: Page,
  options: {
    existing?: boolean;
    withAgents?: boolean;
    importFails?: boolean;
    holdProviderPaths?: boolean;
  } = {},
) {
  await page.addInitScript(
    ({ existing, withAgents, importFails, holdProviderPaths, project }) => {
      if (existing) {
        localStorage.setItem(
          "natsu.recentProjects",
          JSON.stringify([{ path: project, openedAt: 1 }]),
        );
      }
      const calls: Array<{ command: string; args?: Record<string, unknown> }> =
        [];
      const session = {
        id: "recovered-session",
        cwd: project,
        harness: "codex",
        model: "gpt-5.4",
        modelSettings: {},
        runtimeMode: "supervised",
        providerSessionId: "existing-cli-thread",
        title: "Recovered fixture conversation",
        blocks: [
          { id: "user", role: "user", text: "Look at the project." },
          {
            id: "assistant",
            role: "assistant",
            text: "This message was restored.",
          },
        ],
        createdAt: 1,
        updatedAt: 2,
      };
      let imported = false;
      Object.assign(window, {
        __firstLaunchCalls: calls,
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
        __TAURI_INTERNALS__: {
          metadata: {
            currentWindow: { label: "main" },
            currentWebview: { label: "main", windowLabel: "main" },
          },
          transformCallback: () => 0,
          invoke: async (command: string, args?: Record<string, unknown>) => {
            calls.push({ command, args });
            if (command.startsWith("harness_resolve_")) {
              if (withAgents && /_(codex|claude)$/.test(command)) {
                return { path: "/fixture/provider" };
              }
              throw new Error("CLI not installed");
            }
            switch (command) {
              case "home_dir":
                return "/fixture";
              case "harness_runtime_binary_paths":
                if (holdProviderPaths) {
                  await new Promise<void>((resolve) =>
                    window.addEventListener(
                      "release-provider-paths",
                      () => resolve(),
                      { once: true },
                    ),
                  );
                }
                return {};
              case "set_window_glass_enabled":
                return false; // Windows supplies acrylic and lets the page tint it.
              case "first_launch_discover_projects":
                return [
                  {
                    path: project,
                    natsuSessions: 1,
                    codexSessions: 2,
                    claudeSessions: 1,
                  },
                  {
                    path: "/fixture/other",
                    natsuSessions: 0,
                    codexSessions: 1,
                    claudeSessions: 0,
                  },
                ];
              case "first_launch_import_sessions":
                if (importFails) throw new Error("Import unavailable");
                imported = true;
                return { imported: 3, existing: 0, skipped: 0 };
              case "session_list_by_project":
                return imported && args?.cwd === project ? [session] : [];
              case "session_get":
                return imported && args?.sessionId === session.id
                  ? session
                  : null;
              case "plugin:dialog|open":
                return "/fixture/manual";
              case "plugin:event|listen":
                return 0;
              case "plugin:window|is_maximized":
                return false;
              case "mobile_status":
                return { enabled: false };
              case "resource_usage":
                return { cpuPercent: 20, memoryPressure: 1 };
              case "session_checkpoint_status":
                return { files: [] };
              case "git_diff_stats":
                return { files: 0, additions: 0, deletions: 0 };
              case "git_branches":
              case "git_worktrees":
                throw new Error("Fixture folder is not a Git repository");
              case "control_load":
              case "get_agent_control_state":
              case "reminder_take_open":
              case "quick_composer_take":
              case "workspace_get_snapshot":
              case "take_window_transfer":
                return null;
              default:
                return [];
            }
          },
        },
      });
    },
    { ...options, project },
  );
}

test.use({ locale: "en-US", viewport: { width: 1000, height: 750 } });

async function watchSplashMotion(page: Page) {
  await page.addInitScript(() => {
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args: Parameters<typeof animate>) {
      if (this.matches("#boot-splash img")) {
        document.documentElement.dataset.bootLogoAnimated = "1";
      }
      return animate.apply(this, args);
    };
  });
}

function backgroundAlpha(element: Element) {
  const context = document.createElement("canvas").getContext("2d")!;
  context.fillStyle = getComputedStyle(element).backgroundColor;
  context.fillRect(0, 0, 1, 1);
  return context.getImageData(0, 0, 1, 1).data[3];
}

function readGarden(canvas: HTMLCanvasElement) {
  const { width, height } = canvas;
  const pitch = Number(canvas.dataset.pitch);
  const half = (pitch - Number(canvas.dataset.gutter)) >> 1;
  const pixels = canvas
    .getContext("2d")!
    .getImageData(0, 0, width, height).data;
  const columns = width / pitch;
  const rows = height / pitch;
  let fixedLattice = true;
  let lights = "";
  // Average red minus blue of the lit cells in two opposite corners.
  const warmth = { lowerLeft: 0, upperRight: 0 };
  const lit = { lowerLeft: 0, upperRight: 0 };
  for (let row = 0; row < rows; row++) {
    for (let col = 0; col < columns; col++) {
      const x = col * pitch;
      const y = row * pitch;
      const face = ((y + half) * width + x + half) * 4;
      const alpha = pixels[face + 3];
      // Every cell is present, and no light spills into the gutters.
      if (
        alpha === 0 ||
        pixels[((y + half) * width + x + pitch - 1) * 4 + 3] !== 0 ||
        pixels[((y + pitch - 1) * width + x + half) * 4 + 3] !== 0
      ) {
        fixedLattice = false;
      }
      lights += alpha > 160 ? "1" : alpha < 96 ? "0" : ".";
      if (alpha <= 160) continue;
      const corner =
        col < columns / 3 && row > rows / 2
          ? "lowerLeft"
          : col > (columns * 2) / 3 && row < rows / 2
            ? "upperRight"
            : null;
      if (!corner) continue;
      warmth[corner] += pixels[face] - pixels[face + 2];
      lit[corner]++;
    }
  }
  warmth.lowerLeft /= lit.lowerLeft;
  warmth.upperRight /= lit.upperRight;
  return {
    fixedLattice,
    lights,
    bloom: lights.split("1").length - 1,
    warmth,
  };
}

function gardenImage(canvas: HTMLCanvasElement) {
  return canvas.toDataURL();
}

test("uses glass behind the boot logo and lets the user pause the pixel garden", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "platform", { value: "Win32" });
  });
  await mockDesktop(page, { holdProviderPaths: true });
  let releaseMain = () => {};
  const mainReady = new Promise<void>((resolve) => {
    releaseMain = resolve;
  });
  await page.route("**/src/main.tsx", async (route) => {
    await mainReady;
    await route.continue();
  });
  await page.goto("/", { waitUntil: "commit" });
  const splash = page.locator("#boot-splash");
  const root = page.locator("html");
  try {
    await expect(splash).toHaveCSS("background-color", "rgb(64, 64, 64)");
    await expect(root).toHaveCSS("--sidebar-opacity", "0.3");
  } finally {
    releaseMain();
  }
  // The module script applies the window material. Keep provider discovery held
  // while the browser loads that script and its imports on a cold dev server.
  await page.waitForLoadState("domcontentloaded");
  await expect(root).toHaveClass(/has-native-glass/);
  await expect
    .poll(async () => (await splash.evaluate(backgroundAlpha)) / 255)
    .toBeCloseTo(0.3, 2);
  expect(
    await page.evaluate(() => Reflect.get(window, "__firstLaunchCalls")),
  ).toContainEqual({
    command: "set_window_background_blur",
    args: { radius: 15 },
  });
  await expect(page.locator("[data-first-launch-panel]")).toHaveCount(0);
  await page.evaluate(() =>
    window.dispatchEvent(new Event("release-provider-paths")),
  );
  await expect(page.locator("[data-first-launch-panel]")).toBeVisible({
    timeout: 15_000,
  });
  await expect(splash).toHaveCount(0);
  await expect
    .poll(() => page.locator(".first-launch").evaluate(backgroundAlpha))
    .toBeLessThan(255);
  const pane = page.locator(".first-launch-glass");
  expect((await pane.evaluate(backgroundAlpha)) / 255).toBeCloseTo(0.3, 2);
  await expect(pane).toHaveCSS("backdrop-filter", "blur(15px)");
  const garden = page.locator(".first-launch-garden canvas");
  // The garden blooms in after the page appears. Wait for the grown beds.
  await expect
    .poll(async () => (await garden.evaluate(readGarden)).bloom, {
      timeout: 15_000,
    })
    .toBeGreaterThan(400);
  const initial = await garden.evaluate(readGarden);
  expect(initial.fixedLattice).toBe(true);
  // Glacier blue gathers in the lower left and mist pink in the upper right.
  expect(initial.warmth.lowerLeft).toBeLessThan(-40);
  expect(initial.warmth.upperRight).toBeGreaterThan(
    initial.warmth.lowerLeft + 60,
  );
  await expect
    .poll(
      async () => {
        const next = await garden.evaluate(readGarden);
        const cells = Array.from(next.lights);
        return {
          fixedLattice: next.fixedLattice,
          turnedOn: cells.some(
            (state, i) => state === "1" && initial.lights[i] === "0",
          ),
          turnedOff: cells.some(
            (state, i) => state === "0" && initial.lights[i] === "1",
          ),
        };
      },
      { timeout: 15_000 },
    )
    .toEqual({ fixedLattice: true, turnedOn: true, turnedOff: true });
  // In the open lattice above the panel, the cell under the pointer shines
  // and one six cells away stays unlit.
  const glowAt = (x: number, y: number) =>
    garden.evaluate(
      (canvas, [x, y]) =>
        canvas.getContext("2d")!.getImageData(x, y, 1, 1).data[3],
      [x, y],
    );
  await expect.poll(() => glowAt(696, 141)).toBeLessThan(96);
  await page.mouse.move(696, 141);
  await expect.poll(() => glowAt(696, 141)).toBeGreaterThan(235);
  await expect.poll(() => glowAt(606, 141)).toBeLessThan(96);
  await page.mouse.move(640, 400);
  await expect.poll(() => glowAt(696, 141)).toBeLessThan(96);
  await page.getByRole("button", { name: "Pause flower animation" }).click();
  const paused = await garden.evaluate(gardenImage);
  await page.getByLabel("Language").selectOption("zh-CN");
  await page.screenshot({ path: testInfo.outputPath("hydrangea-dark.png") });
  await page.getByLabel("配色模式").selectOption("light");
  await expect(page.locator("html")).not.toHaveClass(/has-native-glass/);
  await expect
    .poll(() => page.locator(".first-launch").evaluate(backgroundAlpha))
    .toBe(255);
  expect(await pane.evaluate(backgroundAlpha)).toBeLessThan(255);
  await page.screenshot({ path: testInfo.outputPath("hydrangea-light.png") });
  expect(await garden.evaluate(gardenImage)).toBe(paused);
  await page.getByRole("button", { name: "播放绣球花动画" }).click();
  await expect
    .poll(async () => (await garden.evaluate(gardenImage)) !== paused)
    .toBe(true);
});

test("animates into setup, persists preferences, and imports only checked projects", async ({
  page,
}, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.stack ?? error.message));
  await mockDesktop(page, { withAgents: true });
  await watchSplashMotion(page);
  await page.goto("/");
  await expect(page.locator("#boot-splash")).toHaveCount(0, {
    timeout: 15_000,
  });
  await expect(page.locator("html")).toHaveAttribute(
    "data-boot-logo-animated",
    "1",
  );

  await expect(
    page.getByRole("heading", { name: "Make it yours" }),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("startup-appearance.png"),
  });
  await page.getByLabel("Language").selectOption("zh-CN");
  await expect(page.getByRole("heading", { name: "设置界面" })).toBeVisible();
  await page.getByLabel("语言").selectOption("en");
  await page.getByLabel("Interface font").selectOption("serif");
  await page.getByLabel("Color mode").selectOption("light");
  await page.getByRole("button", { name: "Violet", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-ui-font", "serif");
  await expect(page.locator("html")).toHaveClass(/theme-light/);

  await page.getByRole("button", { name: "Continue" }).click();
  await expect(
    page.getByRole("checkbox", { name: "Codex", exact: true }),
  ).toBeChecked();
  await page
    .getByRole("checkbox", { name: "Claude Code", exact: true })
    .uncheck();
  await page.screenshot({ path: testInfo.outputPath("startup-agents.png") });
  await page.getByRole("button", { name: "Continue" }).click();
  const recovered = page.getByRole("checkbox", { name: /^hydrangea/ });
  await expect(recovered).not.toBeChecked();
  await page.getByRole("button", { name: "Choose folders…" }).click();
  await expect(page.getByRole("checkbox", { name: /^manual/ })).toBeChecked();
  await recovered.check();
  await page.screenshot({ path: testInfo.outputPath("startup-projects.png") });
  await page.getByRole("button", { name: "Import and open" }).click();
  await expect(
    page.getByRole("heading", { name: "Bring your projects" }),
  ).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "__firstLaunchCalls")
        .filter(
          ({ command }: { command: string }) =>
            command === "first_launch_import_sessions",
        )
        .map(({ args }: { args: { paths: string[] } }) => args.paths),
    ),
  ).toEqual([["/fixture/manual", project]]);
  expect(
    await page.evaluate(() =>
      JSON.parse(localStorage.getItem("natsu.hiddenPickerProviders") ?? "[]"),
    ),
  ).toContain("claude");
  const recoveredSession = page.getByText("Recovered fixture conversation", {
    exact: true,
  });
  await expect(recoveredSession)
    .toBeVisible()
    .catch((error: Error) => {
      throw new Error([error.message, ...errors].join("\n"));
    });
  await recoveredSession.click();
  await expect(
    page.getByText("This message was restored.", { exact: true }),
  ).toBeVisible();
  await page.reload();
  await expect(page.locator("#boot-splash")).toHaveCount(0);
  await expect(page.locator("[data-first-launch-panel]")).toHaveCount(0);
  await expect(page.locator("html")).toHaveAttribute("data-ui-font", "serif");
});

test("skips a clean setup without importing or animating under reduced motion", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.clock.install();
  await mockDesktop(page);
  await page.addInitScript(() => localStorage.setItem("natsu.bodyGlass", "0"));
  await watchSplashMotion(page);
  await page.goto("/");
  await expect(page.locator("#boot-splash")).toHaveCount(0);
  expect(await page.locator(".first-launch").evaluate(backgroundAlpha)).toBe(
    255,
  );
  expect(
    await page.locator("html").getAttribute("data-boot-logo-animated"),
  ).toBeNull();
  const garden = page.locator(".first-launch-garden canvas");
  // Reduced motion shows the grown garden at once, without the bloom.
  expect((await garden.evaluate(readGarden)).bloom).toBeGreaterThan(200);
  const still = await garden.evaluate(gardenImage);
  await page.clock.runFor(500);
  expect(await garden.evaluate(gardenImage)).toBe(still);
  await expect(
    page.getByRole("button", { name: "Pause flower animation" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "No supported local agents" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Skip setup" }).click();
  await expect(page.locator("[data-first-launch-panel]")).toHaveCount(0);
  await expect(page.locator(".first-launch-garden")).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "__firstLaunchCalls").some(
        ({ command }: { command: string }) =>
          command.startsWith("first_launch_"),
      ),
    ),
  ).toBe(false);
});

test("opens directly for an existing project profile", async ({ page }) => {
  await mockDesktop(page, { existing: true });
  await page.goto("/");
  await expect(page.locator("#boot-splash")).toHaveCount(0);
  await expect(page.locator("[data-first-launch-panel]")).toHaveCount(0);
});

test("can open selected projects when conversation import fails", async ({
  page,
}) => {
  await mockDesktop(page, { importFails: true });
  await page.goto("/");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("checkbox", { name: /^hydrangea/ }).check();
  await page.getByRole("button", { name: "Import and open" }).click();
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "Conversation import did not complete" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Open folders", exact: true }).click();
  await expect(page.locator("[data-first-launch-panel]")).toHaveCount(0);
  expect(
    await page.evaluate(
      () =>
        JSON.parse(localStorage.getItem("natsu.recentProjects") ?? "[]")[0]
          ?.path,
    ),
  ).toBe(project);
});

test("revisits completed steps by keyboard and keeps selections in a narrow window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 490 });
  await mockDesktop(page, { withAgents: true });
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "Setup progress" });
  await expect(nav.getByRole("button", { name: "Projects" })).toBeDisabled();
  const next = page.getByRole("button", { name: "Continue" });
  await next.click();
  const codex = page.getByRole("checkbox", { name: "Codex", exact: true });
  await codex.uncheck();
  await next.click();
  const project = page.getByRole("checkbox", { name: /^hydrangea/ });
  await project.check();
  const appearance = nav.getByRole("button", { name: "Appearance" });
  await appearance.focus();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("heading", { name: "Make it yours" }),
  ).toBeFocused();
  await next.click();
  await expect(codex).not.toBeChecked();
  await next.click();
  await expect(project).toBeChecked();
  await expect(
    page.getByRole("button", { name: "Import and open" }),
  ).toBeInViewport();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
});

// @vitest-environment happy-dom
import { act, createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { remotePath } from "../../features/connections/model/remoteProjects";
import { UsageFooter } from "./UsageFooter";

let container: HTMLDivElement;
let root: Root | null = null;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
});

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  container.remove();
  vi.unstubAllGlobals();
  clearMocks();
});

describe("Antigravity quota", () => {
  const session = { harness: "antigravity", model: "antigravity:default" } as const;
  const quota = {
    status: "ok",
    groups: [
      { name: "Gemini Models", buckets: [
        { id: "short", name: "5-hour quota", window: "five_hour", remainingFraction: 0.9, resetTime: null },
        { id: "weekly", name: "Weekly quota", window: "weekly", remainingFraction: 0.8, resetTime: null },
      ] },
      { name: "Other models", buckets: [
        { id: "other-weekly", name: "Weekly quota", window: "weekly", remainingFraction: 0.25, resetTime: null },
      ] },
    ],
  };

  it("shows the tightest usage in the footer chip and per-group cards in its panel", async () => {
    const invoke = vi.fn((_command: string) => quota);
    mockIPC((command) => invoke(command));
    root = createRoot(container);
    await act(async () =>
      root!.render(createElement(UsageFooter, { providers: ["antigravity"], project: "/repo", session })),
    );
    expect(invoke).toHaveBeenCalledWith("fetch_antigravity_usage");
    const chip = container.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(chip?.textContent).toMatch(/10%\s*5h/);
    expect(chip?.textContent).toMatch(/75%\s*wk/);
    await act(async () => chip!.click());
    expect(document.body.textContent).toContain("Gemini Models");
    expect(document.body.textContent).toContain("Other models");
  });

  it("keeps the local account quota out of remote sessions", () => {
    const invoke = vi.fn(() => quota);
    mockIPC(invoke);
    const markup = renderToStaticMarkup(createElement(UsageFooter, {
      providers: ["antigravity"], project: remotePath("host", "/repo"), session,
    }));
    expect(markup).not.toContain("aria-haspopup");
    expect(markup).not.toContain("Refresh usage");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("UsageFooter terminal control", () => {
  it("replaces the generic terminal button with the live process control", () => {
    const markup = renderToStaticMarkup(
      createElement(UsageFooter, {
        providers: [],
        terminals: [
          {
            id: "terminal-1",
            process: "npm",
            cwd: "/repo",
            label: "repo",
          },
        ],
        terminalOpen: true,
        onToggleTerminal: vi.fn(),
        onNewTerminal: vi.fn(),
        onToggleProjectTerminal: vi.fn(),
        projectTerminalActive: true,
      }),
    );

    expect(markup).toContain(">npm</span>");
    expect(markup).not.toContain(">Terminal</span>");
    expect(markup.match(/<button/g)).toHaveLength(1);
  });

  it("keeps the generic terminal button when no process is running", () => {
    const markup = renderToStaticMarkup(
      createElement(UsageFooter, {
        providers: [],
        onNewTerminal: vi.fn(),
      }),
    );

    expect(markup).toContain(">Terminal</span>");
    expect(markup.match(/<button/g)).toHaveLength(1);
  });

  it("marks the terminal button pressed only while the dock is open", () => {
    const open = renderToStaticMarkup(
      createElement(UsageFooter, {
        providers: [],
        onNewTerminal: vi.fn(),
        onToggleProjectTerminal: vi.fn(),
        projectTerminalActive: true,
        projectTerminalOpen: true,
      }),
    );
    const collapsed = renderToStaticMarkup(
      createElement(UsageFooter, {
        providers: [],
        onNewTerminal: vi.fn(),
        onToggleProjectTerminal: vi.fn(),
        projectTerminalActive: true,
        projectTerminalOpen: false,
      }),
    );

    // Label still reflects "has terminals" in both states.
    expect(open).toContain('aria-label="Terminal"');
    expect(collapsed).toContain('aria-label="Terminal"');
    expect(open).toContain('aria-pressed="true"');
    expect(collapsed).toContain('aria-pressed="false"');
  });

  it("toggles the dock instead of only showing it", () => {
    const onToggleProjectTerminal = vi.fn();
    const onNewTerminal = vi.fn();
    root = createRoot(container);
    act(() =>
      root!.render(
        createElement(UsageFooter, {
          providers: [],
          onNewTerminal,
          onToggleProjectTerminal,
          projectTerminalActive: true,
          projectTerminalOpen: true,
        }),
      ),
    );

    const button = container.querySelector('button[aria-label="Terminal"]');
    expect(button).not.toBeNull();
    act(() => (button as HTMLButtonElement).click());
    expect(onToggleProjectTerminal).toHaveBeenCalledTimes(1);
    expect(onNewTerminal).not.toHaveBeenCalled();
  });

  it.each([false, true])(
    "handles a toggle-only caller when projectTerminalActive is %s",
    (projectTerminalActive) => {
      const onToggleProjectTerminal = vi.fn();
      root = createRoot(container);
      act(() =>
        root!.render(
          createElement(UsageFooter, {
            providers: [],
            onToggleProjectTerminal,
            projectTerminalActive,
          }),
        ),
      );

      const button = container.querySelector("button");
      expect(button).not.toBeNull();
      act(() => button!.click());
      expect(onToggleProjectTerminal).toHaveBeenCalledTimes(1);
    },
  );

  it("prefers creating a terminal when no project terminal is active", () => {
    const onNewTerminal = vi.fn();
    const onToggleProjectTerminal = vi.fn();
    root = createRoot(container);
    act(() =>
      root!.render(
        createElement(UsageFooter, {
          providers: [],
          onNewTerminal,
          onToggleProjectTerminal,
          projectTerminalActive: false,
        }),
      ),
    );

    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    act(() => button!.click());
    expect(onNewTerminal).toHaveBeenCalledTimes(1);
    expect(onToggleProjectTerminal).not.toHaveBeenCalled();
  });

  it("renders the keep-awake chip with active state and cycles mode on click", () => {
    const onCycleKeepAwake = vi.fn();
    root = createRoot(container);
    act(() =>
      root!.render(
        createElement(UsageFooter, {
          providers: [],
          keepAwakeMode: "agent",
          keepAwakeActive: true,
          keepAwakeFailed: false,
          onCycleKeepAwake,
        }),
      ),
    );

    const button = container.querySelector(
      'button[aria-label="Keep awake: Agent (Active)"]',
    ) as HTMLButtonElement | null;
    expect(button).not.toBeNull();
    expect(button!.getAttribute("aria-pressed")).toBe("true");
    expect(button!.textContent).toContain("Awake");
    act(() => button!.click());
    expect(onCycleKeepAwake).toHaveBeenCalledTimes(1);
  });
});

// @vitest-environment happy-dom
import { act, createElement, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { WebLinksAddon } from "@xterm/addon-web-links";
import type { ILink, ITerminalOptions } from "@xterm/xterm";
import { openUrl } from "@tauri-apps/plugin-opener";

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => {}),
}));

const pty = vi.hoisted(() => ({
  spawnPty: vi.fn(async () => {}),
  killPty: vi.fn(async () => {}),
  resizePty: vi.fn(async () => {}),
  writePty: vi.fn(async () => {}),
  subscribePty: vi.fn(() => () => {}),
  getPtyStatus: vi.fn(
    async (): Promise<{ foreground: string | null }> => ({ foreground: null }),
  ),
}));
vi.mock("../../../platform/tauri/pty", () => pty);
const xterm = vi.hoisted(() => ({
  options: [] as ITerminalOptions[],
  loadAddon: vi.fn(),
}));
vi.mock("../model/terminalLayout", () => ({
  fitTerminal: () => null,
  applyTerminalChrome: () => {},
  resetGridStretch: () => {},
}));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    constructor(options: ITerminalOptions) {
      xterm.options.push(options);
    }
    cols = 80;
    rows = 24;
    options = {};
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    buffer = {
      active: { type: "normal" },
      onBufferChange: () => ({ dispose() {} }),
    };
    open() {}
    /** Accept addon registration without activating addons in the terminal mock. */
    loadAddon = xterm.loadAddon;
    focus() {}
    dispose() {}
    writeln() {}
    onData() {
      return { dispose() {} };
    }
    onRender() {
      return { dispose() {} };
    }
    attachCustomKeyEventHandler() {}
    attachCustomWheelEventHandler() {}
  },
}));
import { TerminalView } from "./TerminalView";

afterEach(() => {
  vi.useRealTimers();
  xterm.options.length = 0;
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

function setup() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const host = document.createElement("div");
  document.body.appendChild(host);
  return { host, root: createRoot(host) };
}

it("detects plain HTTP(S) URLs and opens them through the addon callback", async () => {
  const { host, root } = setup();
  const { Terminal } =
    await vi.importActual<typeof import("@xterm/xterm")>("@xterm/xterm");
  const terminal = new Terminal({ cols: 200, rows: 1 });
  const registerLinkProvider = vi.spyOn(terminal, "registerLinkProvider");
  let addon: WebLinksAddon | undefined;
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "plain-links",
          cwd: "/tmp",
          active: true,
        }),
      );
    });
    expect(xterm.loadAddon).toHaveBeenCalledTimes(1);
    addon = xterm.loadAddon.mock.calls[0][0] as WebLinksAddon;
    addon.activate(terminal);
    const urls = [
      "http://example.com",
      "https://example.com/path",
      "HTTPS://example.com",
    ];
    const blocked = [
      "file:///tmp/test",
      "javascript:alert(1)",
      "mailto:test@example.com",
      "ftp://example.com",
    ];
    await new Promise<void>((resolve) => {
      terminal.write([...urls, ...blocked].join(" "), resolve);
    });
    const provider = registerLinkProvider.mock.calls[0][0];
    const links = await new Promise<ILink[] | undefined>((resolve) => {
      provider.provideLinks(1, resolve);
    });
    expect(links?.map((link) => link.text)).toEqual(urls);
    for (const link of links!) {
      link.activate(new MouseEvent("click"), link.text);
    }
    expect(vi.mocked(openUrl).mock.calls).toEqual(urls.map((url) => [url]));
    vi.mocked(openUrl).mockClear();
    // Exercise the callback's guard even if a provider dispatches another scheme.
    for (const uri of blocked) {
      links![0].activate(new MouseEvent("click"), uri);
    }
    expect(openUrl).not.toHaveBeenCalled();
  } finally {
    addon?.dispose();
    terminal.dispose();
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("opens only HTTP(S) URLs dispatched by the OSC 8 link handler", async () => {
  const { host, root } = setup();
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "osc-links",
          cwd: "/tmp",
          active: true,
        }),
      );
    });
    const handler = xterm.options[0].linkHandler!;
    const linkRange = { start: { x: 1, y: 1 }, end: { x: 1, y: 1 } };
    const urls = [
      "http://example.com",
      "https://example.com/path",
      "HTTPS://example.com",
    ];
    for (const uri of urls) {
      handler.activate(new MouseEvent("click"), uri, linkRange);
    }
    expect(vi.mocked(openUrl).mock.calls).toEqual(urls.map((url) => [url]));
    vi.mocked(openUrl).mockClear();
    for (const uri of [
      "file:///tmp/test",
      "javascript:alert(1)",
      "mailto:test@example.com",
      "ftp://example.com",
    ]) {
      handler.activate(new MouseEvent("click"), uri, linkRange);
    }
    expect(openUrl).not.toHaveBeenCalled();
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("does not let StrictMode cleanup kill the replacement shell", async () => {
  const { host, root } = setup();
  try {
    await act(async () => {
      root.render(
        createElement(
          StrictMode,
          null,
          createElement(TerminalView, {
            id: "same-id",
            cwd: "/tmp",
            active: true,
          }),
        ),
      );
    });
    expect(pty.spawnPty).toHaveBeenCalledTimes(1);
    expect(pty.subscribePty).toHaveBeenCalledTimes(1);
    expect(pty.killPty).not.toHaveBeenCalled();
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
  expect(pty.killPty).toHaveBeenCalledTimes(1);
});

it("waits for a pending same-id startup and cleanup before starting again", async () => {
  const { host, root } = setup();
  const operations: string[] = [];
  let releaseSpawn!: () => void;
  pty.subscribePty.mockImplementation(() => {
    operations.push("subscribe");
    return () => {
      operations.push("unsubscribe");
    };
  });
  pty.spawnPty
    .mockImplementationOnce(() => {
      operations.push("spawn old");
      return new Promise<void>((resolve) => {
        releaseSpawn = resolve;
      });
    })
    .mockImplementationOnce(async () => {
      operations.push("spawn replacement");
    });
  pty.killPty.mockImplementation(async () => {
    operations.push("kill");
  });
  // A new `key` remounts a fresh instance with the same PTY id, as moving a
  // terminal between the dock and a file pane does.
  const view = (key: string) =>
    createElement(TerminalView, {
      key,
      id: "moved",
      cwd: "/tmp",
      active: true,
    });
  try {
    await act(async () => {
      root.render(view("dock"));
    });
    await act(async () => {
      root.render(view("pane"));
    });
    expect(operations).toEqual(["subscribe", "spawn old"]);
    await act(async () => {
      releaseSpawn();
    });
    expect(operations).toEqual([
      "subscribe",
      "spawn old",
      "unsubscribe",
      "kill",
      "subscribe",
      "spawn replacement",
    ]);
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("does not hold a different terminal behind another one's teardown", async () => {
  const { host, root } = setup();
  pty.spawnPty.mockImplementationOnce(() => new Promise<void>(() => {}));
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, { id: "first", cwd: "/tmp", active: true }),
      );
    });
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "second",
          cwd: "/tmp",
          active: true,
        }),
      );
    });
    expect(pty.spawnPty).toHaveBeenCalledTimes(2);
    expect(pty.spawnPty).toHaveBeenLastCalledWith(
      "second",
      "/tmp",
      80,
      24,
      undefined,
    );
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("starts the shell the tab asked for", async () => {
  const { host, root } = setup();
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "shelled",
          cwd: "C:/repo",
          shell: "pwsh",
          active: true,
        }),
      );
    });
    expect(pty.spawnPty).toHaveBeenLastCalledWith(
      "shelled",
      "C:/repo",
      80,
      24,
      "pwsh",
    );
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("uses the terminal-specific font stack", async () => {
  const { host, root } = setup();
  const stack = '"Test Nerd Font", monospace';
  document.documentElement.style.setProperty("--font-terminal", stack);
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, { id: "font", cwd: "/tmp", active: true }),
      );
    });
    expect(xterm.options[0]?.fontFamily).toBe(stack);
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
    document.documentElement.style.removeProperty("--font-terminal");
  }
});

it("does not poll getPtyStatus while hidden across timer ticks", async () => {
  vi.useFakeTimers();
  const { host, root } = setup();
  const onMetaChange = vi.fn();
  try {
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "hidden-term",
          cwd: "/tmp",
          active: false,
          visible: false,
          onMetaChange,
        }),
      );
    });
    expect(pty.spawnPty).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(pty.getPtyStatus).not.toHaveBeenCalled();
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("polls getPtyStatus immediately when becoming visible and stops when hidden again", async () => {
  vi.useFakeTimers();
  const { host, root } = setup();
  const onMetaChange = vi.fn();
  pty.getPtyStatus.mockResolvedValue({ foreground: "cargo test" });
  const renderView = (visible: boolean) =>
    createElement(TerminalView, {
      id: "toggle-term",
      cwd: "/tmp",
      active: visible,
      visible,
      onMetaChange,
    });
  try {
    await act(async () => {
      root.render(renderView(false));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(pty.getPtyStatus).not.toHaveBeenCalled();

    // Flipping visible false -> true triggers an immediate refresh.
    await act(async () => {
      root.render(renderView(true));
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(1);
    expect(pty.getPtyStatus).toHaveBeenLastCalledWith("toggle-term");
    expect(onMetaChange).toHaveBeenLastCalledWith({
      title: "cargo test",
      foreground: "cargo test",
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(3);

    // Flipping visible true -> false clears the interval and stops polling.
    await act(async () => {
      root.render(renderView(false));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(3);

    // Returning to visible catches up even if the foreground process exited while hidden.
    pty.getPtyStatus.mockResolvedValue({ foreground: null });
    await act(async () => {
      root.render(renderView(true));
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(4);
    expect(onMetaChange).toHaveBeenLastCalledWith({
      title: "tmp",
      foreground: null,
    });
    // Visibility toggles never tear down or respawn the underlying PTY.
    expect(pty.spawnPty).toHaveBeenCalledTimes(1);
    expect(pty.killPty).not.toHaveBeenCalled();
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("polls only visible terminals when multiple mounted docks and tabs are hidden", async () => {
  vi.useFakeTimers();
  const { host, root } = setup();
  const onMetaChange = vi.fn();
  try {
    await act(async () => {
      root.render(
        createElement(
          "div",
          null,
          createElement(TerminalView, {
            id: "visible-dock",
            cwd: "/tmp",
            active: true,
            visible: true,
            onMetaChange,
          }),
          createElement(TerminalView, {
            id: "hidden-dock-1",
            cwd: "/tmp",
            active: false,
            visible: false,
            onMetaChange,
          }),
          createElement(TerminalView, {
            id: "hidden-dock-2",
            cwd: "/tmp",
            active: false,
            visible: false,
            onMetaChange,
          }),
          createElement(TerminalView, {
            id: "hidden-tab-1",
            cwd: "/tmp",
            active: false,
            visible: false,
            onMetaChange,
          }),
        ),
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(3);
    expect(pty.getPtyStatus.mock.calls).toEqual([
      ["visible-dock"],
      ["visible-dock"],
      ["visible-dock"],
    ]);
  } finally {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

it("preserves document.hidden and inFlight guards while visible", async () => {
  vi.useFakeTimers();
  const { host, root } = setup();
  const onMetaChange = vi.fn();
  const hiddenDescriptor = Object.getOwnPropertyDescriptor(document, "hidden");
  const setDocumentHidden = (hidden: boolean) => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => hidden,
    });
  };
  let resolveStatus!: (value: { foreground: string | null }) => void;
  pty.getPtyStatus.mockImplementationOnce(
    () =>
      new Promise<{ foreground: string | null }>((resolve) => {
        resolveStatus = resolve;
      }),
  );
  try {
    setDocumentHidden(true);
    await act(async () => {
      root.render(
        createElement(TerminalView, {
          id: "guarded-term",
          cwd: "/tmp",
          active: true,
          visible: true,
          onMetaChange,
        }),
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(pty.getPtyStatus).not.toHaveBeenCalled();

    setDocumentHidden(false);
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(1);

    // Subsequent ticks do not overlap while the first request is in flight.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveStatus({ foreground: "vim" });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(pty.getPtyStatus).toHaveBeenCalledTimes(2);
  } finally {
    if (hiddenDescriptor) {
      Object.defineProperty(document, "hidden", hiddenDescriptor);
    } else {
      delete (document as unknown as Record<string, unknown>).hidden;
    }
    await act(async () => {
      root.unmount();
    });
    host.remove();
  }
});

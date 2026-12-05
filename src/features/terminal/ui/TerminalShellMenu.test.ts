// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { TerminalShellMenu } from "./TerminalShellMenu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
  true;

afterEach(() => {
  document.body.innerHTML = "";
});

async function open(current: "cmd" | "pwsh" = "cmd") {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const handlers = {
    onOpen: vi.fn(),
    onSetDefault: vi.fn(),
    onClose: vi.fn(),
  };
  await act(async () => {
    root.render(
      createElement(TerminalShellMenu, { x: 10, y: 10, current, ...handlers }),
    );
  });
  return { root, ...handlers };
}

const row = (id: string) =>
  document.getElementById(`terminal-shell-${id}`) as HTMLButtonElement;

it("lists cmd.exe and pwsh.exe and marks the default", async () => {
  const { root } = await open("pwsh");
  expect(row("cmd").textContent).toContain("Cmd.exe");
  expect(row("pwsh").textContent).toContain("Pwsh.exe");
  expect(row("pwsh").getAttribute("aria-checked")).toBe("true");
  expect(row("cmd").getAttribute("aria-checked")).toBe("false");
  await act(async () => root.unmount());
});

it("opens once on click and sets the default on right click", async () => {
  const { root, onOpen, onSetDefault } = await open();
  await act(async () => {
    row("pwsh").click();
  });
  expect(onOpen).toHaveBeenCalledWith("pwsh");
  expect(onSetDefault).not.toHaveBeenCalled();

  await act(async () => {
    row("pwsh").dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    );
  });
  expect(onSetDefault).toHaveBeenCalledWith("pwsh");
  await act(async () => root.unmount());
});

it("is operable from the keyboard", async () => {
  const { root, onOpen, onSetDefault } = await open("cmd");
  const menu = document.querySelector<HTMLElement>('[role="menu"]')!;
  const press = (init: KeyboardEventInit) =>
    act(async () => {
      menu.dispatchEvent(
        new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }),
      );
    });
  await press({ key: "ArrowDown" });
  await press({ key: "Enter" });
  expect(onOpen).toHaveBeenCalledWith("pwsh");
  await press({ key: "ContextMenu" });
  expect(onSetDefault).toHaveBeenCalledWith("pwsh");
  await act(async () => root.unmount());
});

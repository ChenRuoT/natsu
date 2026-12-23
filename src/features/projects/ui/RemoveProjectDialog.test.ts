// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { RemoveProjectDialog } from "./RemoveProjectDialog";

vi.mock("../model/projectData", () => ({
  projectSessionCount: vi.fn().mockResolvedValue(2),
}));

let appRoot: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.innerHTML = "";
  appRoot = document.createElement("div");
  appRoot.id = "root";
  document.body.append(appRoot);
  root = createRoot(appRoot);
});

afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

it("focuses Cancel initially, traps Tab/Shift+Tab, inerts #root, and restores focus on cancel", async () => {
  const onCancel = vi.fn();
  const onConfirm = vi.fn();
  function Harness({ open }: { open: boolean }) {
    return createElement(
      "div",
      null,
      createElement("button", { type: "button", id: "trigger" }, "Remove"),
      open
        ? createElement(RemoveProjectDialog, {
            name: "demo",
            path: "/repo/demo",
            onCancel,
            onConfirm,
          })
        : null,
    );
  }

  act(() => root.render(createElement(Harness, { open: false })));
  const trigger = appRoot.querySelector<HTMLButtonElement>("#trigger")!;
  trigger.focus();

  await act(async () => root.render(createElement(Harness, { open: true })));

  const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
  const buttons = dialog.querySelectorAll<HTMLButtonElement>("button");
  expect(dialog.getAttribute("aria-modal")).toBe("true");
  expect(document.activeElement).toBe(buttons[0]);
  expect(buttons[0].textContent).toBe("Cancel");
  expect(appRoot.inert).toBe(true);

  // Shift+Tab wraps from Cancel to Delete.
  act(() => {
    buttons[0].dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Tab",
        shiftKey: true,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(buttons[1]);

  // Tab wraps from Delete back to Cancel.
  act(() => {
    buttons[1].dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Tab",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(buttons[0]);

  act(() => {
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
    );
  });
  expect(onCancel).toHaveBeenCalledOnce();

  act(() => root.render(createElement(Harness, { open: false })));
  expect(appRoot.inert).toBe(false);
  expect(document.activeElement).toBe(trigger);
});

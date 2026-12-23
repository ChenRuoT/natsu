// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ImageLightbox } from "./ImageLightbox";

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

it("focuses close button, traps Tab, inerts #root, preserves zoom shortcuts, and restores focus on close", () => {
  const onClose = vi.fn();
  function Harness({ open }: { open: boolean }) {
    return createElement(
      "div",
      null,
      createElement("button", { type: "button", id: "trigger" }, "Preview"),
      open
        ? createElement(ImageLightbox, {
            src: "data:image/png;base64,iVBORw0KGgo=",
            alt: "Screenshot",
            onClose,
          })
        : null,
    );
  }

  act(() => root.render(createElement(Harness, { open: false })));
  const trigger = appRoot.querySelector<HTMLButtonElement>("#trigger")!;
  trigger.focus();

  act(() => root.render(createElement(Harness, { open: true })));

  const dialog = document.querySelector<HTMLElement>("[data-image-zoom]")!;
  const closeBtn = dialog.querySelector<HTMLButtonElement>("button")!;
  expect(dialog.getAttribute("aria-modal")).toBe("true");
  expect(document.activeElement).toBe(closeBtn);
  expect(appRoot.inert).toBe(true);

  // Tab and Shift+Tab keep focus trapped on the close button.
  const tab = new KeyboardEvent("keydown", {
    key: "Tab",
    bubbles: true,
    cancelable: true,
  });
  act(() => {
    closeBtn.dispatchEvent(tab);
  });
  expect(tab.defaultPrevented).toBe(true);
  expect(document.activeElement).toBe(closeBtn);

  // Zoom shortcut still works without closing.
  const zoomIn = new KeyboardEvent("keydown", {
    key: "=",
    ctrlKey: true,
    cancelable: true,
  });
  act(() => {
    window.dispatchEvent(zoomIn);
  });
  expect(onClose).not.toHaveBeenCalled();

  // Escape closes and unmounting restores focus and clears inert.
  act(() => {
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
    );
  });
  expect(onClose).toHaveBeenCalledOnce();

  act(() => root.render(createElement(Harness, { open: false })));
  expect(appRoot.inert).toBe(false);
  expect(document.activeElement).toBe(trigger);
});

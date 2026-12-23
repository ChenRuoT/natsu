// @vitest-environment happy-dom
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Modal, ModalPanel } from "./Modal";

describe("ModalPanel", () => {
  it("names the dialog and close action", () => {
    const markup = renderToStaticMarkup(
      createElement(ModalPanel, {
        title: "Example",
        description: "A reusable shell",
        onClose: vi.fn(),
        children: "Body",
      }),
    );

    expect(markup).toContain('role="dialog"');
    expect(markup).toContain('aria-modal="true"');
    expect(markup).toContain("modal-panel");
    expect(markup).toContain("Example");
    expect(markup).toContain("A reusable shell");
    expect(markup).toContain("Body");
    expect(markup).toContain('aria-label="Close"');
  });

  it("can preserve an accessible title with a minimal visual header", () => {
    const markup = renderToStaticMarkup(
      createElement(ModalPanel, {
        title: "Authentication required",
        description: "Sign in to continue.",
        minimalHeader: true,
        onClose: vi.fn(),
        children: "Provider login",
      }),
    );

    expect(markup).toContain('class="sr-only"');
    expect(markup).toContain("Authentication required");
    expect(markup).toContain("Provider login");
  });
});

describe("Modal focus lifecycle", () => {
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

  it("places focus inside minimalHeader + hideClose dialogs, traps Tab, inerts #root, and restores focus", () => {
    const onClose = vi.fn();
    function Harness({ open }: { open: boolean }) {
      return createElement(
        "div",
        null,
        createElement("button", { type: "button", id: "trigger" }, "Open"),
        open
          ? createElement(Modal, {
              title: "Pair phone",
              minimalHeader: true,
              hideClose: true,
              onClose,
              children: [
                createElement("button", { key: "copy", type: "button" }, "Copy"),
                createElement(
                  "button",
                  { key: "refresh", type: "button" },
                  "Refresh",
                ),
              ],
            })
          : null,
      );
    }

    act(() => root.render(createElement(Harness, { open: false })));
    const trigger = appRoot.querySelector<HTMLButtonElement>("#trigger")!;
    trigger.focus();

    act(() => root.render(createElement(Harness, { open: true })));

    const buttons = document.querySelectorAll<HTMLButtonElement>(
      '[role="dialog"] button',
    );
    expect(document.activeElement).toBe(buttons[0]);
    expect(appRoot.inert).toBe(true);

    // Shift+Tab wraps from first to last.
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

    // Tab wraps from last to first.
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

    // Escape closes.
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
      );
    });
    expect(onClose).toHaveBeenCalledOnce();

    // Unmounting clears inert and restores focus to trigger.
    act(() => root.render(createElement(Harness, { open: false })));
    expect(appRoot.inert).toBe(false);
    expect(document.activeElement).toBe(trigger);
  });

  it("blocks Escape and backdrop dismissal when preventClose is true", () => {
    const onClose = vi.fn();
    function BusyModal() {
      const actionRef = useRef<HTMLButtonElement>(null);
      return createElement(Modal, {
        title: "Busy modal",
        preventClose: true,
        busy: true,
        initialFocusRef: actionRef,
        onClose,
        children: createElement(
          "button",
          { ref: actionRef, type: "button" },
          "Action",
        ),
      });
    }

    act(() => root.render(createElement(BusyModal)));

    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.getAttribute("aria-busy")).toBe("true");
    expect(document.activeElement?.textContent).toBe("Action");

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
      );
    });
    expect(onClose).not.toHaveBeenCalled();

    const backdrop = document.querySelector<HTMLElement>(".modal-backdrop")!;
    act(() => {
      backdrop.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("only closes the topmost modal on Escape when modals are stacked", () => {
    const onCloseBottom = vi.fn();
    const onCloseTop = vi.fn();

    act(() =>
      root.render(
        createElement(
          "div",
          null,
          createElement(Modal, {
            title: "Bottom",
            onClose: onCloseBottom,
            children: createElement("button", { type: "button" }, "Bottom Action"),
          }),
          createElement(Modal, {
            title: "Top",
            onClose: onCloseTop,
            children: createElement("button", { type: "button" }, "Top Action"),
          }),
        ),
      ),
    );

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
      );
    });
    expect(onCloseTop).toHaveBeenCalledOnce();
    expect(onCloseBottom).not.toHaveBeenCalled();
  });
});

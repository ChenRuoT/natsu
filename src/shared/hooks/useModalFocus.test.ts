// @vitest-environment happy-dom
import { act, createElement, useRef, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createPortal } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LAYER } from "../lib/layers";
import { getFocusableElements, useModalFocus } from "./useModalFocus";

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

function pressTab(shiftKey = false) {
  const target = document.activeElement ?? document.body;
  const event = new KeyboardEvent("keydown", {
    key: "Tab",
    shiftKey,
    bubbles: true,
    cancelable: true,
  });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

function TestModal({
  active = true,
  isolateBackground = true,
  focusSecond = false,
  children,
}: {
  active?: boolean;
  isolateBackground?: boolean;
  focusSecond?: boolean;
  children?: ReactNode;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const secondRef = useRef<HTMLButtonElement>(null);
  useModalFocus(containerRef, {
    active,
    isolateBackground,
    initialFocusRef: focusSecond ? secondRef : undefined,
  });

  if (!active) return null;
  return createPortal(
    createElement(
      "div",
      { className: "modal-portal" },
      createElement(
        "div",
        { ref: containerRef, role: "dialog", "aria-modal": "true" },
        children ?? [
          createElement("button", { key: "first", type: "button" }, "First"),
          createElement(
            "button",
            { key: "second", ref: secondRef, type: "button" },
            "Second",
          ),
        ],
      ),
    ),
    document.body,
  );
}

describe("useModalFocus", () => {
  it("moves initial focus inside the dialog, wraps Tab/Shift+Tab, and restores focus on close", () => {
    function Harness({ open }: { open: boolean }) {
      return createElement(
        "div",
        null,
        createElement("button", { type: "button", id: "trigger" }, "Trigger"),
        createElement(TestModal, { active: open }),
      );
    }

    act(() => root.render(createElement(Harness, { open: false })));
    const trigger = appRoot.querySelector<HTMLButtonElement>("#trigger")!;
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    act(() => root.render(createElement(Harness, { open: true })));

    const buttons = document.querySelectorAll<HTMLButtonElement>(
      '[role="dialog"] button',
    );
    expect(document.activeElement).toBe(buttons[0]);
    expect(appRoot.inert).toBe(true);

    // Shift+Tab on first wraps to last.
    const shiftTab = pressTab(true);
    expect(shiftTab.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(buttons[1]);

    // Tab on last wraps to first.
    const tab = pressTab(false);
    expect(tab.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(buttons[0]);

    // Closing releases inert and restores focus to trigger.
    act(() => root.render(createElement(Harness, { open: false })));
    expect(appRoot.inert).toBe(false);
    expect(document.activeElement).toBe(trigger);
  });

  it("supports initialFocusRef and falls back to container when there are no focusable controls", () => {
    act(() => root.render(createElement(TestModal, { focusSecond: true })));
    const buttons = document.querySelectorAll<HTMLButtonElement>(
      '[role="dialog"] button',
    );
    expect(document.activeElement).toBe(buttons[1]);

    act(() =>
      root.render(
        createElement(
          TestModal,
          { active: false },
          createElement("p", null, "Empty"),
        ),
      ),
    );
    act(() =>
      root.render(
        createElement(
          TestModal,
          { active: true },
          createElement("p", null, "No controls"),
        ),
      ),
    );
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(document.activeElement).toBe(dialog);
    expect(dialog.getAttribute("tabindex")).toBe("-1");

    const tab = pressTab(false);
    expect(tab.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(dialog);
  });

  it("reference-counts inert across stacked modals and excludes toasts and dialog popovers", () => {
    const toast = document.createElement("div");
    toast.style.zIndex = String(LAYER.toast);
    toast.setAttribute("role", "status");
    document.body.append(toast);

    const popover = document.createElement("div");
    popover.setAttribute("data-dialog-popover", "true");
    const popoverBtn = document.createElement("button");
    popoverBtn.textContent = "Popover action";
    popover.append(popoverBtn);
    document.body.append(popover);

    function Stacked({ secondOpen }: { secondOpen: boolean }) {
      return createElement(
        "div",
        null,
        createElement(TestModal, { active: true }),
        secondOpen
          ? createElement(
              TestModal,
              { active: true },
              createElement("button", { type: "button" }, "Top Only"),
            )
          : null,
      );
    }

    act(() => root.render(createElement(Stacked, { secondOpen: false })));
    expect(appRoot.inert).toBe(true);
    expect(toast.inert).toBe(false);
    expect(popover.inert).toBe(false);

    // Tab wraps across modal + open [data-dialog-popover].
    const firstModalButtons = document.querySelectorAll<HTMLButtonElement>(
      '[role="dialog"] button',
    );
    expect(document.activeElement).toBe(firstModalButtons[0]);
    pressTab(true);
    expect(document.activeElement).toBe(popoverBtn);
    pressTab(false);
    expect(document.activeElement).toBe(firstModalButtons[0]);

    // Open second modal on top.
    act(() => root.render(createElement(Stacked, { secondOpen: true })));
    expect(appRoot.inert).toBe(true);
    expect(toast.inert).toBe(false);
    expect(popover.inert).toBe(false);

    // Close second modal: #root must remain inert while first modal is open.
    act(() => root.render(createElement(Stacked, { secondOpen: false })));
    expect(appRoot.inert).toBe(true);

    // Unmount all: #root inert clears.
    act(() => root.render(null));
    expect(appRoot.inert).toBe(false);
  });

  it("handles disconnected triggers safely on unmount", () => {
    const trigger = document.createElement("button");
    appRoot.append(trigger);
    trigger.focus();

    act(() => root.render(createElement(TestModal)));
    trigger.remove();
    expect(trigger.isConnected).toBe(false);

    expect(() => {
      act(() => root.render(createElement(TestModal, { active: false })));
    }).not.toThrow();
    expect(appRoot.inert).toBe(false);
  });

  it("discovers visible enabled focusables and excludes hidden or disabled ones", () => {
    const container = document.createElement("div");
    container.innerHTML = `
      <a href="#ok">Link</a>
      <a>No href</a>
      <button type="button">Btn</button>
      <button type="button" disabled>Disabled</button>
      <input type="text" />
      <input type="hidden" />
      <select><option>A</option></select>
      <textarea></textarea>
      <div tabindex="0">Custom</div>
      <div tabindex="-1">Programmatic</div>
      <button type="button" style="display: none">Hidden style</button>
      <button type="button" hidden>Hidden attr</button>
      <fieldset disabled><button type="button">In disabled fieldset</button></fieldset>
    `;
    document.body.append(container);

    const focusables = getFocusableElements(container);
    expect(focusables.map((el) => el.tagName)).toEqual([
      "A",
      "BUTTON",
      "INPUT",
      "SELECT",
      "TEXTAREA",
      "DIV",
    ]);
  });
});

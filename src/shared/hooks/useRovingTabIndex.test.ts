// @vitest-environment happy-dom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import {
  useRovingTabIndex,
  type RovingOrientation,
} from "./useRovingTabIndex";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

type TestItem = { id: string; disabled?: boolean };

function RovingFixture({
  items,
  initial,
  orientation = "horizontal",
  loop = true,
}: {
  items: readonly TestItem[];
  initial: string;
  orientation?: RovingOrientation;
  loop?: boolean;
}) {
  const [active, setActive] = useState(initial);
  const roving = useRovingTabIndex({
    items: items.map((item) => item.id),
    activeId: active,
    onSelect: setActive,
    orientation,
    loop,
    isDisabled: (id) => Boolean(items.find((item) => item.id === id)?.disabled),
  });

  return createElement(
    "div",
    { role: "tablist" },
    items.map((item) =>
      createElement(
        "button",
        {
          key: item.id,
          type: "button",
          role: "tab",
          "data-id": item.id,
          "aria-selected": active === item.id,
          disabled: item.disabled,
          ...roving.getItemProps(item.id, { disabled: item.disabled }),
        },
        item.id,
      ),
    ),
  );
}

let container: HTMLDivElement | null = null;
let root: Root | null = null;

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  container?.remove();
  container = null;
});

function mount(element: ReturnType<typeof createElement>) {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => root!.render(element));
  return container;
}

function dispatchKey(el: Element, key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  act(() => {
    el.dispatchEvent(event);
  });
  return event;
}

describe("useRovingTabIndex", () => {
  it("exposes a single tab stop on the active item and wraps with ArrowRight/ArrowLeft", () => {
    const el = mount(
      createElement(RovingFixture, {
        items: [{ id: "a" }, { id: "b" }, { id: "c" }],
        initial: "a",
      }),
    );
    const tabs = () => Array.from(el.querySelectorAll<HTMLButtonElement>('[role="tab"]'));

    expect(tabs().map((t) => t.tabIndex)).toEqual([0, -1, -1]);

    tabs()[0].focus();
    const evRight = dispatchKey(tabs()[0], "ArrowRight");
    expect(evRight.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(tabs()[1]);
    expect(tabs().map((t) => t.tabIndex)).toEqual([-1, 0, -1]);

    // Wrap from last back to first
    dispatchKey(tabs()[1], "ArrowRight");
    expect(document.activeElement).toBe(tabs()[2]);
    dispatchKey(tabs()[2], "ArrowRight");
    expect(document.activeElement).toBe(tabs()[0]);
    expect(tabs().map((t) => t.tabIndex)).toEqual([0, -1, -1]);

    // Wrap from first back to last
    const evLeft = dispatchKey(tabs()[0], "ArrowLeft");
    expect(evLeft.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(tabs()[2]);
    expect(tabs().map((t) => t.tabIndex)).toEqual([-1, -1, 0]);
  });

  it("skips disabled items on Arrow, Home, and End", () => {
    const el = mount(
      createElement(RovingFixture, {
        items: [
          { id: "first", disabled: true },
          { id: "second" },
          { id: "third", disabled: true },
          { id: "fourth" },
          { id: "fifth", disabled: true },
        ],
        initial: "second",
      }),
    );
    const tabs = () => Array.from(el.querySelectorAll<HTMLButtonElement>('[role="tab"]'));

    expect(tabs().map((t) => t.tabIndex)).toEqual([-1, 0, -1, -1, -1]);

    tabs()[1].focus();
    dispatchKey(tabs()[1], "ArrowRight");
    expect(document.activeElement).toBe(tabs()[3]);
    expect(tabs()[3].getAttribute("aria-selected")).toBe("true");

    // Home skips disabled first item -> lands on second
    const evHome = dispatchKey(tabs()[3], "Home");
    expect(evHome.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(tabs()[1]);

    // End skips disabled fifth item -> lands on fourth
    const evEnd = dispatchKey(tabs()[1], "End");
    expect(evEnd.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(tabs()[3]);
  });

  it("supports vertical and both orientations and ignores modifier-held arrows", () => {
    const el = mount(
      createElement(RovingFixture, {
        items: [{ id: "1" }, { id: "2" }, { id: "3" }],
        initial: "1",
        orientation: "both",
      }),
    );
    const tabs = () => Array.from(el.querySelectorAll<HTMLButtonElement>('[role="tab"]'));

    tabs()[0].focus();
    dispatchKey(tabs()[0], "ArrowDown");
    expect(document.activeElement).toBe(tabs()[1]);

    dispatchKey(tabs()[1], "ArrowUp");
    expect(document.activeElement).toBe(tabs()[0]);

    // Alt+ArrowLeft should not be intercepted
    const altEv = dispatchKey(tabs()[0], "ArrowLeft", { altKey: true });
    expect(altEv.defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(tabs()[0]);
  });
});

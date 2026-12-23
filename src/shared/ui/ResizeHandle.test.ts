// @vitest-environment happy-dom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { ResizeHandle } from "./ResizeHandle";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function HandleFixture({
  orientation = "vertical",
  reverse = false,
  min = 100,
  max = 400,
  initial = 200,
  defaultValue = 220,
}: {
  orientation?: "vertical" | "horizontal";
  reverse?: boolean;
  min?: number;
  max?: number;
  initial?: number;
  defaultValue?: number;
}) {
  const [value, setValue] = useState(initial);
  const clamp = (v: number) => Math.min(max, Math.max(min, Math.round(v)));
  return createElement(ResizeHandle, {
    orientation,
    label: "Resize panel",
    value,
    min,
    max,
    reverse,
    onAdjust: (next) => setValue(clamp(next)),
    onReset: () => setValue(defaultValue),
  });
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

function key(el: Element, k: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key: k,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  act(() => {
    el.dispatchEvent(event);
  });
  return event;
}

describe("ResizeHandle", () => {
  it("renders focusable separator with ARIA range attributes and handles vertical keyboard resizing", () => {
    const el = mount(createElement(HandleFixture));
    const sep = el.querySelector<HTMLDivElement>('[role="separator"]')!;

    expect(sep.tabIndex).toBe(0);
    expect(sep.getAttribute("aria-orientation")).toBe("vertical");
    expect(sep.getAttribute("aria-label")).toBe("Resize panel");
    expect(sep.getAttribute("aria-valuenow")).toBe("200");
    expect(sep.getAttribute("aria-valuemin")).toBe("100");
    expect(sep.getAttribute("aria-valuemax")).toBe("400");

    const ev = key(sep, "ArrowRight");
    expect(ev.defaultPrevented).toBe(true);
    expect(sep.getAttribute("aria-valuenow")).toBe("216");

    key(sep, "ArrowRight", { shiftKey: true });
    expect(sep.getAttribute("aria-valuenow")).toBe("280");

    key(sep, "End");
    expect(sep.getAttribute("aria-valuenow")).toBe("400");

    key(sep, "Home");
    expect(sep.getAttribute("aria-valuenow")).toBe("100");

    key(sep, "Enter");
    expect(sep.getAttribute("aria-valuenow")).toBe("220");
  });

  it("handles horizontal orientation with reversed direction (bottom dock)", () => {
    const el = mount(
      createElement(HandleFixture, {
        orientation: "horizontal",
        reverse: true,
        initial: 200,
      }),
    );
    const sep = el.querySelector<HTMLDivElement>('[role="separator"]')!;

    expect(sep.getAttribute("aria-orientation")).toBe("horizontal");

    // ArrowUp grows a bottom-anchored panel when reverse is true
    key(sep, "ArrowUp");
    expect(sep.getAttribute("aria-valuenow")).toBe("216");

    key(sep, "ArrowDown");
    expect(sep.getAttribute("aria-valuenow")).toBe("200");
  });
});

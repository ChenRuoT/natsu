// @vitest-environment happy-dom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { ColorPickerPopover } from "./ColorPickerPopover";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function ColorPickerFixture({ initial = "#4080bf" }: { initial?: string }) {
  const [value, setValue] = useState(initial);
  return createElement(ColorPickerPopover, { value, onChange: setValue });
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

describe("ColorPickerPopover keyboard support", () => {
  it("makes both sliders focusable and updates saturation, brightness, aria-valuetext, and hue via keyboard", () => {
    const el = mount(createElement(ColorPickerFixture));
    const sliders = Array.from(
      el.querySelectorAll<HTMLDivElement>('[role="slider"]'),
    );
    expect(sliders).toHaveLength(2);
    const [svSlider, hueSlider] = sliders;

    expect(svSlider.tabIndex).toBe(0);
    expect(hueSlider.tabIndex).toBe(0);
    expect(svSlider.getAttribute("aria-valuetext")).toMatch(
      /Saturation \d+%, brightness \d+%/,
    );

    const startSat = Number(svSlider.getAttribute("aria-valuenow"));
    const evRight = key(svSlider, "ArrowRight");
    expect(evRight.defaultPrevented).toBe(true);
    expect(Number(svSlider.getAttribute("aria-valuenow"))).toBe(startSat + 1);

    key(svSlider, "ArrowRight", { shiftKey: true });
    expect(Number(svSlider.getAttribute("aria-valuenow"))).toBe(startSat + 11);

    key(svSlider, "Home");
    expect(svSlider.getAttribute("aria-valuenow")).toBe("0");

    key(svSlider, "End");
    expect(svSlider.getAttribute("aria-valuenow")).toBe("100");

    // Brightness via Up/Down/PageUp/PageDown
    key(svSlider, "Shift", {}); // no-op
    key(svSlider, "End", { shiftKey: true });
    expect(svSlider.getAttribute("aria-valuetext")).toContain("brightness 100%");
    key(svSlider, "PageDown");
    expect(svSlider.getAttribute("aria-valuetext")).toContain("brightness 90%");
    key(svSlider, "ArrowUp");
    expect(svSlider.getAttribute("aria-valuetext")).toContain("brightness 91%");

    // Hue slider
    const startHue = Number(hueSlider.getAttribute("aria-valuenow"));
    const evHue = key(hueSlider, "ArrowRight");
    expect(evHue.defaultPrevented).toBe(true);
    expect(Number(hueSlider.getAttribute("aria-valuenow"))).toBe(startHue + 1);

    key(hueSlider, "PageUp");
    expect(Number(hueSlider.getAttribute("aria-valuenow"))).toBe(startHue + 11);

    key(hueSlider, "Home");
    expect(hueSlider.getAttribute("aria-valuenow")).toBe("0");

    key(hueSlider, "End");
    expect(hueSlider.getAttribute("aria-valuenow")).toBe("360");
  });
});

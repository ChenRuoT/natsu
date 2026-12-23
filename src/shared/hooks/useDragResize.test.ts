// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useDragResize } from "./useDragResize";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

function DragResizeFixture({
  direction = "right",
  min = 200,
  max = 500,
  defaultWidth = 300,
  initial = 300,
  onCommit,
}: {
  direction?: "left" | "right";
  min?: number;
  max?: number;
  defaultWidth?: number;
  initial?: number;
  onCommit?: (width: number) => void;
}) {
  const resize = useDragResize({
    direction,
    min,
    max: () => max,
    defaultWidth,
    initial,
    onCommit,
  });

  return createElement(
    "div",
    { ref: resize.setPaneRef },
    createElement("div", {
      role: "separator",
      tabIndex: 0,
      "aria-valuenow": resize.width,
      "aria-valuemin": resize.min,
      "aria-valuemax": resize.max,
      onKeyDown: resize.onKeyDown,
      onDoubleClick: resize.onDoubleClick,
    }),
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

describe("useDragResize keyboard support", () => {
  it("resizes within bounds with Arrow, Shift+Arrow, PageUp/PageDown, Home/End, and resets with Enter", () => {
    const onCommit = vi.fn();
    const el = mount(createElement(DragResizeFixture, { onCommit }));
    const sep = el.querySelector<HTMLDivElement>('[role="separator"]')!;

    expect(sep.getAttribute("aria-valuenow")).toBe("300");
    expect(sep.getAttribute("aria-valuemin")).toBe("200");
    expect(sep.getAttribute("aria-valuemax")).toBe("500");

    const evRight = key(sep, "ArrowRight");
    expect(evRight.defaultPrevented).toBe(true);
    expect(sep.getAttribute("aria-valuenow")).toBe("316");

    key(sep, "ArrowRight", { shiftKey: true });
    expect(sep.getAttribute("aria-valuenow")).toBe("380");

    key(sep, "ArrowLeft");
    expect(sep.getAttribute("aria-valuenow")).toBe("364");

    key(sep, "PageUp");
    expect(sep.getAttribute("aria-valuenow")).toBe("428");

    key(sep, "End");
    expect(sep.getAttribute("aria-valuenow")).toBe("500");

    // Clamps at max
    key(sep, "ArrowRight");
    expect(sep.getAttribute("aria-valuenow")).toBe("500");

    key(sep, "Home");
    expect(sep.getAttribute("aria-valuenow")).toBe("200");

    // Clamps at min
    key(sep, "ArrowLeft");
    expect(sep.getAttribute("aria-valuenow")).toBe("200");

    // Enter resets to defaultWidth
    const evEnter = key(sep, "Enter");
    expect(evEnter.defaultPrevented).toBe(true);
    expect(sep.getAttribute("aria-valuenow")).toBe("300");
    expect(onCommit).toHaveBeenLastCalledWith(300);
  });

  it("inverts ArrowLeft/ArrowRight when direction is left", () => {
    const el = mount(
      createElement(DragResizeFixture, { direction: "left", initial: 300 }),
    );
    const sep = el.querySelector<HTMLDivElement>('[role="separator"]')!;

    key(sep, "ArrowLeft");
    expect(sep.getAttribute("aria-valuenow")).toBe("316");

    key(sep, "ArrowRight");
    expect(sep.getAttribute("aria-valuenow")).toBe("300");
  });
});

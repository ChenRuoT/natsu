// @vitest-environment happy-dom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CompactRadioGroup } from "./CompactRadioGroup";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("CompactRadioGroup", () => {
  it("renders radiogroup semantics and 24px minimum hit-area classes", async () => {
    const onChange = vi.fn();
    await act(async () => {
      root.render(
        createElement(CompactRadioGroup<number>, {
          label: "Parallel workers",
          values: [1, 2, 3, 4],
          value: 2,
          onChange,
        }),
      );
    });

    const group = container.querySelector('[role="radiogroup"]');
    expect(group?.getAttribute("aria-label")).toBe("Parallel workers");

    const radios = Array.from(
      container.querySelectorAll<HTMLButtonElement>('button[role="radio"]'),
    );
    expect(radios).toHaveLength(4);
    for (const radio of radios) {
      expect(radio.className).toContain("min-h-6");
      expect(radio.className).toContain("min-w-6");
    }
    expect(radios[1].getAttribute("aria-checked")).toBe("true");
    expect(radios[1].tabIndex).toBe(0);
    expect(radios[0].getAttribute("aria-checked")).toBe("false");
    expect(radios[0].tabIndex).toBe(-1);

    await act(async () => radios[2].click());
    expect(onChange).toHaveBeenCalledWith(3);
  });

  it("supports arrow, Home, and End keyboard navigation", async () => {
    function Harness() {
      const [value, setValue] = useState(2);
      return createElement(CompactRadioGroup<number>, {
        label: "Running at once",
        values: [1, 2, 3, 4],
        value,
        onChange: setValue,
      });
    }

    await act(async () => {
      root.render(createElement(Harness));
    });

    const getRadios = () =>
      Array.from(
        container.querySelectorAll<HTMLButtonElement>('button[role="radio"]'),
      );

    getRadios()[1].focus();
    await act(async () => {
      getRadios()[1].dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
      );
    });
    expect(getRadios()[2].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(getRadios()[2]);

    await act(async () => {
      getRadios()[2].dispatchEvent(
        new KeyboardEvent("keydown", { key: "End", bubbles: true }),
      );
    });
    expect(getRadios()[3].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(getRadios()[3]);

    await act(async () => {
      getRadios()[3].dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
      );
    });
    expect(getRadios()[0].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(getRadios()[0]);

    await act(async () => {
      getRadios()[0].dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }),
      );
    });
    expect(getRadios()[3].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(getRadios()[3]);

    await act(async () => {
      getRadios()[3].dispatchEvent(
        new KeyboardEvent("keydown", { key: "Home", bubbles: true }),
      );
    });
    expect(getRadios()[0].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(getRadios()[0]);
  });
});

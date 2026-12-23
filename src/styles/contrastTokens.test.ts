import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import {
  THEME_DARK_LIGHTNESS_DEFAULT,
  THEME_DARK_LIGHTNESS_MAX,
  THEME_DARK_LIGHTNESS_MIN,
} from "../features/settings/model/appearance";

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const sn = s / 100;
  const ln = l / 100;
  const c = (1 - Math.abs(2 * ln - 1)) * sn;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = ln - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (h < 60) {
    r = c;
    g = x;
  } else if (h < 120) {
    r = x;
    g = c;
  } else if (h < 180) {
    g = c;
    b = x;
  } else if (h < 240) {
    g = x;
    b = c;
  } else if (h < 300) {
    r = x;
    b = c;
  } else {
    r = c;
    b = x;
  }
  return [r + m, g + m, b + m];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const linearize = (v: number) =>
    v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  return 0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b);
}

function contrastRatio(
  fg: [number, number, number],
  bg: [number, number, number],
): number {
  const l1 = relativeLuminance(fg);
  const l2 = relativeLuminance(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function readBlock(css: string, selector: string): string {
  const start = css.indexOf(selector);
  expect(start, `Missing CSS block for ${selector}`).toBeGreaterThanOrEqual(0);
  const open = css.indexOf("{", start);
  let depth = 0;
  for (let i = open; i < css.length; i++) {
    if (css[i] === "{") depth++;
    else if (css[i] === "}") {
      depth--;
      if (depth === 0) return css.slice(open + 1, i);
    }
  }
  throw new Error(`Unclosed CSS block for ${selector}`);
}

function readPercentVar(block: string, name: string): number {
  const match = block.match(new RegExp(`${name}:\\s*([0-9.]+)%`));
  expect(match, `Missing ${name} in CSS block`).not.toBeNull();
  return Number(match![1]);
}

describe("semantic muted text tokens", () => {
  const css = readFileSync(
    resolve(process.cwd(), "src/styles/index.css"),
    "utf8",
  ).replace(/\r\n/g, "\n");

  it("defines --color-content-secondary and --color-content-muted in @theme", () => {
    const themeBlock = readBlock(css, "@theme {");
    expect(themeBlock).toContain("--color-content-secondary:");
    expect(themeBlock).toContain("--content-secondary-lightness");
    expect(themeBlock).toContain("--color-content-muted:");
    expect(themeBlock).toContain("--content-muted-lightness");
  });

  it("meets WCAG 2.2 AA (4.5:1) across the full dark theme lightness range", () => {
    const rootBlock = readBlock(css, ":root {\n  --motion-reorder-duration:");
    const primaryL = readPercentVar(rootBlock, "--content-lightness");
    const secondaryL = readPercentVar(rootBlock, "--content-secondary-lightness");
    const mutedL = readPercentVar(rootBlock, "--content-muted-lightness");

    // Preserve a clear three-level visual hierarchy: primary > secondary > muted.
    expect(primaryL).toBeGreaterThan(secondaryL);
    expect(secondaryL).toBeGreaterThan(mutedL);

    for (let bgL = THEME_DARK_LIGHTNESS_MIN; bgL <= THEME_DARK_LIGHTNESS_MAX; bgL++) {
      const bg = hslToRgb(240, 0, bgL);
      expect(contrastRatio(hslToRgb(240, 0, mutedL), bg)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(hslToRgb(240, 0, secondaryL), bg)).toBeGreaterThanOrEqual(4.5);
    }

    const defaultBg = hslToRgb(240, 0, THEME_DARK_LIGHTNESS_DEFAULT);
    expect(contrastRatio(hslToRgb(240, 0, mutedL), defaultBg)).toBeGreaterThanOrEqual(5.5);
  });

  it("meets WCAG 2.2 AA (4.5:1) in light theme", () => {
    const lightBlock = readBlock(css, "html.theme-light {");
    const bgL = readPercentVar(lightBlock, "--background-lightness");
    const primaryL = readPercentVar(lightBlock, "--content-lightness");
    const secondaryL = readPercentVar(lightBlock, "--content-secondary-lightness");
    const mutedL = readPercentVar(lightBlock, "--content-muted-lightness");

    // In light theme, darker text has lower lightness: primary < secondary < muted.
    expect(primaryL).toBeLessThan(secondaryL);
    expect(secondaryL).toBeLessThan(mutedL);

    const bg = hslToRgb(240, 0, bgL);
    expect(contrastRatio(hslToRgb(240, 0, mutedL), bg)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(hslToRgb(240, 0, secondaryL), bg)).toBeGreaterThanOrEqual(4.5);
  });
});

import { describe, expect, it } from "vitest";
import { createGarden } from "./hydrangeaField";

const COLUMNS = 86;
const ROWS = 54;
const CLEAR_ROWS = 3;

function grown() {
  const garden = createGarden();
  garden.resize(COLUMNS, ROWS, CLEAR_ROWS);
  garden.settle();
  return garden;
}

function cell(pixels: Uint8ClampedArray, column: number, row: number) {
  const at = (row * COLUMNS + column) * 4;
  return { red: pixels[at], blue: pixels[at + 2], alpha: pixels[at + 3] };
}

/** Flower cells in a block of the grid, and their average red minus blue. */
function survey(pixels: Uint8ClampedArray, left: number, top: number) {
  let lit = 0;
  let warmth = 0;
  for (let row = top; row < top + ROWS / 2; row++) {
    for (let column = left; column < left + 28; column++) {
      const { red, blue, alpha } = cell(pixels, column, row);
      if (alpha <= 160) continue;
      lit++;
      warmth += red - blue;
    }
  }
  return { lit, warmth: warmth / lit };
}

describe("hydrangea light field", () => {
  it("keeps every cell faintly lit and the window controls clear", () => {
    const { pixels } = grown();
    for (let row = 0; row < ROWS; row++) {
      for (let column = 0; column < COLUMNS; column++) {
        const { alpha } = cell(pixels, column, row);
        expect(alpha).toBeGreaterThan(0);
        if (row < CLEAR_ROWS - 1) expect(alpha).toBeLessThan(96);
      }
    }
  });

  it("runs from glacier blue in the lower left to mist pink in the upper right", () => {
    const { pixels } = grown();
    const lowerLeft = survey(pixels, 0, ROWS / 2);
    const upperRight = survey(pixels, COLUMNS - 28, 0);
    expect(lowerLeft.lit).toBeGreaterThan(150);
    expect(upperRight.lit).toBeGreaterThan(150);
    expect(lowerLeft.warmth).toBeLessThan(-60);
    expect(upperRight.warmth).toBeGreaterThan(lowerLeft.warmth + 80);
  });

  it("blooms from the bare lattice", () => {
    const garden = createGarden();
    garden.resize(COLUMNS, ROWS, CLEAR_ROWS);
    expect(survey(garden.pixels, 0, ROWS / 2).lit).toBe(0);
    for (let frame = 0; frame < 24 * 4; frame++) garden.advance(1 / 24);
    expect(survey(garden.pixels, 0, ROWS / 2).lit).toBeGreaterThan(150);
  });

  it("is repeatable, and moves by relighting cells", () => {
    const first = grown();
    const second = grown();
    expect(second.pixels).toEqual(first.pixels);

    const before = first.pixels.slice();
    let lit = 0;
    let dimmed = 0;
    for (let frame = 0; frame < 24 * 4; frame++) first.advance(1 / 24);
    for (let at = 3; at < before.length; at += 4) {
      if (first.pixels[at] > 160 && before[at] < 96) lit++;
      if (first.pixels[at] < 96 && before[at] > 160) dimmed++;
    }
    expect(lit).toBeGreaterThan(20);
    expect(dimmed).toBeGreaterThan(20);
  });

  it("lights the cell under the pointer and fades over a few cells", () => {
    const garden = grown();
    // Open lattice above the panel, clear of every crown.
    const column = 46;
    const row = 9;
    const rest = cell(garden.pixels, column, row).alpha;
    for (let frame = 0; frame < 24; frame++) {
      garden.touch(column + 0.3, row + 0.6);
      garden.advance(1 / 24);
    }
    const ring = [0, 1, 2, 3, 6].map(
      (step) => cell(garden.pixels, column + step, row).alpha,
    );
    expect(ring[0]).toBeGreaterThan(235);
    expect(ring[1]).toBeLessThan(ring[0]);
    expect(ring[2]).toBeLessThan(ring[1]);
    expect(ring[3]).toBeLessThan(ring[2]);
    expect(ring[3]).toBeGreaterThan(rest);
    expect(ring[4]).toBeLessThan(96);

    garden.leave();
    for (let frame = 0; frame < 24 * 3; frame++) garden.advance(1 / 24);
    expect(cell(garden.pixels, column, row).alpha).toBeLessThan(96);
  });

  it("keeps its place in time when the window changes size", () => {
    const garden = grown();
    garden.resize(40, 50, 4);
    expect(garden.pixels).toHaveLength(40 * 50 * 4);
    // Already grown: the new layout appears without blooming again.
    let lit = 0;
    for (let at = 3; at < garden.pixels.length; at += 4) {
      if (garden.pixels[at] > 160) lit++;
    }
    expect(lit).toBeGreaterThan(100);
  });
});

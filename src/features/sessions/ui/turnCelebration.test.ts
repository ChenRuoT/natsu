import { describe, expect, it } from "vitest";
import { makeConstellation } from "./OrchestratorConstellation";
import { planStepCount } from "./PlanStepsBurst";
import { makeComb } from "./SwarmComb";
import { shouldCelebrateTurn } from "./turnCelebration";

const BUBBLES = [
  [60, 36],
  [320, 36],
  [576, 56],
  [720, 140],
];
const RANDOMS = [() => 0, () => 0.5, () => 0.999, Math.random];

describe("turn celebrations", () => {
  it("celebrates only a turn sent moments ago", () => {
    const now = 1_000_000;
    expect(shouldCelebrateTurn("fresh", now - 500, now)).toBe(true);
    expect(shouldCelebrateTurn("old", now - 60_000, now)).toBe(false);
    expect(shouldCelebrateTurn("unknown", undefined, now)).toBe(false);
  });

  it("fits a short plan into a narrow bubble and caps a wide one", () => {
    expect(planStepCount(40)).toBe(2);
    expect(planStepCount(260)).toBe(4);
    expect(planStepCount(900)).toBe(6);
  });

  it("keeps every orchestrator node inside the bubble", () => {
    for (const [width, height] of [
      [60, 36],
      [320, 36],
      [720, 140],
    ]) {
      for (const random of [() => 0, () => 0.999, Math.random]) {
        const { hub, nodes } = makeConstellation(width, height, random);
        expect(hub.y).toBeLessThanOrEqual(height);
        for (const node of nodes) {
          expect(node.x).toBeGreaterThanOrEqual(0);
          expect(node.x).toBeLessThanOrEqual(width);
          expect(node.y).toBeGreaterThanOrEqual(0);
          expect(node.y).toBeLessThanOrEqual(height);
        }
      }
    }
  });

  it("fans agents out from the lead before any of them hand off", () => {
    const { hub, nodes } = makeConstellation(480, 80, () => 0.5);
    const agents = nodes.filter((node) => !node.child);
    const children = nodes.filter((node) => node.child);
    expect(agents.every((node) => node.from === hub)).toBe(true);
    expect(children.length).toBeGreaterThan(0);
    for (const child of children) {
      const parent = agents.find(
        (agent) => agent.x === child.from.x && agent.y === child.from.y,
      );
      expect(parent).toBeDefined();
      expect(child.delay).toBeGreaterThanOrEqual(parent!.delay + parent!.draw);
    }
  });

  it("keeps every swarm cell inside the bubble and apart from the others", () => {
    for (const [width, height] of BUBBLES) {
      for (const random of RANDOMS) {
        const { radius, cells } = makeComb(width, height, random);
        expect(cells.length).toBeGreaterThanOrEqual(3);
        expect(cells.length).toBeLessThanOrEqual(7);
        const halfWidth = (radius * Math.sqrt(3)) / 2;
        cells.forEach((cell, index) => {
          expect(cell.x - halfWidth).toBeGreaterThanOrEqual(0);
          expect(cell.x + halfWidth).toBeLessThanOrEqual(width);
          expect(cell.y - radius).toBeGreaterThanOrEqual(0);
          expect(cell.y + radius).toBeLessThanOrEqual(height);
          for (const other of cells.slice(index + 1)) {
            expect(
              Math.hypot(cell.x - other.x, cell.y - other.y),
            ).toBeGreaterThan(radius * 2);
          }
        });
      }
    }
  });

  it("starts a swarm from more than one cell and has a pair answer each other", () => {
    for (const [width, height] of BUBBLES) {
      for (const random of RANDOMS) {
        const { cells, posts } = makeComb(width, height, random);
        const arrivals = cells.map((_, index) =>
          posts
            .filter((post) => post.to === index)
            .map((post) => post.depart + post.travel),
        );
        // A cell that speaks before any post reaches it started on its own.
        const voices = cells.filter(
          (cell, index) => cell.wake < Math.min(...arrivals[index]),
        );
        expect(voices.length).toBeGreaterThanOrEqual(2);
        expect(
          posts.some((post) =>
            posts.some(
              (other) => other.from === post.to && other.to === post.from,
            ),
          ),
        ).toBe(true);
      }
    }
  });

  it("wakes every swarm cell before any of them lifts off", () => {
    for (const [width, height] of BUBBLES) {
      for (const random of RANDOMS) {
        const { cells, posts, sync } = makeComb(width, height, random);
        const liftOff = Math.min(...cells.map((cell) => cell.lift));
        expect(sync).toBeLessThan(liftOff);
        cells.forEach((cell, index) => {
          expect(cell.wake).toBeGreaterThan(cell.appear);
          expect(cell.wake).toBeLessThan(liftOff);
          expect(
            posts.some((post) => post.from === index || post.to === index),
          ).toBe(true);
        });
        for (const post of posts) {
          expect(post.depart).toBeGreaterThanOrEqual(cells[post.from].wake);
          expect(post.depart + post.travel).toBeLessThan(sync);
        }
      }
    }
  });

  it("ripples from every swarm cell into the cells beside it, fainter further out", () => {
    for (const [width, height] of BUBBLES) {
      for (const random of RANDOMS) {
        const { step, cells, ripples } = makeComb(width, height, random);
        const away = (
          ripple: { x: number; y: number },
          cell: (typeof cells)[0],
        ) => Math.hypot(ripple.x - cell.x, ripple.y - cell.y);
        const firstWake = Math.min(...cells.map((cell) => cell.wake));
        for (const cell of cells) {
          // The cells beside it on the honeycomb light up once it is awake.
          const beside = ripples.filter(
            (ripple) => Math.abs(away(ripple, cell) - step) < 0.01,
          );
          expect(beside.length).toBeGreaterThan(0);
          expect(
            beside.some(
              (ripple) => ripple.ring === 1 && ripple.at >= cell.wake,
            ),
          ).toBe(true);
        }
        for (const ripple of ripples) {
          expect(ripple.at).toBeGreaterThanOrEqual(firstWake);
          // A ripple never lands on a speaking cell.
          for (const cell of cells) {
            expect(away(ripple, cell)).toBeGreaterThan(step - 0.01);
          }
        }
        const strengths = (ring: number) =>
          ripples
            .filter((ripple) => ripple.ring === ring)
            .map((r) => r.strength);
        expect(strengths(2).length).toBeGreaterThan(0);
        expect(Math.max(...strengths(2))).toBeLessThan(
          Math.min(...strengths(1)),
        );
      }
    }
  });

  it("fits a single cell into a bubble too narrow for two", () => {
    const { cells, posts } = makeComb(30, 36, () => 0.5);
    expect(cells).toHaveLength(1);
    expect(posts).toHaveLength(0);
  });
});

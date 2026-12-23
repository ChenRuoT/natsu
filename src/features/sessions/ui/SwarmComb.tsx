import { useMemo, useRef, type CSSProperties } from "react";
import { useCelebrationBox, useTurnCelebration } from "./turnCelebration";

const RADIUS = 7;
// Every cell sits on one honeycomb, a thin gap from the next, so a ripple
// from a cell finds its neighbors exactly beside it.
const STEP = RADIUS * Math.sqrt(3) + 2;
const ROW = (STEP * Math.sqrt(3)) / 2;
// The narrowest stretch of the bubble one speaking cell gets.
const PITCH = RADIUS * 2 + 3;
const EDGE = 2;
// What a seat right beside another speaking cell costs, in px squared.
const CROWDED = 15 * 15;
const APPEAR_MS = 250;
const APPEAR_SPREAD_MS = 110;
const FIRST_POST_MS = 620;
const SECOND_VOICE_MS = 90;
const PAUSE_MS = 50;
const WAVE_END_MS = 1650;
// A few cells finish talking sooner, so the rest follows the last post.
const SYNC_AFTER_MS = 150;
const LIFT_AFTER_MS = 350;
const LIFT_SPREAD_MS = 220;
const FLIGHT_MS = 800;
// The longest burst: the last cell's lift-off plus its flight out of the bubble.
const CELEBRATE_MS = WAVE_END_MS + SYNC_AFTER_MS + LIFT_AFTER_MS + LIFT_SPREAD_MS + FLIGHT_MS + 30;
// A waking cell stirs the ring of cells around it, then the ring beyond,
// each fainter than the last.
const RIPPLE_STEP_MS = 120;
const RIPPLE_MS = 680;
const WAKE_RIPPLE = [0.78, 0.36];
// A post landing on a cell that is already awake, and the shared pulse.
const ECHO_RIPPLE = 0.4;
const SYNC_RIPPLE = 0.5;
// How far inside a cell a post starts and lands.
const DOCK = RADIUS * 0.85;
const LANE = 2.5;
const POST_TAIL = 14;
const POST_HEAD = 4;
const HEX_PATH = hexPath(RADIUS);

type Point = { x: number; y: number };
/** A cell's place on the honeycomb, in axial coordinates. */
type Hex = { q: number; r: number };

const AROUND: Hex[] = [
  { q: 1, r: 0 },
  { q: 1, r: -1 },
  { q: 0, r: -1 },
  { q: -1, r: 0 },
  { q: -1, r: 1 },
  { q: 0, r: 1 },
];

export type CombCell = Point & {
  /** When its outline starts drawing. */
  appear: number;
  /** When it first speaks or is first reached by a post. */
  wake: number;
  /** When it leaves the bubble. */
  lift: number;
  drift: number;
  /** Which of the six corners the outline starts from. */
  turn: number;
};

export type CombPost = {
  from: number;
  to: number;
  start: Point;
  end: Point;
  depart: number;
  travel: number;
};

/** A neighboring cell lighting up for a moment as a ripple passes. */
export type CombRipple = Point & {
  at: number;
  /** How many cells it is from the cell that stirred it. */
  ring: number;
  strength: number;
};

export type Comb = {
  radius: number;
  /** The distance between two neighboring cells. */
  step: number;
  cells: CombCell[];
  posts: CombPost[];
  ripples: CombRipple[];
  /** When every cell is awake and they pulse together. */
  sync: number;
};

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function hexPath(radius: number): string {
  const points = Array.from({ length: 6 }, (_, i) => {
    const angle = (Math.PI / 3) * i - Math.PI / 2;
    return `${(Math.cos(angle) * radius).toFixed(2)} ${(Math.sin(angle) * radius).toFixed(2)}`;
  });
  return `M${points.join("L")}Z`;
}

function hexDistance(a: Hex, b: Hex): number {
  return (Math.abs(a.q - b.q) + Math.abs(a.r - b.r) + Math.abs(a.q + a.r - b.q - b.r)) / 2;
}

/** The cells exactly `radius` steps from `center`. */
function hexRing(center: Hex, radius: number): Hex[] {
  const cells: Hex[] = [];
  let q = center.q + AROUND[4].q * radius;
  let r = center.r + AROUND[4].r * radius;
  for (const side of AROUND) {
    for (let i = 0; i < radius; i++) {
      cells.push({ q, r });
      q += side.q;
      r += side.r;
    }
  }
  return cells;
}

/**
 * A few separate cells of one honeycomb, spread across the bubble with none
 * of them at its center. Two speak first; posts hop between neighbors until
 * every cell is awake, and at least one pair answers each other. Each cell
 * that wakes sends a ripple through the cells around it.
 */
export function makeComb(width: number, height: number, random: () => number = Math.random): Comb {
  const halfWidth = (RADIUS * Math.sqrt(3)) / 2 + EDGE;
  const halfHeight = RADIUS + EDGE;
  const middle = height / 2;
  // Two rows straddle the middle, so a one-line bubble holds both in full.
  const top = middle - ROW / 2;
  const left = random() * STEP;
  const place = ({ q, r }: Hex): Point => ({
    x: left + STEP * (q + r / 2),
    y: top + ROW * r,
  });

  // Seats are the cells that fit inside the bubble whole.
  const seats: Hex[] = [];
  for (
    let r = Math.ceil((halfHeight - top) / ROW);
    r <= Math.floor((height - halfHeight - top) / ROW);
    r++
  ) {
    for (
      let q = Math.ceil((halfWidth - left) / STEP - r / 2);
      q <= Math.floor((width - halfWidth - left) / STEP - r / 2);
      q++
    ) {
      seats.push({ q, r });
    }
  }
  if (!seats.length) {
    const r = Math.round((middle - top) / ROW);
    seats.push({ q: Math.round((width / 2 - left) / STEP - r / 2), r });
  }

  const count = Math.max(
    1,
    Math.min(clamp(Math.round(width / 80), 3, 7), Math.floor(width / PITCH), seats.length),
  );
  const column = width / count;
  const jitter = Math.max(0, Math.min(column * 0.25, (column - PITCH) / 2));
  // Neighbors alternate above and below the middle.
  const sway = clamp(height * 0.2, 0, Math.max(0, middle - halfHeight));
  const first = random() < 0.5 ? -1 : 1;
  const taken: Hex[] = [];
  for (let i = 0; i < count; i++) {
    const x = (i + 0.5) * column + (random() * 2 - 1) * jitter;
    const y = middle + (i % 2 ? -first : first) * sway * (0.75 + random() * 0.25);
    let best: Hex | undefined;
    let bestCost = Infinity;
    for (const seat of seats) {
      const near = Math.min(...taken.map((other) => hexDistance(other, seat)));
      if (near === 0) continue;
      const point = place(seat);
      const cost = (point.x - x) ** 2 + (point.y - y) ** 2 + (near === 1 ? CROWDED : 0);
      if (cost < bestCost) {
        best = seat;
        bestCost = cost;
      }
    }
    if (best) taken.push(best);
  }
  taken.sort((a, b) => place(a).x - place(b).x || a.r - b.r);
  const cells: CombCell[] = taken.map((hex) => ({
    ...place(hex),
    appear: APPEAR_MS + random() * APPEAR_SPREAD_MS,
    wake: FIRST_POST_MS,
    lift: random() * LIFT_SPREAD_MS,
    drift: (random() - 0.5) * 16,
    turn: Math.floor(random() * 6),
  }));

  const posts: CombPost[] = [];
  const travel = (a: number, b: number) =>
    clamp(110 + Math.hypot(cells[a].x - cells[b].x, cells[a].y - cells[b].y) * 1.3, 170, 280);
  /** Posts that cross each other keep to their own side of the gap. */
  const send = (from: number, to: number, depart: number, lane = 0) => {
    const a = cells[from];
    const b = cells[to];
    const length = Math.hypot(b.x - a.x, b.y - a.y) || 1;
    const ux = (b.x - a.x) / length;
    const uy = (b.y - a.y) / length;
    const duration = travel(from, to);
    posts.push({
      from,
      to,
      start: {
        x: a.x + ux * DOCK - uy * lane * LANE,
        y: a.y + uy * DOCK + ux * lane * LANE,
      },
      end: {
        x: b.x - ux * DOCK - uy * lane * LANE,
        y: b.y - uy * DOCK + ux * lane * LANE,
      },
      depart,
      travel: duration,
    });
    return depart + duration;
  };
  /** A post that wakes each cell it reaches, which then passes it on. */
  const relay = (from: number, to: number) => {
    const step = to > from ? 1 : -1;
    for (let i = from; i !== to; i += step) {
      cells[i + step].wake = send(i, i + step, cells[i].wake + PAUSE_MS);
    }
  };

  if (cells.length === 2) {
    const speaker = random() < 0.5 ? 0 : 1;
    relay(speaker, 1 - speaker);
    send(1 - speaker, speaker, cells[1 - speaker].wake + PAUSE_MS);
  } else if (cells.length > 2) {
    const last = cells.length - 1;
    const half = Math.floor(cells.length / 2);
    // Two voices from different halves, never next to each other.
    let low = Math.floor(random() * half);
    let high = Math.max(low + 2, Math.ceil(cells.length / 2) + Math.floor(random() * half));
    const lowFirst = random() < 0.5;
    cells[low].wake = FIRST_POST_MS + (lowFirst ? 0 : SECOND_VOICE_MS);
    cells[high].wake = FIRST_POST_MS + (lowFirst ? SECOND_VOICE_MS : 0);
    relay(low, 0);
    relay(high, last);
    // The two voices work toward each other, the earlier one moving first.
    const reach = (from: number, to: number) => cells[from].wake + PAUSE_MS + travel(from, to);
    while (high - low > 3) {
      if (reach(low, low + 1) <= reach(high, high - 1)) {
        relay(low, low + 1);
        low += 1;
      } else {
        relay(high, high - 1);
        high -= 1;
      }
    }
    if (high - low === 3) {
      relay(low, low + 1);
      relay(high, high - 1);
      low += 1;
      high -= 1;
    }
    if (high - low === 1) {
      // They meet in a gap and post to each other at the same moment.
      const depart = Math.max(cells[low].wake, cells[high].wake) + PAUSE_MS;
      send(low, high, depart, 1);
      send(high, low, depart, 1);
    } else {
      // Both reach the same cell; it answers the later one, or both in a trio.
      const between = low + 1;
      const fromLow = send(low, between, cells[low].wake + PAUSE_MS);
      const fromHigh = send(high, between, cells[high].wake + PAUSE_MS);
      cells[between].wake = Math.min(fromLow, fromHigh);
      const answer = Math.max(fromLow, fromHigh) + PAUSE_MS;
      if (last === 2 || fromLow >= fromHigh) send(between, low, answer);
      if (last === 2 || fromLow < fromHigh) send(between, high, answer);
    }
    // Posts also skip past a neighbor: anyone can reach anyone.
    if (cells.length >= 4) {
      const pairs = cells.length - 2;
      const skip = Math.floor(random() * pairs);
      const starts =
        cells.length >= 6
          ? [skip, (skip + 1 + Math.floor(random() * (pairs - 1))) % pairs]
          : [skip];
      starts.forEach((start, index) => {
        const [from, to] = random() < 0.5 ? [start, start + 2] : [start + 2, start];
        send(from, to, Math.max(cells[from].wake, cells[to].wake) + PAUSE_MS + 80 * (index + 1));
      });
    }
  }

  // However many hops it took, the last post lands in time for the lift-off.
  let end = Math.max(FIRST_POST_MS, ...posts.map((post) => post.depart + post.travel));
  if (end > WAVE_END_MS) {
    const scale = (WAVE_END_MS - FIRST_POST_MS) / (end - FIRST_POST_MS);
    const fit = (time: number) => FIRST_POST_MS + (time - FIRST_POST_MS) * scale;
    for (const cell of cells) cell.wake = fit(cell.wake);
    for (const post of posts) {
      post.depart = fit(post.depart);
      post.travel *= scale;
    }
    end = WAVE_END_MS;
  }
  const sync = end + SYNC_AFTER_MS;
  for (const cell of cells) cell.lift += sync + LIFT_AFTER_MS;

  // Ripples light the cells between the speaking ones, never those themselves.
  const speaking = new Set(taken.map(({ q, r }) => `${q},${r}`));
  const ripples = new Map<string, CombRipple>();
  const stir = (from: number, ring: number, at: number, strength: number) => {
    for (const hex of hexRing(taken[from], ring)) {
      const id = `${hex.q},${hex.r}`;
      const point = place(hex);
      if (
        speaking.has(id) ||
        point.x < -RADIUS ||
        point.x > width + RADIUS ||
        point.y < -RADIUS ||
        point.y > height + RADIUS
      )
        continue;
      // Two ripples reaching a cell at the same moment show as the stronger.
      const moment = `${id}@${Math.round(at / 40)}`;
      if ((ripples.get(moment)?.strength ?? 0) < strength)
        ripples.set(moment, { ...point, at, ring, strength });
    }
  };
  cells.forEach((cell, index) => {
    WAKE_RIPPLE.forEach((strength, ring) => {
      stir(index, ring + 1, cell.wake + RIPPLE_STEP_MS * ring, strength);
    });
    for (const post of posts) {
      const landed = post.depart + post.travel;
      if (post.to === index && landed > cell.wake + RIPPLE_STEP_MS)
        stir(index, 1, landed, ECHO_RIPPLE);
    }
    stir(index, 1, sync, SYNC_RIPPLE);
  });
  return {
    radius: RADIUS,
    step: STEP,
    cells,
    posts,
    ripples: [...ripples.values()],
    sync,
  };
}

function Hex({ className, turn = 0 }: { className: string; turn?: number }) {
  return (
    <svg aria-hidden="true" viewBox="-9 -9 18 18" className="swarm-cell-hex">
      <path className={className} d={HEX_PATH} pathLength={1} transform={`rotate(${turn * 60})`} />
    </svg>
  );
}

/**
 * A one-shot burst inside a freshly sent Swarm turn: a few separate honeycomb
 * cells outline themselves all at once, posts hop across the gaps and light
 * each cell they reach, every waking cell ripples through the cells around
 * it, and once all are awake they lift off past the bubble's top edge, each
 * on its own.
 */
export function SwarmComb({ blockId, startedAt }: { blockId: string; startedAt?: number }) {
  const ref = useRef<HTMLSpanElement>(null);
  const active = useTurnCelebration(blockId, startedAt, CELEBRATE_MS);
  const box = useCelebrationBox(ref, active);
  const comb = useMemo(() => (box ? makeComb(box.width, box.height) : null), [box]);

  if (!active) return null;
  return (
    <span aria-hidden ref={ref} className="swarm-comb">
      {box && comb ? (
        <>
          <svg
            aria-hidden="true"
            className="swarm-field"
            width={box.width}
            height={box.height}
            viewBox={`0 0 ${box.width} ${box.height}`}
          >
            {comb.ripples.map((ripple, index) => (
              // The group places the cell, so it grows from its own center.
              // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
              <g key={index} transform={`translate(${ripple.x} ${ripple.y})`}>
                <path
                  className="swarm-ripple"
                  d={HEX_PATH}
                  style={
                    {
                      "--delay": `${ripple.at}ms`,
                      "--ripple": `${RIPPLE_MS}ms`,
                      "--peak": ripple.strength,
                    } as CSSProperties
                  }
                />
              </g>
            ))}
            {comb.posts.map((post, index) => {
              const length = Math.hypot(post.end.x - post.start.x, post.end.y - post.start.y);
              const line = {
                x1: post.start.x,
                y1: post.start.y,
                x2: post.end.x,
                y2: post.end.y,
                style: {
                  "--gap": length + 8,
                  "--head-end": -length,
                  "--tail-end": POST_TAIL - POST_HEAD - length,
                  "--delay": `${post.depart}ms`,
                  "--travel": `${post.travel}ms`,
                } as CSSProperties,
              };
              return (
                // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
                <g key={index}>
                  <line className="swarm-post-tail" {...line} />
                  <line className="swarm-post-head" {...line} />
                </g>
              );
            })}
          </svg>
          {comb.cells.map((cell, index) => (
            <span
              // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
              key={index}
              className="swarm-cell"
              style={
                {
                  left: cell.x,
                  top: cell.y,
                  "--delay": `${cell.appear}ms`,
                  "--wake": `${cell.wake}ms`,
                  "--sync": `${comb.sync}ms`,
                  "--lift": `${cell.lift}ms`,
                  "--flight": `${FLIGHT_MS}ms`,
                  "--drift": `${cell.drift}px`,
                  "--rise": `${-(cell.y + comb.radius + 10)}px`,
                } as CSSProperties
              }
            >
              <span className="swarm-cell-body">
                <Hex className="swarm-cell-fill" />
                <Hex className="swarm-cell-edge" turn={cell.turn} />
              </span>
            </span>
          ))}
        </>
      ) : null}
    </span>
  );
}

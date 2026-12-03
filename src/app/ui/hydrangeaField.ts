// The first-launch garden as a light field: every grid cell gets a colour and a
// brightness, and nothing but those values ever changes. No DOM in here.

const TAU = Math.PI * 2;
const LEVELS = 48;
const HUE_STEPS = 16;

// Shadow, full colour and bloom highlight, from glacier through mist.
const PIGMENTS = [
  [58, 82, 132, 128, 195, 248, 222, 246, 255],
  [66, 70, 127, 150, 172, 239, 224, 235, 255],
  [83, 67, 131, 180, 174, 247, 239, 230, 255],
  [109, 71, 126, 216, 160, 222, 252, 222, 244],
  [126, 73, 111, 242, 160, 191, 255, 231, 228],
] as const;
const MAX_HUE = PIGMENTS.length - 1;
const HUES = MAX_HUE * HUE_STEPS + 1;

// Florets are the same size in every head, so the whole garden shares one
// texture. A crown is described on a disc 14 units in radius.
const CROWN = 14;
const FLORET_SIZE = 5;
const FLORET_AREA = 46;

// Where the flower heads grow: x and y as fractions of the window, radius as a
// fraction of the garden scale, then brightness. Two large heads hold the
// diagonal; smaller, dimmer ones trail along the edges behind them.
const BEDS = [
  [0.14, 0.07, 0.125, 0.46],
  [0.42, -0.03, 0.11, 0.4],
  [0.57, 1.04, 0.125, 0.46],
  [0.87, 0.99, 0.15, 0.5],
  [-0.01, 0.4, 0.17, 0.62],
  [0.69, 0.02, 0.165, 0.62],
  [1.01, 0.64, 0.19, 0.7],
  [0.31, 1.0, 0.2, 0.74],
  [0.1, 0.79, 0.285, 1],
  [0.9, 0.27, 0.265, 1],
] as const;

const LAMP_REACH = 4.5;
const FALL = 0.2;
const RISE = 0.62;
const WIND_PERIODS = [13, 21] as const;

interface Head {
  x: number;
  y: number;
  radius: number;
  gain: number;
  turn: number;
  mirror: number;
  period: number;
  phase: number;
  delay: number;
  seed: number;
  /** x, y and size of each floret at rest, in crown units. */
  florets: Float32Array;
}

interface Petal {
  x: number;
  y: number;
  speed: number;
  age: number;
  life: number;
  seed: number;
}

function clamp(value: number) {
  return value < 0 ? 0 : value > 1 ? 1 : value;
}

function smooth(value: number) {
  const t = clamp(value);
  return t * t * (3 - 2 * t);
}

function random(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function buildRamp() {
  const ramp = new Uint8Array(HUES * LEVELS * 4);
  const ambient = new Uint8Array(HUES * 3);
  for (let h = 0; h < HUES; h++) {
    const position = h / HUE_STEPS;
    const low = PIGMENTS[Math.min(MAX_HUE - 1, Math.floor(position))];
    const high = PIGMENTS[Math.min(MAX_HUE, Math.floor(position) + 1)];
    const blend = position - Math.min(MAX_HUE - 1, Math.floor(position));
    const pigment = low.map((v, i) => v + (high[i] - v) * blend);
    for (let level = 0; level < LEVELS; level++) {
      const energy = level / (LEVELS - 1);
      const from = energy < 0.64 ? 0 : 3;
      const t = energy < 0.64 ? energy / 0.64 : (energy - 0.64) / 0.36;
      const at = (h * LEVELS + level) * 4;
      for (let c = 0; c < 3; c++) {
        ramp[at + c] = Math.round(
          pigment[from + c] + (pigment[from + 3 + c] - pigment[from + c]) * t,
        );
      }
      ramp[at + 3] = Math.round(250 * Math.min(1, energy / 0.68));
    }
    // Unlit cells carry a greyed mid-tone, so the lattice reads on light and dark.
    for (let c = 0; c < 3; c++) {
      const tone = pigment[c] + (pigment[3 + c] - pigment[c]) * 0.72;
      ambient[h * 3 + c] = Math.round(tone * 0.7 + [136, 143, 163][c] * 0.3);
    }
  }
  return { ramp, ambient };
}

const { ramp: RAMP, ambient: AMBIENT } = buildRamp();

export interface Garden {
  readonly columns: number;
  readonly rows: number;
  /** One RGBA texel per cell, straight alpha. */
  readonly pixels: Uint8ClampedArray;
  /** Lays the beds out again for a new grid. Time and bloom carry over. */
  resize(columns: number, rows: number, clearRows: number): void;
  /** Moves the garden forward and repaints `pixels`. */
  advance(seconds: number): void;
  /** Jumps to the fully grown garden at rest, with no afterglow. */
  settle(): void;
  /**
   * Holds a lamp at a grid position, in cells. The cell under it shines at
   * full strength and the few cells around it fade with distance.
   */
  touch(column: number, row: number): void;
  /** Puts the lamp out, as when the pointer leaves the window. */
  leave(): void;
}

export function createGarden(seed = 0x6e61): Garden {
  let columns = 0;
  let rows = 0;
  let clearRows = 0;
  let heads: Head[] = [];
  let petals: Petal[] = [];
  let pixels = new Uint8ClampedArray(0);
  let glow = new Float32Array(0); // what the cell shows now
  let tint = new Float32Array(0);
  let aim = new Float32Array(0); // what the flowers ask of it this frame
  let aimTint = new Float32Array(0);
  let halo = new Float32Array(0);
  let grain = new Float32Array(0);
  let time = 0;
  let bloom = 0;
  let windX = 1;
  let windY = 0;
  let windFrom = 0;
  let windSpan = 1;
  let touchX = 0;
  let touchY = 0;
  let touching = false;
  let touched = 0; // how brightly the lamp burns, eased towards `touching`
  const gusts = [0, 0];
  const dice = random(seed ^ 0x9e3779b9);

  const along = (x: number, y: number) => x * windX + y * windY;

  const hueAt = (x: number, y: number) =>
    MAX_HUE * clamp(0.5 + 0.62 * (x / columns - y / rows));

  function gustAt(position: number) {
    let total = 0;
    for (let i = 0; i < gusts.length; i++) {
      const d = (position - gusts[i]) / 11;
      total += (i ? 0.55 : 1) * Math.exp(-d * d);
    }
    return total;
  }

  function resize(nextColumns: number, nextRows: number, nextClear: number) {
    columns = nextColumns;
    rows = nextRows;
    clearRows = nextClear;
    const size = columns * rows;
    pixels = new Uint8ClampedArray(size * 4);
    glow = new Float32Array(size);
    tint = new Float32Array(size);
    aim = new Float32Array(size);
    aimTint = new Float32Array(size);
    halo = new Float32Array(size);
    grain = new Float32Array(size);

    const length = Math.hypot(columns, rows * 0.8);
    windX = columns / length;
    windY = (-rows * 0.8) / length;
    windFrom = along(0, rows);
    windSpan = along(columns, 0) - windFrom;

    const scale = Math.max(40, Math.min(rows, columns * 0.62));
    const narrow = Math.max(0, 64 - columns) * 0.3;
    const pick = random(seed);
    heads = BEDS.map(([fx, fy, size, gain], index) => {
      const x = fx * columns + (fx < 0.5 ? -narrow : narrow);
      const y = fy * rows;
      const radius = size * scale;
      // Wind the florets outwards like sunflower seeds.
      const count = Math.max(
        9,
        Math.round((radius * radius * 3) / FLORET_AREA),
      );
      const florets = new Float32Array(count * 3);
      for (let i = 0; i < count; i++) {
        const reach = 0.92 * Math.sqrt((i + 0.6) / count);
        florets[i * 3] = CROWN * reach * Math.cos(i * 2.39996);
        florets[i * 3 + 1] = (CROWN - 1) * reach * Math.sin(i * 2.39996);
        florets[i * 3 + 2] = (FLORET_SIZE * CROWN) / radius;
      }
      return {
        x,
        y,
        radius,
        gain,
        turn: (pick() - 0.5) * 1.2,
        mirror: index % 2 ? 1 : -1,
        period: 11 + 3 * pick(),
        phase: -along(x, y) * 0.07 + pick() * 0.8,
        delay: (1 - gain) * 0.9 + pick() * 0.25,
        seed: pick() * TAU,
        florets,
      };
    });

    const noise = random(seed ^ 0x51ed);
    for (let row = 0; row < rows; row++) {
      for (let col = 0; col < columns; col++) {
        const cell = row * columns + col;
        grain[cell] = noise() * 2 - 1;
        let light = 0;
        for (const head of heads) {
          const reach = head.radius * 1.35;
          const d = Math.hypot(col + 0.5 - head.x, row + 0.5 - head.y) / reach;
          if (d < 2.2) light += head.gain * Math.exp(-d * d);
        }
        halo[cell] = light;
      }
    }

    const count = Math.round((columns * rows) / 240);
    petals = Array.from({ length: count }, () => {
      const petal = release();
      petal.age = dice() * petal.life * 0.7;
      const drift = petal.age * petal.speed;
      petal.x += windX * drift;
      petal.y += windY * drift;
      return petal;
    });
  }

  function release(): Petal {
    const petal = {
      x: 0,
      y: 0,
      speed: 3.2 + 3.4 * dice(),
      age: 0,
      life: 7 + 6 * dice(),
      seed: dice() * TAU,
    };
    if (dice() < 0.4 || !heads.length) {
      // Blown in from beds beyond the lower-left of the window.
      const edge = dice() * (columns + rows);
      petal.x = edge < rows ? -1 : edge - rows;
      petal.y = edge < rows ? edge : rows + 1;
    } else {
      const head =
        heads[heads.length - 1 - Math.floor(dice() * dice() * heads.length)];
      const angle = dice() * TAU;
      const reach = head.radius * Math.sqrt(dice()) * 0.8;
      petal.x = head.x + Math.cos(angle) * reach;
      petal.y = head.y + Math.sin(angle) * reach;
    }
    return petal;
  }

  function illuminate(
    x: number,
    y: number,
    depth: number,
    radius: number,
    angle: number,
    opening: number,
    hue: number,
    tone: number,
    gain: number,
    sunX: number,
    sunY: number,
  ) {
    const tilt = 0.74 + 0.22 * clamp(depth / 11);
    const top = Math.max(0, Math.floor(y - radius - 1));
    const bottom = Math.min(rows, Math.ceil(y + radius + 1));
    const left = Math.max(0, Math.floor(x - radius - 1));
    const right = Math.min(columns, Math.ceil(x + radius + 1));
    for (let row = top; row < bottom; row++) {
      for (let col = left; col < right; col++) {
        const dx = (col + 0.5 - x) / radius;
        const dy = (row + 0.5 - y) / (radius * tilt);
        const distance = Math.hypot(dx, dy);
        if (distance > 1.5) continue;
        // Four rounded lobes share one little eye. As the floret opens, the
        // tips spread and the valleys between neighbouring flowers deepen.
        const turn = Math.atan2(dy, dx) - angle + Math.PI / 4;
        const fold =
          turn - Math.floor(turn / (Math.PI / 2)) * (Math.PI / 2) - Math.PI / 4;
        const reach = (distance * Math.cos(fold) - 0.42) / 0.61;
        const across = (distance * Math.sin(fold)) / (0.43 - 0.1 * opening);
        const ellipse = Math.hypot(reach, across);
        const cover = clamp(0.5 + (1 - ellipse) * radius * 0.65);
        if (cover === 0) continue;
        // Petals are flat with a dark rim, which keeps neighbours apart.
        const face = clamp((1 - ellipse) * 1.5);
        const eye = Math.exp(-10 * distance * distance);
        const energy =
          gain *
          clamp(
            tone * (0.5 + 0.5 * face - 0.6 * eye) +
              0.4 * (sunX * dx + sunY * dy),
          );
        const cell = row * columns + col;
        if (cover >= 0.5 || aim[cell] === 0) aimTint[cell] = hue;
        aim[cell] += cover * (energy - aim[cell]);
      }
    }
  }

  // The shaded heart of a crown, seen through the gaps between its florets.
  function embody(x: number, y: number, radius: number, gain: number) {
    const top = Math.max(0, Math.floor(y - radius - 1));
    const bottom = Math.min(rows, Math.ceil(y + radius + 1));
    const left = Math.max(0, Math.floor(x - radius - 1));
    const right = Math.min(columns, Math.ceil(x + radius + 1));
    for (let row = top; row < bottom; row++) {
      for (let col = left; col < right; col++) {
        const dx = col + 0.5 - x;
        const dy = (row + 0.5 - y) * (CROWN / (CROWN - 1));
        const cover = clamp(radius - Math.hypot(dx, dy) + 0.5);
        if (cover === 0) continue;
        const cell = row * columns + col;
        const energy = gain * (0.3 - (0.06 * (dx + dy)) / radius);
        if (cover >= 0.5 || aim[cell] === 0) {
          aimTint[cell] = hueAt(col, row);
        }
        aim[cell] += cover * (energy - aim[cell]);
      }
    }
  }

  const order: number[] = [];
  let placed = new Float32Array(0);

  function grow(head: Head) {
    const open = smooth((bloom - head.delay) / 1.6);
    if (open === 0) return;
    const k = head.radius / CROWN;
    const gust = gustAt(along(head.x, head.y));
    const near =
      touched *
      Math.exp(
        -((head.x - touchX) ** 2 + (head.y - touchY) ** 2) /
          (head.radius * 1.6) ** 2,
      );
    const phase = (TAU * time) / head.period + head.phase;
    // Near and far florets take different paths as the crown nods and turns.
    const yaw = 0.44 * Math.sin(phase) + 0.13 * Math.sin(2 * phase + 0.5);
    const nod = 0.28 * Math.cos(phase - 0.35);
    const lean = 2.6 * gust;
    const driftX =
      3.7 * Math.sin(phase - 0.5) + 1.1 * Math.cos(2 * phase) + windX * lean;
    const driftY =
      2.7 * Math.sin(phase + 1.1) +
      0.8 * Math.cos(2 * phase - 0.4) +
      windY * lean;
    const cosTurn = Math.cos(head.turn);
    const sinTurn = Math.sin(head.turn);
    const quick = head.mirror > 0 ? 1 : 2;
    const spread = 0.5 + 0.5 * open;
    embody(
      head.x + k * driftX,
      head.y + k * driftY,
      head.radius * spread * 0.86,
      head.gain * open,
    );
    const count = head.florets.length / 3;
    if (placed.length < count * 7) placed = new Float32Array(count * 7);
    order.length = 0;

    for (let i = 0; i < count; i++) {
      order.push(i);
      const x0 = head.florets[i * 3] * head.mirror;
      const y0 = head.florets[i * 3 + 1];
      let x = x0 * cosTurn - y0 * sinTurn;
      let y = x0 * sinTurn + y0 * cosTurn;
      let z = 8.5 * Math.sqrt(Math.max(0, 1 - (x0 / 14) ** 2 - (y0 / 13) ** 2));
      if (i % 3 === 2) z -= 3.5; // Glimpsed when its neighbours part.
      const wave =
        quick * phase +
        head.mirror * (x * 0.22 - y * 0.28) +
        0.7 * Math.sin(i * 2.4 + head.seed);
      const opening =
        clamp(0.5 + 0.5 * Math.sin(wave) + 0.35 * gust + 0.5 * near) * open;
      x += 1.25 * Math.sin(wave - 0.8) + 0.1 * x * Math.cos(phase + y * 0.18);
      y += 0.95 * Math.cos(wave) + 0.11 * y * Math.sin(phase - x * 0.14);
      z += 1.5 * opening;
      const rx = x * Math.cos(yaw) + (z - 4) * Math.sin(yaw);
      const rz = z * Math.cos(yaw) - x * Math.sin(yaw);
      const ry = y * Math.cos(nod) - (rz - 4) * Math.sin(nod);
      const at = i * 7;
      placed[at] = head.x + k * (driftX + spread * rx);
      placed[at + 1] = head.y + k * (driftY + spread * ry);
      placed[at + 2] = rz * Math.cos(nod) + y * Math.sin(nod);
      placed[at + 3] =
        k *
        head.florets[i * 3 + 2] *
        (0.74 + 0.4 * opening) *
        (0.35 + 0.65 * open);
      placed[at + 4] = i * 2.4 + head.turn + 0.4 * Math.sin(wave - 0.35);
      placed[at + 5] = opening;
      // The whole crown is a ball lit from the upper left.
      placed[at + 6] =
        0.4 +
        0.52 * clamp(0.15 + 0.85 * (0.62 * (z / 9) - rx / 28 - ry / 21.7)) +
        0.06 * Math.sin(i * 7.3 + head.seed) +
        0.08 * opening;
    }

    order.sort((a, b) => placed[a * 7 + 2] - placed[b * 7 + 2]);
    const sunX = -0.48 + 0.36 * Math.sin(phase);
    const sunY = -0.54 + 0.22 * Math.cos(phase);
    for (const i of order) {
      const at = i * 7;
      const hue =
        hueAt(placed[at], placed[at + 1]) + 1.1 * Math.sin(i * 2.4 + head.seed);
      illuminate(
        placed[at],
        placed[at + 1],
        placed[at + 2],
        placed[at + 3],
        placed[at + 4],
        placed[at + 5],
        hue < 0 ? 0 : hue > MAX_HUE ? MAX_HUE : hue,
        placed[at + 6],
        head.gain * (1 + 0.14 * gust + 0.18 * near) * open,
        sunX,
        sunY,
      );
    }
  }

  function scatter(seconds: number) {
    const reveal = smooth((bloom - 1.2) / 1.5);
    for (let i = 0; i < petals.length; i++) {
      let petal = petals[i];
      const push = 0.55 + 1.5 * gustAt(along(petal.x, petal.y));
      const flutter = Math.sin(time * 1.3 + petal.seed) * 1.1;
      petal.x += (windX * petal.speed * push - windY * flutter) * seconds;
      petal.y +=
        (windY * petal.speed * push + windX * flutter + 0.35) * seconds;
      petal.age += seconds;
      if (
        petal.age > petal.life ||
        petal.x < -2 ||
        petal.x > columns + 1 ||
        petal.y < -2 ||
        petal.y > rows + 2
      ) {
        petal = petals[i] = release();
      }
      const col = Math.floor(petal.x);
      const row = Math.floor(petal.y);
      if (col < 0 || row < 0 || col >= columns || row >= rows) continue;
      // A tumbling petal catches the light on one side only.
      const tumble = 0.62 + 0.38 * Math.sin(time * 3.1 + petal.seed * 3);
      const energy =
        0.78 *
        tumble *
        reveal *
        smooth(petal.age / 0.6) *
        smooth((petal.life - petal.age) / 1.6);
      const cell = row * columns + col;
      if (energy > aim[cell]) {
        aim[cell] = energy;
        aimTint[cell] = hueAt(petal.x, petal.y);
      }
    }
  }

  function compose(instant: boolean) {
    const reveal = smooth(bloom / 1.1);
    const sway = time * 0.33;
    const lamp = touched * (0.94 + 0.06 * Math.sin(time * 2.4));
    const lampColumn = Math.floor(touchX);
    const lampRow = Math.floor(touchY);
    for (let row = 0; row < rows; row++) {
      // Keep the window controls clear, then let the flowers fade in below.
      const shelter = smooth((row - clearRows + 1) / 2.5);
      for (let col = 0; col < columns; col++) {
        const cell = row * columns + col;
        const dx = col + 0.5 - touchX;
        const dy = row + 0.5 - touchY;
        const away = dx * dx + dy * dy;
        let want = aim[cell] * shelter;
        if (lamp > 0 && away < LAMP_REACH * LAMP_REACH) {
          // The nearest cell is the lamp itself. Its neighbours only catch
          // the light, less of it the further out they sit.
          const nearest = col === lampColumn && row === lampRow;
          const shine =
            lamp * shelter * (nearest ? 1 : 0.85 * Math.exp(-away / 5));
          if (want < 0.02) aimTint[cell] = hueAt(col + 0.5, row + 0.5);
          want += (1 - want) * shine;
        }
        let lit = glow[cell];
        if (instant || want > lit) {
          lit += (want - lit) * (instant ? 1 : RISE);
          if (want > 0.02) tint[cell] = aimTint[cell];
        } else {
          lit += (want - lit) * FALL;
          // A cell that stays in flower follows its new colour while it dims.
          if (want > lit * 0.6) tint[cell] = aimTint[cell];
        }
        if (lit < 0.004) lit = 0;
        glow[cell] = lit;

        const position = along(col + 0.5, row + 0.5);
        const mist =
          Math.sin(col * 0.19 + sway) * Math.sin(row * 0.23 - sway * 0.8) +
          0.5 * Math.sin((col + row) * 0.11 - sway * 1.7);
        const under =
          (0.1 +
            0.024 * grain[cell] +
            0.034 * mist +
            0.2 * Math.min(1, halo[cell]) +
            0.09 * gustAt(position) * (0.75 + 0.25 * grain[cell]) +
            0.1 * touched * Math.exp(-away / 18)) *
          (0.45 + 0.55 * reveal);

        const shimmer =
          1 +
          0.07 * grain[cell] +
          0.05 * Math.sin(time * 1.9 + grain[cell] * 40);
        const energy = clamp(lit * shimmer);
        const h = Math.round(tint[cell] * HUE_STEPS);
        const at = (h * LEVELS + Math.round(energy * (LEVELS - 1))) * 4;
        const over = lit === 0 ? 0 : RAMP[at + 3] / 255;
        const g = Math.round(hueAt(col + 0.5, row + 0.5) * HUE_STEPS) * 3;
        const below = under * (1 - over);
        const alpha = over + below;
        const out = cell * 4;
        pixels[out] = (RAMP[at] * over + AMBIENT[g] * below) / alpha;
        pixels[out + 1] =
          (RAMP[at + 1] * over + AMBIENT[g + 1] * below) / alpha;
        pixels[out + 2] =
          (RAMP[at + 2] * over + AMBIENT[g + 2] * below) / alpha;
        pixels[out + 3] = alpha * 255;
      }
    }
  }

  function step(seconds: number, instant: boolean) {
    time += seconds;
    bloom += seconds;
    // The lamp catches quickly and dies down more slowly.
    touched +=
      ((touching ? 1 : 0) - touched) *
      (1 - Math.exp(-seconds / (touching ? 0.12 : 0.45)));
    if (touched < 0.002) touched = 0;
    for (let i = 0; i < gusts.length; i++) {
      // Each gust crosses the window, then leaves a lull about as long.
      const turn = (time / WIND_PERIODS[i] + i * 0.37) % 1;
      gusts[i] = windFrom - 30 + (turn / 0.55) * (windSpan + 60);
    }
    aim.fill(0);
    for (const head of heads) grow(head);
    scatter(seconds);
    compose(instant);
  }

  return {
    get columns() {
      return columns;
    },
    get rows() {
      return rows;
    },
    get pixels() {
      return pixels;
    },
    resize(nextColumns, nextRows, nextClear) {
      resize(nextColumns, nextRows, nextClear);
      step(0, true);
    },
    advance(seconds) {
      step(seconds, false);
    },
    settle() {
      bloom = Math.max(bloom, 60);
      step(0, true);
    },
    touch(column, row) {
      touchX = column;
      touchY = row;
      touching = true;
    },
    leave() {
      touching = false;
    },
  };
}

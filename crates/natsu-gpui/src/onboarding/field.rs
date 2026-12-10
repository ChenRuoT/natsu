//! The first-launch garden as a light field (the desktop app's
//! `hydrangeaField.ts`): every grid cell gets a colour and a brightness, and
//! nothing but those values ever changes. No GPUI in here.
// The port keeps the desktop's index loops over parallel buffers.
#![allow(clippy::needless_range_loop)]
use std::f32::consts::{PI, TAU};

const LEVELS: usize = 48;
const HUE_STEPS: usize = 16;

// Shadow, full colour and bloom highlight, from glacier through mist.
const PIGMENTS: [[f32; 9]; 5] = [
    [58., 82., 132., 128., 195., 248., 222., 246., 255.],
    [66., 70., 127., 150., 172., 239., 224., 235., 255.],
    [83., 67., 131., 180., 174., 247., 239., 230., 255.],
    [109., 71., 126., 216., 160., 222., 252., 222., 244.],
    [126., 73., 111., 242., 160., 191., 255., 231., 228.],
];
const MAX_HUE: f32 = (PIGMENTS.len() - 1) as f32;
const HUES: usize = (PIGMENTS.len() - 1) * HUE_STEPS + 1;

// Florets are the same size in every head, so the whole garden shares one
// texture. A crown is described on a disc 14 units in radius.
const CROWN: f32 = 14.;
const FLORET_SIZE: f32 = 5.;
const FLORET_AREA: f32 = 46.;

// Where the flower heads grow: x and y as fractions of the window, radius as a
// fraction of the garden scale, then brightness. Two large heads hold the
// diagonal; smaller, dimmer ones trail along the edges behind them.
const BEDS: [[f32; 4]; 10] = [
    [0.14, 0.07, 0.125, 0.46],
    [0.42, -0.03, 0.11, 0.4],
    [0.57, 1.04, 0.125, 0.46],
    [0.87, 0.99, 0.15, 0.5],
    [-0.01, 0.4, 0.17, 0.62],
    [0.69, 0.02, 0.165, 0.62],
    [1.01, 0.64, 0.19, 0.7],
    [0.31, 1.0, 0.2, 0.74],
    [0.1, 0.79, 0.285, 1.],
    [0.9, 0.27, 0.265, 1.],
];

const LAMP_REACH: f32 = 4.5;
const FALL: f32 = 0.2;
const RISE: f32 = 0.62;
const WIND_PERIODS: [f32; 2] = [13., 21.];
/// The default seed, as the desktop app's.
pub(crate) const SEED: u32 = 0x6e61;

struct Head {
    x: f32,
    y: f32,
    radius: f32,
    gain: f32,
    turn: f32,
    mirror: f32,
    period: f32,
    phase: f32,
    delay: f32,
    seed: f32,
    /// x, y and size of each floret at rest, in crown units.
    florets: Vec<[f32; 3]>,
}

#[derive(Clone, Copy)]
struct Petal {
    x: f32,
    y: f32,
    speed: f32,
    age: f32,
    life: f32,
    seed: f32,
}

fn clamp(value: f32) -> f32 {
    value.clamp(0., 1.)
}

fn smooth(value: f32) -> f32 {
    let t = clamp(value);
    t * t * (3. - 2. * t)
}

/// mulberry32, as the desktop app's `random`.
struct Dice(u32);
impl Dice {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.) as f32
    }
}

struct Ramp {
    ramp: Vec<u8>,
    ambient: Vec<u8>,
}

fn build_ramp() -> Ramp {
    let mut ramp = vec![0u8; HUES * LEVELS * 4];
    let mut ambient = vec![0u8; HUES * 3];
    let max = PIGMENTS.len() - 1;
    for h in 0..HUES {
        let position = h as f32 / HUE_STEPS as f32;
        let base = (position.floor() as usize).min(max - 1);
        let low = PIGMENTS[base];
        let high = PIGMENTS[(position.floor() as usize + 1).min(max)];
        let blend = position - base as f32;
        let pigment: [f32; 9] = std::array::from_fn(|i| low[i] + (high[i] - low[i]) * blend);
        for level in 0..LEVELS {
            let energy = level as f32 / (LEVELS - 1) as f32;
            let (from, t) = if energy < 0.64 {
                (0, energy / 0.64)
            } else {
                (3, (energy - 0.64) / 0.36)
            };
            let at = (h * LEVELS + level) * 4;
            for c in 0..3 {
                ramp[at + c] = (pigment[from + c] + (pigment[from + 3 + c] - pigment[from + c]) * t)
                    .round() as u8;
            }
            ramp[at + 3] = (250. * (energy / 0.68).min(1.)).round() as u8;
        }
        // Unlit cells carry a greyed mid-tone, so the lattice reads on light and dark.
        for (c, grey) in [136., 143., 163.].into_iter().enumerate() {
            let tone = pigment[c] + (pigment[3 + c] - pigment[c]) * 0.72;
            ambient[h * 3 + c] = (tone * 0.7 + grey * 0.3).round() as u8;
        }
    }
    Ramp { ramp, ambient }
}

/// The garden: call [`Garden::resize`] for a grid, then [`Garden::advance`]
/// each frame and read [`Garden::pixels`].
pub(crate) struct Garden {
    seed: u32,
    columns: usize,
    rows: usize,
    clear_rows: f32,
    heads: Vec<Head>,
    petals: Vec<Petal>,
    /// One RGBA texel per cell, straight alpha.
    pixels: Vec<u8>,
    /// What each cell shows now.
    glow: Vec<f32>,
    tint: Vec<f32>,
    /// What the flowers ask of each cell this frame.
    aim: Vec<f32>,
    aim_tint: Vec<f32>,
    halo: Vec<f32>,
    grain: Vec<f32>,
    time: f32,
    bloom: f32,
    wind_x: f32,
    wind_y: f32,
    wind_from: f32,
    wind_span: f32,
    touch_x: f32,
    touch_y: f32,
    touching: bool,
    /// How brightly the lamp burns, eased towards `touching`.
    touched: f32,
    gusts: [f32; 2],
    dice: Dice,
    ramp: Ramp,
    order: Vec<usize>,
    placed: Vec<[f32; 7]>,
}

impl Garden {
    pub(crate) fn new(seed: u32) -> Self {
        Self {
            seed,
            columns: 0,
            rows: 0,
            clear_rows: 0.,
            heads: Vec::new(),
            petals: Vec::new(),
            pixels: Vec::new(),
            glow: Vec::new(),
            tint: Vec::new(),
            aim: Vec::new(),
            aim_tint: Vec::new(),
            halo: Vec::new(),
            grain: Vec::new(),
            time: 0.,
            bloom: 0.,
            wind_x: 1.,
            wind_y: 0.,
            wind_from: 0.,
            wind_span: 1.,
            touch_x: 0.,
            touch_y: 0.,
            touching: false,
            touched: 0.,
            gusts: [0.; 2],
            dice: Dice(seed ^ 0x9e3779b9),
            ramp: build_ramp(),
            order: Vec::new(),
            placed: Vec::new(),
        }
    }

    pub(crate) fn columns(&self) -> usize {
        self.columns
    }
    /// One RGBA texel per cell, row by row, straight alpha.
    pub(crate) fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Lays the beds out again for a new grid. Time and bloom carry over.
    pub(crate) fn resize(&mut self, columns: usize, rows: usize, clear_rows: usize) {
        self.layout(columns, rows, clear_rows);
        self.step(0., true);
    }
    /// Moves the garden forward and repaints `pixels`.
    pub(crate) fn advance(&mut self, seconds: f32) {
        self.step(seconds, false);
    }
    /// Jumps to the fully grown garden at rest, with no afterglow.
    pub(crate) fn settle(&mut self) {
        self.bloom = self.bloom.max(60.);
        self.step(0., true);
    }
    /// Holds a lamp at a grid position, in cells. The cell under it shines
    /// at full strength and the few cells around it fade with distance.
    pub(crate) fn touch(&mut self, column: f32, row: f32) {
        self.touch_x = column;
        self.touch_y = row;
        self.touching = true;
    }
    /// Puts the lamp out, as when the pointer leaves the window.
    pub(crate) fn leave(&mut self) {
        self.touching = false;
    }

    fn along(&self, x: f32, y: f32) -> f32 {
        x * self.wind_x + y * self.wind_y
    }

    fn hue_at(&self, x: f32, y: f32) -> f32 {
        MAX_HUE * clamp(0.5 + 0.62 * (x / self.columns as f32 - y / self.rows as f32))
    }

    fn gust_at(&self, position: f32) -> f32 {
        let mut total = 0.;
        for (i, gust) in self.gusts.iter().enumerate() {
            let d = (position - gust) / 11.;
            total += if i > 0 { 0.55 } else { 1. } * (-d * d).exp();
        }
        total
    }

    fn layout(&mut self, columns: usize, rows: usize, clear_rows: usize) {
        self.columns = columns;
        self.rows = rows;
        self.clear_rows = clear_rows as f32;
        let size = columns * rows;
        self.pixels = vec![0; size * 4];
        self.glow = vec![0.; size];
        self.tint = vec![0.; size];
        self.aim = vec![0.; size];
        self.aim_tint = vec![0.; size];
        self.halo = vec![0.; size];
        self.grain = vec![0.; size];
        let (cols, rows_f) = (columns as f32, rows as f32);

        let length = cols.hypot(rows_f * 0.8);
        self.wind_x = cols / length;
        self.wind_y = (-rows_f * 0.8) / length;
        self.wind_from = self.along(0., rows_f);
        self.wind_span = self.along(cols, 0.) - self.wind_from;

        let scale = 40f32.max(rows_f.min(cols * 0.62));
        let narrow = (64. - cols).max(0.) * 0.3;
        let mut pick = Dice(self.seed);
        let mut heads = Vec::with_capacity(BEDS.len());
        for (index, [fx, fy, size, gain]) in BEDS.into_iter().enumerate() {
            let x = fx * cols + if fx < 0.5 { -narrow } else { narrow };
            let y = fy * rows_f;
            let radius = size * scale;
            // Wind the florets outwards like sunflower seeds.
            let count = 9usize.max((radius * radius * 3. / FLORET_AREA).round() as usize);
            let florets = (0..count)
                .map(|i| {
                    let reach = 0.92 * ((i as f32 + 0.6) / count as f32).sqrt();
                    let angle = i as f32 * 2.39996;
                    [
                        CROWN * reach * angle.cos(),
                        (CROWN - 1.) * reach * angle.sin(),
                        FLORET_SIZE * CROWN / radius,
                    ]
                })
                .collect();
            let turn = (pick.next() - 0.5) * 1.2;
            let period = 11. + 3. * pick.next();
            let phase = -(x * self.wind_x + y * self.wind_y) * 0.07 + pick.next() * 0.8;
            let delay = (1. - gain) * 0.9 + pick.next() * 0.25;
            let seed = pick.next() * TAU;
            heads.push(Head {
                x,
                y,
                radius,
                gain,
                turn,
                mirror: if index % 2 == 1 { 1. } else { -1. },
                period,
                phase,
                delay,
                seed,
                florets,
            });
        }
        self.heads = heads;

        let mut noise = Dice(self.seed ^ 0x51ed);
        for row in 0..rows {
            for col in 0..columns {
                let cell = row * columns + col;
                self.grain[cell] = noise.next() * 2. - 1.;
                let mut light = 0.;
                for head in &self.heads {
                    let reach = head.radius * 1.35;
                    let d = (col as f32 + 0.5 - head.x).hypot(row as f32 + 0.5 - head.y) / reach;
                    if d < 2.2 {
                        light += head.gain * (-d * d).exp();
                    }
                }
                self.halo[cell] = light;
            }
        }

        let count = (size as f32 / 240.).round() as usize;
        self.petals = (0..count)
            .map(|_| {
                let mut petal = self.release();
                petal.age = self.dice.next() * petal.life * 0.7;
                let drift = petal.age * petal.speed;
                petal.x += self.wind_x * drift;
                petal.y += self.wind_y * drift;
                petal
            })
            .collect();
    }

    fn release(&mut self) -> Petal {
        let mut petal = Petal {
            x: 0.,
            y: 0.,
            speed: 3.2 + 3.4 * self.dice.next(),
            age: 0.,
            life: 7. + 6. * self.dice.next(),
            seed: self.dice.next() * TAU,
        };
        let (cols, rows) = (self.columns as f32, self.rows as f32);
        if self.dice.next() < 0.4 || self.heads.is_empty() {
            // Blown in from beds beyond the lower-left of the window.
            let edge = self.dice.next() * (cols + rows);
            petal.x = if edge < rows { -1. } else { edge - rows };
            petal.y = if edge < rows { edge } else { rows + 1. };
        } else {
            let pick = self.dice.next() * self.dice.next();
            let index = self.heads.len() - 1 - (pick * self.heads.len() as f32) as usize;
            let angle = self.dice.next() * TAU;
            let head = &self.heads[index];
            let (hx, hy, radius) = (head.x, head.y, head.radius);
            let reach = radius * self.dice.next().sqrt() * 0.8;
            petal.x = hx + angle.cos() * reach;
            petal.y = hy + angle.sin() * reach;
        }
        petal
    }

    fn bounds(&self, x: f32, y: f32, radius: f32) -> (usize, usize, usize, usize) {
        let top = (y - radius - 1.).floor().max(0.) as usize;
        let bottom = ((y + radius + 1.).ceil().max(0.) as usize).min(self.rows);
        let left = (x - radius - 1.).floor().max(0.) as usize;
        let right = ((x + radius + 1.).ceil().max(0.) as usize).min(self.columns);
        (top, bottom, left, right)
    }

    #[allow(clippy::too_many_arguments)]
    fn illuminate(
        &mut self,
        x: f32,
        y: f32,
        depth: f32,
        radius: f32,
        angle: f32,
        opening: f32,
        hue: f32,
        tone: f32,
        gain: f32,
        sun: (f32, f32),
    ) {
        let tilt = 0.74 + 0.22 * clamp(depth / 11.);
        let (top, bottom, left, right) = self.bounds(x, y, radius);
        let quarter = PI / 2.;
        for row in top..bottom {
            for col in left..right {
                let dx = (col as f32 + 0.5 - x) / radius;
                let dy = (row as f32 + 0.5 - y) / (radius * tilt);
                let distance = dx.hypot(dy);
                if distance > 1.5 {
                    continue;
                }
                // Four rounded lobes share one little eye. As the floret
                // opens, the tips spread and the valleys between neighbouring
                // flowers deepen.
                let turn = dy.atan2(dx) - angle + PI / 4.;
                let fold = turn - (turn / quarter).floor() * quarter - PI / 4.;
                let reach = (distance * fold.cos() - 0.42) / 0.61;
                let across = (distance * fold.sin()) / (0.43 - 0.1 * opening);
                let ellipse = reach.hypot(across);
                let cover = clamp(0.5 + (1. - ellipse) * radius * 0.65);
                if cover == 0. {
                    continue;
                }
                // Petals are flat with a dark rim, which keeps neighbours apart.
                let face = clamp((1. - ellipse) * 1.5);
                let eye = (-10. * distance * distance).exp();
                let energy = gain
                    * clamp(
                        tone * (0.5 + 0.5 * face - 0.6 * eye) + 0.4 * (sun.0 * dx + sun.1 * dy),
                    );
                let cell = row * self.columns + col;
                if cover >= 0.5 || self.aim[cell] == 0. {
                    self.aim_tint[cell] = hue;
                }
                self.aim[cell] += cover * (energy - self.aim[cell]);
            }
        }
    }

    // The shaded heart of a crown, seen through the gaps between its florets.
    fn embody(&mut self, x: f32, y: f32, radius: f32, gain: f32) {
        let (top, bottom, left, right) = self.bounds(x, y, radius);
        for row in top..bottom {
            for col in left..right {
                let dx = col as f32 + 0.5 - x;
                let dy = (row as f32 + 0.5 - y) * (CROWN / (CROWN - 1.));
                let cover = clamp(radius - dx.hypot(dy) + 0.5);
                if cover == 0. {
                    continue;
                }
                let cell = row * self.columns + col;
                let energy = gain * (0.3 - (0.06 * (dx + dy)) / radius);
                if cover >= 0.5 || self.aim[cell] == 0. {
                    self.aim_tint[cell] = self.hue_at(col as f32, row as f32);
                }
                self.aim[cell] += cover * (energy - self.aim[cell]);
            }
        }
    }

    fn grow(&mut self, index: usize) {
        let head = &self.heads[index];
        let open = smooth((self.bloom - head.delay) / 1.6);
        if open == 0. {
            return;
        }
        let (hx, hy, radius, gain) = (head.x, head.y, head.radius, head.gain);
        let (turn, mirror, period, head_phase, head_seed) =
            (head.turn, head.mirror, head.period, head.phase, head.seed);
        let k = radius / CROWN;
        let gust = self.gust_at(self.along(hx, hy));
        let near = self.touched
            * (-((hx - self.touch_x).powi(2) + (hy - self.touch_y).powi(2))
                / (radius * 1.6).powi(2))
            .exp();
        let phase = TAU * self.time / period + head_phase;
        // Near and far florets take different paths as the crown nods and turns.
        let yaw = 0.44 * phase.sin() + 0.13 * (2. * phase + 0.5).sin();
        let nod = 0.28 * (phase - 0.35).cos();
        let lean = 2.6 * gust;
        let drift_x = 3.7 * (phase - 0.5).sin() + 1.1 * (2. * phase).cos() + self.wind_x * lean;
        let drift_y =
            2.7 * (phase + 1.1).sin() + 0.8 * (2. * phase - 0.4).cos() + self.wind_y * lean;
        let (sin_turn, cos_turn) = turn.sin_cos();
        let quick = if mirror > 0. { 1. } else { 2. };
        let spread = 0.5 + 0.5 * open;
        self.embody(
            hx + k * drift_x,
            hy + k * drift_y,
            radius * spread * 0.86,
            gain * open,
        );
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (sin_nod, cos_nod) = nod.sin_cos();
        let mut placed = std::mem::take(&mut self.placed);
        let mut order = std::mem::take(&mut self.order);
        placed.clear();
        order.clear();
        for (i, floret) in self.heads[index].florets.iter().enumerate() {
            order.push(i);
            let x0 = floret[0] * mirror;
            let y0 = floret[1];
            let mut x = x0 * cos_turn - y0 * sin_turn;
            let mut y = x0 * sin_turn + y0 * cos_turn;
            let mut z = 8.5
                * (1. - (x0 / 14.).powi(2) - (y0 / 13.).powi(2))
                    .max(0.)
                    .sqrt();
            if i % 3 == 2 {
                z -= 3.5; // Glimpsed when its neighbours part.
            }
            let fi = i as f32;
            let wave =
                quick * phase + mirror * (x * 0.22 - y * 0.28) + 0.7 * (fi * 2.4 + head_seed).sin();
            let opening = clamp(0.5 + 0.5 * wave.sin() + 0.35 * gust + 0.5 * near) * open;
            x += 1.25 * (wave - 0.8).sin() + 0.1 * x * (phase + y * 0.18).cos();
            y += 0.95 * wave.cos() + 0.11 * y * (phase - x * 0.14).sin();
            z += 1.5 * opening;
            let rx = x * cos_yaw + (z - 4.) * sin_yaw;
            let rz = z * cos_yaw - x * sin_yaw;
            let ry = y * cos_nod - (rz - 4.) * sin_nod;
            placed.push([
                hx + k * (drift_x + spread * rx),
                hy + k * (drift_y + spread * ry),
                rz * cos_nod + y * sin_nod,
                k * floret[2] * (0.74 + 0.4 * opening) * (0.35 + 0.65 * open),
                fi * 2.4 + turn + 0.4 * (wave - 0.35).sin(),
                opening,
                // The whole crown is a ball lit from the upper left.
                0.4 + 0.52 * clamp(0.15 + 0.85 * (0.62 * (z / 9.) - rx / 28. - ry / 21.7))
                    + 0.06 * (fi * 7.3 + head_seed).sin()
                    + 0.08 * opening,
            ]);
        }
        order.sort_by(|a, b| placed[*a][2].total_cmp(&placed[*b][2]));
        let sun = (-0.48 + 0.36 * phase.sin(), -0.54 + 0.22 * phase.cos());
        let floret_gain = gain * (1. + 0.14 * gust + 0.18 * near) * open;
        for &i in &order {
            let [x, y, depth, size, angle, opening, tone] = placed[i];
            let hue =
                (self.hue_at(x, y) + 1.1 * (i as f32 * 2.4 + head_seed).sin()).clamp(0., MAX_HUE);
            self.illuminate(
                x,
                y,
                depth,
                size,
                angle,
                opening,
                hue,
                tone,
                floret_gain,
                sun,
            );
        }
        self.placed = placed;
        self.order = order;
    }

    fn scatter(&mut self, seconds: f32) {
        let reveal = smooth((self.bloom - 1.2) / 1.5);
        let (cols, rows) = (self.columns as f32, self.rows as f32);
        for i in 0..self.petals.len() {
            let mut petal = self.petals[i];
            let push = 0.55 + 1.5 * self.gust_at(self.along(petal.x, petal.y));
            let flutter = (self.time * 1.3 + petal.seed).sin() * 1.1;
            petal.x += (self.wind_x * petal.speed * push - self.wind_y * flutter) * seconds;
            petal.y += (self.wind_y * petal.speed * push + self.wind_x * flutter + 0.35) * seconds;
            petal.age += seconds;
            if petal.age > petal.life
                || petal.x < -2.
                || petal.x > cols + 1.
                || petal.y < -2.
                || petal.y > rows + 2.
            {
                petal = self.release();
            }
            self.petals[i] = petal;
            let (col, row) = (petal.x.floor(), petal.y.floor());
            if col < 0. || row < 0. || col >= cols || row >= rows {
                continue;
            }
            // A tumbling petal catches the light on one side only.
            let tumble = 0.62 + 0.38 * (self.time * 3.1 + petal.seed * 3.).sin();
            let energy = 0.78
                * tumble
                * reveal
                * smooth(petal.age / 0.6)
                * smooth((petal.life - petal.age) / 1.6);
            let cell = row as usize * self.columns + col as usize;
            if energy > self.aim[cell] {
                self.aim[cell] = energy;
                self.aim_tint[cell] = self.hue_at(petal.x, petal.y);
            }
        }
    }

    fn compose(&mut self, instant: bool) {
        let reveal = smooth(self.bloom / 1.1);
        let sway = self.time * 0.33;
        let lamp = self.touched * (0.94 + 0.06 * (self.time * 2.4).sin());
        let lamp_column = self.touch_x.floor();
        let lamp_row = self.touch_y.floor();
        let columns = self.columns;
        for row in 0..self.rows {
            // Keep the window controls clear, then let the flowers fade in below.
            let shelter = smooth((row as f32 - self.clear_rows + 1.) / 2.5);
            for col in 0..columns {
                let cell = row * columns + col;
                let (cx, cy) = (col as f32 + 0.5, row as f32 + 0.5);
                let dx = cx - self.touch_x;
                let dy = cy - self.touch_y;
                let away = dx * dx + dy * dy;
                let mut want = self.aim[cell] * shelter;
                if lamp > 0. && away < LAMP_REACH * LAMP_REACH {
                    // The nearest cell is the lamp itself. Its neighbours only
                    // catch the light, less of it the further out they sit.
                    let nearest = col as f32 == lamp_column && row as f32 == lamp_row;
                    let shine = lamp
                        * shelter
                        * if nearest {
                            1.
                        } else {
                            0.85 * (-away / 5.).exp()
                        };
                    if want < 0.02 {
                        self.aim_tint[cell] = self.hue_at(cx, cy);
                    }
                    want += (1. - want) * shine;
                }
                let mut lit = self.glow[cell];
                if instant || want > lit {
                    lit += (want - lit) * if instant { 1. } else { RISE };
                    if want > 0.02 {
                        self.tint[cell] = self.aim_tint[cell];
                    }
                } else {
                    lit += (want - lit) * FALL;
                    // A cell that stays in flower follows its new colour while it dims.
                    if want > lit * 0.6 {
                        self.tint[cell] = self.aim_tint[cell];
                    }
                }
                if lit < 0.004 {
                    lit = 0.;
                }
                self.glow[cell] = lit;

                let grain = self.grain[cell];
                let position = self.along(cx, cy);
                let mist = (col as f32 * 0.19 + sway).sin()
                    * (row as f32 * 0.23 - sway * 0.8).sin()
                    + 0.5 * ((col + row) as f32 * 0.11 - sway * 1.7).sin();
                let under = (0.1
                    + 0.024 * grain
                    + 0.034 * mist
                    + 0.2 * self.halo[cell].min(1.)
                    + 0.09 * self.gust_at(position) * (0.75 + 0.25 * grain)
                    + 0.1 * self.touched * (-away / 18.).exp())
                    * (0.45 + 0.55 * reveal);

                let shimmer = 1. + 0.07 * grain + 0.05 * (self.time * 1.9 + grain * 40.).sin();
                let energy = clamp(lit * shimmer);
                let h = (self.tint[cell] * HUE_STEPS as f32).round() as usize;
                let at = (h.min(HUES - 1) * LEVELS
                    + (energy * (LEVELS - 1) as f32).round() as usize)
                    * 4;
                let ramp = &self.ramp.ramp;
                let over = if lit == 0. {
                    0.
                } else {
                    ramp[at + 3] as f32 / 255.
                };
                let g =
                    ((self.hue_at(cx, cy) * HUE_STEPS as f32).round() as usize).min(HUES - 1) * 3;
                let ambient = &self.ramp.ambient;
                let below = under.max(0.) * (1. - over);
                let alpha = over + below;
                let out = cell * 4;
                if alpha <= 0. {
                    self.pixels[out..out + 4].fill(0);
                    continue;
                }
                for c in 0..3 {
                    self.pixels[out + c] =
                        ((ramp[at + c] as f32 * over + ambient[g + c] as f32 * below) / alpha)
                            .round()
                            .clamp(0., 255.) as u8;
                }
                self.pixels[out + 3] = (alpha * 255.).round().clamp(0., 255.) as u8;
            }
        }
    }

    fn step(&mut self, seconds: f32, instant: bool) {
        self.time += seconds;
        self.bloom += seconds;
        // The lamp catches quickly and dies down more slowly.
        let target = if self.touching { 1. } else { 0. };
        let constant = if self.touching { 0.12 } else { 0.45 };
        self.touched += (target - self.touched) * (1. - (-seconds / constant).exp());
        if self.touched < 0.002 {
            self.touched = 0.;
        }
        for i in 0..self.gusts.len() {
            // Each gust crosses the window, then leaves a lull about as long.
            let turn = (self.time / WIND_PERIODS[i] + i as f32 * 0.37) % 1.;
            self.gusts[i] = self.wind_from - 30. + (turn / 0.55) * (self.wind_span + 60.);
        }
        self.aim.fill(0.);
        for index in 0..self.heads.len() {
            self.grow(index);
        }
        self.scatter(seconds);
        self.compose(instant);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: usize = 86;
    const ROWS: usize = 54;
    const CLEAR_ROWS: usize = 3;
    const FRAME: f32 = 1. / 24.;

    fn grown() -> Garden {
        let mut garden = Garden::new(SEED);
        garden.resize(COLUMNS, ROWS, CLEAR_ROWS);
        garden.settle();
        garden
    }

    fn cell(pixels: &[u8], column: usize, row: usize) -> (i32, i32, u8) {
        let at = (row * COLUMNS + column) * 4;
        (pixels[at] as i32, pixels[at + 2] as i32, pixels[at + 3])
    }

    /// Flower cells in a block of the grid, and their average red minus blue.
    fn survey(pixels: &[u8], left: usize, top: usize) -> (usize, f32) {
        let mut lit = 0;
        let mut warmth = 0;
        for row in top..top + ROWS / 2 {
            for column in left..left + 28 {
                let (red, blue, alpha) = cell(pixels, column, row);
                if alpha <= 160 {
                    continue;
                }
                lit += 1;
                warmth += red - blue;
            }
        }
        (lit, warmth as f32 / lit.max(1) as f32)
    }

    #[test]
    fn keeps_every_cell_faintly_lit_and_the_window_controls_clear() {
        let garden = grown();
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let (_, _, alpha) = cell(garden.pixels(), column, row);
                assert!(alpha > 0, "cell {column},{row}");
                if row < CLEAR_ROWS - 1 {
                    assert!(alpha < 96, "cell {column},{row} is {alpha}");
                }
            }
        }
    }

    #[test]
    fn runs_from_glacier_blue_in_the_lower_left_to_mist_pink_in_the_upper_right() {
        let garden = grown();
        let lower_left = survey(garden.pixels(), 0, ROWS / 2);
        let upper_right = survey(garden.pixels(), COLUMNS - 28, 0);
        assert!(lower_left.0 > 150, "{lower_left:?}");
        assert!(upper_right.0 > 150, "{upper_right:?}");
        assert!(lower_left.1 < -60., "{lower_left:?}");
        assert!(upper_right.1 > lower_left.1 + 80., "{upper_right:?}");
    }

    #[test]
    fn blooms_from_the_bare_lattice() {
        let mut garden = Garden::new(SEED);
        garden.resize(COLUMNS, ROWS, CLEAR_ROWS);
        assert_eq!(survey(garden.pixels(), 0, ROWS / 2).0, 0);
        for _ in 0..24 * 4 {
            garden.advance(FRAME);
        }
        assert!(survey(garden.pixels(), 0, ROWS / 2).0 > 150);
    }

    #[test]
    fn is_repeatable_and_moves_by_relighting_cells() {
        let mut first = grown();
        let second = grown();
        assert_eq!(second.pixels(), first.pixels());

        let before = first.pixels().to_vec();
        for _ in 0..24 * 4 {
            first.advance(FRAME);
        }
        let (mut lit, mut dimmed) = (0, 0);
        for at in (3..before.len()).step_by(4) {
            if first.pixels()[at] > 160 && before[at] < 96 {
                lit += 1;
            }
            if first.pixels()[at] < 96 && before[at] > 160 {
                dimmed += 1;
            }
        }
        assert!(lit > 20, "{lit}");
        assert!(dimmed > 20, "{dimmed}");
    }

    #[test]
    fn lights_the_cell_under_the_pointer_and_fades_over_a_few_cells() {
        let mut garden = grown();
        // Open lattice above the panel, clear of every crown.
        let (column, row) = (46, 9);
        let rest = cell(garden.pixels(), column, row).2;
        for _ in 0..24 {
            garden.touch(column as f32 + 0.3, row as f32 + 0.6);
            garden.advance(FRAME);
        }
        let ring: Vec<u8> = [0, 1, 2, 3, 6]
            .iter()
            .map(|step| cell(garden.pixels(), column + step, row).2)
            .collect();
        assert!(ring[0] > 235, "{ring:?}");
        assert!(ring[1] < ring[0], "{ring:?}");
        assert!(ring[2] < ring[1], "{ring:?}");
        assert!(ring[3] < ring[2], "{ring:?}");
        assert!(ring[3] > rest, "{ring:?} rest {rest}");
        assert!(ring[4] < 96, "{ring:?}");

        garden.leave();
        for _ in 0..24 * 3 {
            garden.advance(FRAME);
        }
        assert!(cell(garden.pixels(), column, row).2 < 96);
    }

    #[test]
    fn keeps_its_place_in_time_when_the_window_changes_size() {
        let mut garden = grown();
        garden.resize(40, 50, 4);
        assert_eq!(garden.pixels().len(), 40 * 50 * 4);
        // Already grown: the new layout appears without blooming again.
        let lit = garden
            .pixels()
            .iter()
            .skip(3)
            .step_by(4)
            .filter(|a| **a > 160)
            .count();
        assert!(lit > 100, "{lit}");
    }
}

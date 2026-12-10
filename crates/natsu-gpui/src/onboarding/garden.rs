//! HydrangeaGarden.tsx: the light field painted as a fixed lattice of
//! rounded cells behind the setup panel. Only each cell's colour and
//! brightness change; the field steps on the shared 30Hz decorative clock and
//! is painted as one quad per cell, so the main thread does little per frame.
use super::field::{Garden, SEED};
use gpui::{
    Bounds, Context, Hsla, IntoElement, Pixels, Point, Render, Rgba, Window, canvas, div, point,
    prelude::*, px, size,
};
use std::{cell::RefCell, rc::Rc, time::Instant};

/// The title bar the flowers keep clear of: the window controls' height,
/// where the desktop app's is 34px.
pub(crate) const TITLE_BAR: f32 = crate::theme::TITLE_BAR_HEIGHT;
/// Longest step one frame may take, so a stall does not jump the flowers.
const MAX_STEP: f32 = 0.1;

/// `--garden-pitch`: 15px cells, 20px on large windows, 10px on small ones.
pub(crate) fn pitch_for(width: f32, height: f32) -> f32 {
    if width >= 1500. && height >= 820. {
        20.
    } else if width <= 860. || height <= 600. {
        10.
    } else {
        15.
    }
}

/// The lattice for a window: whole device pixels per cell, at least five.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lattice {
    /// Cell pitch in device pixels.
    pub pitch: f32,
    pub gutter: f32,
    pub columns: usize,
    pub rows: usize,
    pub clear_rows: usize,
}

impl Lattice {
    pub(crate) fn new(width: f32, height: f32, scale: f32) -> Self {
        let scale = if scale > 0. { scale } else { 1. };
        let pitch = (pitch_for(width, height) * scale).round().max(5.);
        Self {
            pitch,
            gutter: (pitch / 5.).round().max(1.),
            columns: (width * scale / pitch).ceil().max(0.) as usize,
            rows: (height * scale / pitch).ceil().max(0.) as usize,
            clear_rows: (TITLE_BAR * scale / pitch).ceil() as usize,
        }
    }
}

struct Field {
    garden: Garden,
    lattice: Option<Lattice>,
    last: Option<Instant>,
    /// The pointer in window coordinates while it is over the window.
    pointer: Option<Point<Pixels>>,
}

pub(crate) struct HydrangeaGarden {
    field: Rc<RefCell<Field>>,
    paused: bool,
}

impl HydrangeaGarden {
    pub(crate) fn new(_: &mut Context<Self>) -> Self {
        Self {
            field: Rc::new(RefCell::new(Field {
                garden: Garden::new(SEED),
                lattice: None,
                last: None,
                pointer: None,
            })),
            paused: false,
        }
    }

    pub(crate) fn paused(&self) -> bool {
        self.paused
    }

    pub(crate) fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        if self.paused != paused {
            self.paused = paused;
            self.field.borrow_mut().last = None;
            cx.notify();
        }
    }

    /// The pointer moved over the window; the cell under it lights.
    pub(crate) fn pointer(&mut self, position: Option<Point<Pixels>>) {
        self.field.borrow_mut().pointer = position;
    }

    #[cfg(test)]
    pub(crate) fn lattice(&self) -> Option<Lattice> {
        self.field.borrow().lattice
    }
}

impl Field {
    fn paint(&mut self, bounds: Bounds<Pixels>, moving: bool, settle: bool, window: &mut Window) {
        let scale = window.scale_factor();
        let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let lattice = Lattice::new(width, height, scale);
        if lattice.columns == 0 || lattice.rows == 0 {
            return;
        }
        if self.lattice != Some(lattice) {
            let grid = self
                .lattice
                .is_none_or(|old| old.columns != lattice.columns || old.rows != lattice.rows);
            self.lattice = Some(lattice);
            if grid {
                self.garden
                    .resize(lattice.columns, lattice.rows, lattice.clear_rows);
            }
        }
        // Whole device pixels from the window's origin, as the canvas snaps.
        let origin = point(
            px((bounds.origin.x.as_f32() * scale).round() / scale),
            px((bounds.origin.y.as_f32() * scale).round() / scale),
        );
        let pitch = lattice.pitch / scale;
        match self.pointer {
            Some(at) if moving => self.garden.touch(
                (at.x - origin.x).as_f32() / pitch,
                (at.y - origin.y).as_f32() / pitch,
            ),
            _ => self.garden.leave(),
        }
        if settle {
            self.garden.settle();
            self.last = None;
        } else if moving {
            let now = Instant::now();
            let step = self
                .last
                .map_or(0., |last| (now - last).as_secs_f32().min(MAX_STEP));
            self.last = Some(now);
            if step > 0. {
                self.garden.advance(step);
            }
        }
        let face = px((lattice.pitch - lattice.gutter) / scale);
        let radius = px(pitch / 9.);
        let columns = self.garden.columns();
        for (cell, texel) in self.garden.pixels().as_chunks::<4>().0.iter().enumerate() {
            if texel[3] == 0 {
                continue;
            }
            let (column, row) = (cell % columns, cell / columns);
            let color: Hsla = Rgba {
                r: texel[0] as f32 / 255.,
                g: texel[1] as f32 / 255.,
                b: texel[2] as f32 / 255.,
                a: texel[3] as f32 / 255.,
            }
            .into();
            window.paint_quad(
                gpui::fill(
                    Bounds::new(
                        origin + point(px(column as f32 * pitch), px(row as f32 * pitch)),
                        size(face, face),
                    ),
                    color,
                )
                .corner_radii(radius),
            );
        }
    }
}

impl Render for HydrangeaGarden {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let field = self.field.clone();
        let paused = self.paused;
        div()
            .id("first-launch-garden")
            .debug_selector(|| "first-launch-garden".into())
            .size_full()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let reduced = cx.reduce_motion();
                        let moving = !paused && !reduced;
                        field.borrow_mut().paint(bounds, moving, reduced, window);
                        if moving {
                            crate::pulse::request(crate::pulse::Rate::Smooth, window, cx);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_snap_to_whole_device_pixels_at_any_scale() {
        let lattice = Lattice::new(1200., 800., 1.);
        assert_eq!((lattice.pitch, lattice.gutter), (15., 3.));
        assert_eq!(
            (lattice.columns, lattice.rows, lattice.clear_rows),
            (80, 54, 3)
        );
        let lattice = Lattice::new(1200., 800., 1.25);
        assert_eq!(lattice.pitch, 19.);
        assert_eq!(lattice.gutter, 4.);
        assert_eq!(lattice.columns, (1500f32 / 19.).ceil() as usize);
        assert_eq!(Lattice::new(1600., 900., 2.).pitch, 40.);
        assert_eq!(Lattice::new(820., 520., 1.).pitch, 10.);
        assert_eq!(Lattice::new(820., 520., 0.25).pitch, 5.);
    }
}

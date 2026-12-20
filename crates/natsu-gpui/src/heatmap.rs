//! Shared paint-only effects for Mono contributions and Usage activity.
//! Layout, calendar offsets and the meaning of a tone belong to each chart.
mod tap;
use crate::visuals::dither::inked;
use gpui::{App, Bounds, Corners, Hitbox, Hsla, Pixels, Point, Window, fill, point, px};
use std::time::Instant;

const MAX_GAIN: f32 = 0.23;
const NEIGHBOR_GAIN: f32 = 0.10;
pub(crate) const GAP: f32 = 3.;

pub(crate) struct Frame {
    pub hovered: Option<usize>,
    lens: Lens,
    ripple: Option<tap::Ripple>,
}

impl Frame {
    pub fn tile(
        &self,
        slot: usize,
        base: Bounds<Pixels>,
        tint: &mut Hsla,
        track: &mut Hsla,
    ) -> Bounds<Pixels> {
        let mut tile = self.lens.transform(base);
        if let Some(pulse) = self.ripple {
            pulse.apply(slot, base, &mut tile, tint, track);
        }
        tile
    }
}

/// Slots count seven days per week, including empty leading calendar positions.
/// A single row uses successive weeks in the same weekday lane.
pub(crate) fn frame(
    window: &mut Window,
    cx: &App,
    hitbox: Hitbox,
    slot: impl Fn(Point<Pixels>) -> Option<usize> + Clone + 'static,
) -> Frame {
    let mouse = window.mouse_position();
    let day_at = move |position, window: &Window| {
        hitbox
            .id
            .is_hovered(window)
            .then(|| slot(position))
            .flatten()
    };
    let hovered = day_at(mouse, window);
    if hovered.is_some() {
        window.set_cursor_style(gpui::CursorStyle::PointingHand, &hitbox);
    }
    let now = Instant::now();
    window.with_global_id("calendar-lens".into(), |id, window| {
        window.with_element_state(id, |state: Option<(Transition, tap::Feedback)>, window| {
            let (mut state, tap) =
                state.unwrap_or_else(|| (Transition::new(now), tap::Feedback::default()));
            let (lens, animating) = state.update(hovered.map(|_| mouse), now, cx.reduce_motion());
            tap.listen(window, day_at);
            let ripple = tap.frame(hovered, now, cx.reduce_motion());
            if animating || tap.animating() {
                window.request_animation_frame();
            }
            (
                Frame {
                    hovered,
                    lens,
                    ripple,
                },
                (state, tap),
            )
        })
    })
}

#[derive(Clone, Copy)]
struct Lens {
    focus: Point<Pixels>,
    strength: f32,
}

impl Lens {
    fn transform(self, base: Bounds<Pixels>) -> Bounds<Pixels> {
        if self.strength == 0. {
            return base;
        }
        let delta = base.center() - self.focus;
        let x = delta.x.as_f32() / (base.size.width.as_f32() + GAP);
        let y = delta.y.as_f32() / (base.size.height.as_f32() + GAP);
        let distance_sq = x * x + y * y;
        // Fit the Gaussian to both the centre and the next cell.
        let falloff = (NEIGHBOR_GAIN / MAX_GAIN).ln();
        let gain = MAX_GAIN * self.strength * (falloff * distance_sq).exp();
        // Let displacement decay more slowly than size so the second ring
        // leaves a gap even while the click wave crosses it.
        let push = NEIGHBOR_GAIN * self.strength * (0.3 * (1. - distance_sq)).exp();
        // Wide Usage buckets grow by the same number of pixels on each
        // axis. Scaling their full width would cover neighbouring buckets.
        let side = base.size.width.min(base.size.height);
        let step = side + px(GAP);
        let mut tile = base.dilate(side * (gain / 2.));
        tile.origin += point(step * (x * push), step * (y * push));
        tile
    }
}

struct Transition {
    focus: Point<Pixels>,
    since: Instant,
    from: f32,
    inside: bool,
}

impl Transition {
    fn new(now: Instant) -> Self {
        Self {
            focus: Point::default(),
            since: now,
            from: 0.,
            inside: false,
        }
    }

    fn strength(&self, now: Instant) -> f32 {
        let duration = if self.inside { 0.12 } else { 0.18 };
        let t = (now.duration_since(self.since).as_secs_f32() / duration).min(1.);
        let target = if self.inside { 1. } else { 0. };
        self.from + (target - self.from) * (t * t * (3. - 2. * t))
    }

    fn update(&mut self, at: Option<Point<Pixels>>, now: Instant, reduced: bool) -> (Lens, bool) {
        let inside = at.is_some();
        if inside != self.inside {
            self.from = self.strength(now);
            self.since = now;
            self.inside = inside;
        }
        if let Some(at) = at {
            self.focus = at;
        }
        let target = if inside { 1. } else { 0. };
        if reduced {
            self.from = target;
        }
        let strength = self.strength(now);
        (
            Lens {
                focus: self.focus,
                strength,
            },
            strength != target,
        )
    }
}

pub(crate) fn radius(tile: Bounds<Pixels>) -> Pixels {
    (tile.size.width.min(tile.size.height) * 0.15).min(px(3.))
}

/// Partition one rectangle at shared edges. GPUI snaps those edges to device
/// pixels. Only the four exterior corners are round, never the Bayer dots.
pub(crate) fn paint(
    window: &mut Window,
    tile: Bounds<Pixels>,
    tone: f32,
    tint: Hsla,
    track: Hsla,
    original: gpui::Size<Pixels>,
) {
    if tile.size.width <= px(0.) || tile.size.height <= px(0.) {
        return;
    }
    let radius = radius(tile);
    if tone == 0. || tone == 1. {
        window.paint_quad(fill(tile, if tone == 0. { track } else { tint }).corner_radii(radius));
        return;
    }
    // Repeat the 4x4 matrix horizontally on wide buckets.
    let cols = 4
        * (original.width.as_f32() / original.height.as_f32().max(1.))
            .round()
            .max(1.) as i32;
    let edge = |x: i32, y: i32| {
        tile.origin
            + point(
                tile.size.width * (x as f32 / cols as f32),
                tile.size.height * (y as f32 / 4.),
            )
    };
    for y in 0..4 {
        for x in 0..cols {
            let dot = Bounds::from_corners(edge(x, y), edge(x + 1, y + 1));
            let color = if inked(x, y, tone) { tint } else { track };
            let mut corners = Corners::default();
            match (x, y) {
                (0, 0) => corners.top_left = radius,
                (0, _) if y == 3 => corners.bottom_left = radius,
                (_, 0) if x == cols - 1 => corners.top_right = radius,
                _ if x == cols - 1 && y == 3 => corners.bottom_right = radius,
                _ => {}
            }
            window.paint_quad(fill(dot, color).corner_radii(corners));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    use std::time::Duration;
    const SIDE: f32 = 12.;
    const STEP: f32 = SIDE + GAP;
    impl Lens {
        fn tile(self, origin: Point<Pixels>, c: i32, r: i32) -> Bounds<Pixels> {
            self.transform(Bounds::new(
                origin + point(px(c as f32 * STEP), px(r as f32 * STEP)),
                size(px(SIDE), px(SIDE)),
            ))
        }
    }
    #[test]
    fn lens_is_radial_centered_and_separated_at_fractional_scales() {
        let origin = point(px(37.), px(101.));
        for (c, r) in [(0, 0), (12, 3), (25, 0), (0, 6)] {
            let focus = origin + point(px(c as f32 * STEP + 6.), px(r as f32 * STEP + 6.));
            let lens = Lens {
                focus,
                strength: 1.,
            };
            let tile = lens.tile(origin, c, r);
            assert_eq!(tile.center(), focus);
            assert!((tile.size.width.as_f32() / SIDE - 1.23).abs() < 0.0001);
            let next = lens.tile(origin, c + 1, r);
            assert!((next.size.width.as_f32() / SIDE - 1.10).abs() < 0.001);
            assert_eq!(next.size, lens.tile(origin, c, r + 1).size);
            assert!(next.size.width > lens.tile(origin, c + 1, r + 1).size.width);
            for scale in [1., 1.25, 1.5, 1.65, 2.] {
                let snap = |p: Pixels| (p.as_f32() * scale).round();
                assert!(snap(next.left()) > snap(tile.right()));
                assert!(snap(lens.tile(origin, c, r + 1).top()) > snap(tile.bottom()));
                assert!(
                    ((snap(tile.left()) + snap(tile.right())) / 2. - focus.x.as_f32() * scale)
                        .abs()
                        <= 0.5
                );
            }
        }
    }

    #[test]
    fn moving_focus_leaves_space_for_the_click_wave_between_rings() {
        let origin = point(px(28.), px(18.));
        // Reserve the largest neighbour pulse on both tiles simultaneously.
        let pulsed = |tile: Bounds<Pixels>| tile.dilate(tile.size.width * 0.03);
        for x in -60..=60 {
            for y in 0..=30 {
                let focus = origin + point(px(6. + x as f32), px(6. + y as f32));
                let lens = Lens {
                    focus,
                    strength: 1.,
                };
                let a = pulsed(lens.tile(origin, 0, 0));
                let b = pulsed(lens.tile(origin, 1, 0));
                assert!(b.left() - a.right() >= px(1.), "focus: {focus:?}");
            }
        }
    }

    #[test]
    fn transition_settles_reverses_and_respects_reduced_motion() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut state = Transition::new(start);
        let p = Some(point(px(10.), px(15.)));
        assert!(!state.update(None, start, false).1);
        assert!(state.update(p, start, false).1);
        assert_eq!(state.update(p, at(60), false).0.strength, 0.5);
        assert!(!state.update(p, at(120), false).1);
        assert!(state.update(None, at(120), false).1);
        let mid = state.update(None, at(210), false).0.strength;
        assert!((mid - 0.5).abs() < 0.001);
        assert_eq!(state.update(p, at(210), false).0.strength, mid);
        assert!(!state.update(p, at(330), false).1);
        assert!(state.update(None, at(330), false).1);
        assert!(!state.update(None, at(510), false).1);
        assert!(!state.update(p, at(510), true).1);
        assert!(!state.update(None, at(510), true).1);
    }
}

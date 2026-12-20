//! The calendar keeps its layout and hit targets fixed. Only paint moves.
use super::{CELL, PITCH, SQUARE, inked};
use gpui::{Bounds, Corners, Hsla, Pixels, Point, Window, fill, point, px, size};
use std::time::Instant;

const STEP: f32 = PITCH as f32 * CELL;
const SIDE: f32 = SQUARE as f32 * CELL;
const MAX_GAIN: f32 = 0.23;
const NEIGHBOR_GAIN: f32 = 0.10;
pub(super) const MAX_SIDE: f32 = SIDE * (1. + MAX_GAIN);

/// Nearest day, splitting each gap in half. Never wrap an unused row into
/// the next week, or invent a future day in the partial final week.
pub(super) fn hit(offset: Point<Pixels>, count: usize) -> Option<usize> {
    let index = |v: Pixels| ((v.as_f32() + (STEP - SIDE) / 2.) / STEP).floor() as i32;
    let (c, r) = (index(offset.x), index(offset.y));
    let i = (c * 7 + r) as usize;
    (c >= 0 && (0..7).contains(&r) && i < count).then_some(i)
}

#[derive(Clone, Copy)]
pub(super) struct Lens {
    focus: Point<Pixels>,
    strength: f32,
}

impl Lens {
    pub(super) fn tile(self, origin: Point<Pixels>, c: i32, r: i32) -> Bounds<Pixels> {
        let center = origin
            + point(
                px(c as f32 * STEP + SIDE / 2.),
                px(r as f32 * STEP + SIDE / 2.),
            );
        let delta = center - self.focus;
        let x = delta.x.as_f32() / STEP;
        let y = delta.y.as_f32() / STEP;
        let distance_sq = x * x + y * y;
        // Fit the Gaussian to both the centre and the next cell.
        let falloff = (NEIGHBOR_GAIN / MAX_GAIN).ln();
        let gain = MAX_GAIN * self.strength * (falloff * distance_sq).exp();
        // Let displacement decay more slowly than size so the second ring
        // leaves a gap even while the click wave crosses it.
        let push = NEIGHBOR_GAIN * self.strength * (0.3 * (1. - distance_sq)).exp();
        let side = px(SIDE * (1. + gain));
        let center = center + delta * push;
        Bounds::new(center - point(side / 2., side / 2.), size(side, side))
    }
}

pub(super) struct Transition {
    focus: Point<Pixels>,
    since: Instant,
    from: f32,
    inside: bool,
}

impl Transition {
    pub(super) fn new(now: Instant) -> Self {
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

    pub(super) fn update(
        &mut self,
        at: Option<Point<Pixels>>,
        now: Instant,
        reduced: bool,
    ) -> (Lens, bool) {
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

/// Partition one rectangle at shared edges. GPUI snaps those edges to device
/// pixels. Only the four exterior corners are round, never the Bayer dots.
pub(super) fn paint(window: &mut Window, tile: Bounds<Pixels>, tone: f32, tint: Hsla, track: Hsla) {
    let radius = px((tile.size.width.as_f32() * 0.15).min(3.));
    if tone == 0. || tone == 1. {
        window.paint_quad(fill(tile, if tone == 0. { track } else { tint }).corner_radii(radius));
        return;
    }
    let step = tile.size.width / SQUARE as f32;
    let edge = |x: i32, y: i32| tile.origin + point(step * x as f32, step * y as f32);
    let last = SQUARE - 1;
    for y in 0..SQUARE {
        for x in 0..SQUARE {
            let dot = Bounds::from_corners(edge(x, y), edge(x + 1, y + 1));
            let color = if inked(x, y, tone) { tint } else { track };
            let mut corners = Corners::default();
            match (x, y) {
                (0, 0) => corners.top_left = radius,
                (0, _) if y == last => corners.bottom_left = radius,
                (_, 0) if x == last => corners.top_right = radius,
                _ if x == last && y == last => corners.bottom_right = radius,
                _ => {}
            }
            window.paint_quad(fill(dot, color).corner_radii(corners));
        }
    }
}

pub(super) fn readout_area(
    plot: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    center: Point<Pixels>,
    width: f32,
) -> Bounds<Pixels> {
    let mut area = plot.intersect(&viewport);
    let gap = px(14.);
    if (plot.right() - center.x).max(center.x - plot.left()) < px(width) + gap {
        if center.y < viewport.center().y {
            area.origin.y = center.y + gap;
            area.size.height = viewport.bottom() - area.top();
        } else {
            area.origin.y = viewport.top();
            area.size.height = center.y - gap - area.top();
        }
    }
    area
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn partial_week_and_gaps_use_the_original_snapped_grid() {
        let count = 25 * 7 + 2;
        let hit_at = |x, y| hit(point(px(x), px(y)), count);
        assert_eq!(hit_at(381., 6.), Some(count - 2));
        assert_eq!(hit_at(387., 12.), Some(count - 2));
        assert_eq!(hit_at(381., 13.49), Some(count - 2));
        assert_eq!(hit_at(381., 13.51), Some(count - 1));
        assert_eq!(hit_at(381., 36.), None);
        assert_eq!(hit_at(389., 6.), None);
        assert_eq!(hit_at(6., 104.), None);
        assert_eq!(hit_at(-2., 6.), None);
        assert_eq!(hit_at(13.49, 6.), Some(0));
        assert_eq!(hit_at(13.51, 6.), Some(7));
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

    #[test]
    fn narrow_readout_leaves_room_for_the_focus() {
        let viewport = Bounds::new(Point::default(), size(px(300.), px(600.)));
        for y in [120., 420.] {
            let center = point(px(150.), px(y));
            let area = readout_area(viewport, viewport, center, 190.);
            assert!(!area.contains(&center));
            assert!(area.size.height >= px(136.));
        }
    }
}

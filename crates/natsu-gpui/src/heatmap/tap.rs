//! Local button feedback. Store day indices so a resize never moves a
//! ripple to a different date, and never use animated geometry for input.
use gpui::{
    Bounds, DispatchPhase, Hsla, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Window,
};
use std::{cell::Cell, rc::Rc, time::Instant};

const RADIUS: f32 = 3.;
const DELAY_MS: f32 = 60.;
const PULSE_MS: f32 = 160.;

#[derive(Clone, Copy, Default)]
enum Tap {
    #[default]
    Idle,
    Down(usize),
    Released(usize, Instant),
}

#[derive(Default)]
pub(super) struct Feedback(Rc<Cell<Tap>>);

#[derive(Clone, Copy)]
pub(super) struct Ripple {
    day: usize,
    age_ms: f32,
    reduced: bool,
}

impl Feedback {
    pub(super) fn listen(
        &self,
        window: &mut Window,
        day_at: impl Fn(Point<Pixels>, &Window) -> Option<usize> + Clone + 'static,
    ) {
        let down = self.0.clone();
        let press_at = day_at.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, w, _| {
            if phase == DispatchPhase::Bubble
                && e.button == MouseButton::Left
                && let Some(day) = press_at(e.position, w)
            {
                down.set(Tap::Down(day));
                w.refresh();
            }
        });
        // Observe releases even outside the canvas, without consuming a drag.
        let up = self.0.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, w, _| {
            if phase == DispatchPhase::Capture
                && e.button == MouseButton::Left
                && let Tap::Down(day) = up.get()
            {
                up.set(if day_at(e.position, w) == Some(day) {
                    Tap::Released(day, Instant::now())
                } else {
                    Tap::Idle
                });
                w.refresh();
            }
        });
    }

    pub(super) fn frame(
        &self,
        hovered: Option<usize>,
        now: Instant,
        reduced: bool,
    ) -> Option<Ripple> {
        let (day, age_ms) = match self.0.get() {
            Tap::Idle => return None,
            Tap::Down(day) if hovered == Some(day) => (day, 0.),
            Tap::Released(day, at) if !reduced => {
                (day, now.duration_since(at).as_secs_f32() * 1000.)
            }
            _ => {
                self.0.set(Tap::Idle);
                return None;
            }
        };
        if age_ms >= RADIUS * DELAY_MS + PULSE_MS {
            self.0.set(Tap::Idle);
            return None;
        }
        Some(Ripple {
            day,
            age_ms,
            reduced,
        })
    }

    pub(super) fn animating(&self) -> bool {
        matches!(self.0.get(), Tap::Released(..))
    }
}

impl Ripple {
    pub(super) fn apply(
        self,
        ix: usize,
        base: Bounds<Pixels>,
        tile: &mut Bounds<Pixels>,
        tint: &mut Hsla,
        track: &mut Hsla,
    ) {
        let dx = (ix / 7).abs_diff(self.day / 7) as f32;
        let dy = (ix % 7).abs_diff(self.day % 7) as f32;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance > RADIUS {
            return;
        }
        // Press in, then ease back to the lens size. The neighbours receive
        // a single outward pulse, never changing the calendar's Bayer levels.
        let (scale, light) = if ix == self.day {
            let press = (1. - self.age_ms / 110.).max(0.).powi(3);
            (-0.14 * press, press)
        } else {
            let t = (self.age_ms - distance * DELAY_MS) / PULSE_MS;
            if !(0.0..1.0).contains(&t) {
                return;
            }
            let pulse = (std::f32::consts::PI * t).sin().powi(2) * (1. - distance / 4.);
            (0.08 * pulse, pulse)
        };
        if !self.reduced {
            // The pointer can catch up to the wave on a neighbouring day.
            let side = tile.size.width.min(tile.size.height);
            let max = base.size.width.min(base.size.height) * (1. + super::MAX_GAIN);
            *tile = tile.dilate(((side * (1. + scale)).min(max) - side) / 2.);
        }
        track.a += 0.10 * light;
        tint.l += (1. - tint.l) * 0.24 * light;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};
    use std::time::Duration;

    fn sample(ripple: Ripple, ix: usize, side: f32) -> (f32, f32) {
        let mut tile = Bounds::new(Point::default(), size(px(side), px(side)));
        let center = tile.center();
        let mut track = Hsla::default();
        ripple.apply(
            ix,
            Bounds::new(Point::default(), size(px(12.), px(12.))),
            &mut tile,
            &mut Hsla::default(),
            &mut track,
        );
        assert_eq!(tile.center(), center);
        (tile.size.width.as_f32(), track.a)
    }

    #[test]
    fn press_rebounds_and_wave_travels_by_grid_distance_then_stops() {
        let start = Instant::now();
        let tap = Feedback::default();
        tap.0.set(Tap::Down(7));
        let down = tap.frame(Some(7), start, false).unwrap();
        assert!(sample(down, 7, 12.).0 < 12.);
        assert!(!tap.animating());
        tap.0.set(Tap::Released(7, start));
        let frame = |ms| tap.frame(None, start + Duration::from_millis(ms), false);
        let wave = frame(140).unwrap();
        assert!(tap.animating());
        assert_eq!(sample(wave, 7, 12.).0, 12.);
        assert_eq!(sample(wave, 8, 12.), sample(wave, 0, 12.));
        assert!(sample(wave, 8, 12.).0 > 12.);
        assert_eq!(sample(wave, 6, 12.).0, 12., "no wrap across weeks");
        assert_eq!(sample(wave, 10, 12.).0, 12.);
        assert!(sample(frame(260).unwrap(), 10, 12.).0 > 12.);
        assert_eq!(sample(wave, 8, 14.).0, 12. * (1. + super::super::MAX_GAIN));
        assert!(frame(341).is_none());
        assert!(!tap.animating());
    }

    #[test]
    fn cancel_or_reduced_motion_does_not_leave_a_running_wave() {
        let now = Instant::now();
        let tap = Feedback::default();
        tap.0.set(Tap::Down(3));
        assert!(tap.frame(Some(4), now, false).is_none());
        assert!(tap.frame(Some(3), now, false).is_none());
        tap.0.set(Tap::Down(3));
        let (side, light) = sample(tap.frame(Some(3), now, true).unwrap(), 3, 12.);
        assert_eq!(side, 12.);
        assert!(light > 0.);
        tap.0.set(Tap::Released(3, now));
        assert!(tap.frame(Some(3), now, true).is_none());
        assert!(!tap.animating());
    }
}

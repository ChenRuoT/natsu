//! The calendar keeps its layout and hit targets fixed. Only paint moves.
use super::{CELL, PITCH, SQUARE};
use gpui::{Bounds, Pixels, Point, px};

const STEP: f32 = PITCH as f32 * CELL;
const SIDE: f32 = SQUARE as f32 * CELL;
/// Nearest day, splitting each gap in half. Never wrap an unused row into
/// the next week, or invent a future day in the partial final week.
pub(super) fn hit(offset: Point<Pixels>, count: usize) -> Option<usize> {
    let index = |v: Pixels| ((v.as_f32() + (STEP - SIDE) / 2.) / STEP).floor() as i32;
    let (c, r) = (index(offset.x), index(offset.y));
    let i = (c * 7 + r) as usize;
    (c >= 0 && (0..7).contains(&r) && i < count).then_some(i)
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
    use gpui::{point, size};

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

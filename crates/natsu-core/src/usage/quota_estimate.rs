//! A rough guess at how much of a quota window one model or project took. It
//! splits what the provider says is used among the turns Natsu saved in the
//! window's current cycle, so it is too high when the account is also used
//! elsewhere, and providers do not publish how they weigh models. Interfaces
//! mark every such figure with `~`; `attribution` itself only ranks.
use super::statistics::Totals;

/// The percentage points of the window's quota that `part` of `whole` stands
/// for. A reported cost weighs models and cached input much as plans do, so it
/// goes before tokens when every turn has one and no subagents, whose cost
/// nothing reports.
pub fn points(used_percent: f64, part: &Totals, whole: &Totals) -> Option<f64> {
    let priced = whole.priced == whole.turns && whole.reported > 0. && whole.subagents == 0.;
    let (part, whole) = if priced {
        (part.reported, whole.reported)
    } else {
        (part.tokens(), whole.tokens())
    };
    (whole > 0. && used_percent.is_finite())
        .then(|| used_percent.clamp(0., 100.) * (part / whole).clamp(0., 1.))
}

/// `~25%`; below one percent, `~0.4%`.
pub fn text(points: f64) -> String {
    if points >= 0.95 || points < 0.05 {
        format!("~{points:.0}%")
    } else {
        format!("~{points:.1}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_used_part_by_cost_only_when_every_turn_has_one() {
        let totals = |input, reported, turns, priced| Totals {
            input,
            reported,
            turns,
            priced,
            ..Default::default()
        };
        let part = totals(10., 3., 1, 1);
        assert_eq!(points(40., &part, &totals(100., 4., 2, 2)), Some(30.));
        assert_eq!(points(40., &part, &totals(100., 4., 2, 1)), Some(4.));
        // The reported cost leaves subagents out.
        let mut whole = totals(100., 4., 2, 2);
        whole.subagents = 20.;
        assert_eq!(points(40., &part, &whole), Some(4.));
        assert_eq!(points(40., &part, &Totals::default()), None);
    }

    #[test]
    fn always_reads_as_an_estimate() {
        let shown: Vec<_> = [25.4, 1., 0.97, 0.42, 0.01, 0.].map(text).into();
        assert_eq!(shown, ["~25%", "~1%", "~1%", "~0.4%", "~0%", "~0%"]);
    }
}

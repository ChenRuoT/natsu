//! Axis scales for the usage charts, ported from chartScale.ts: a domain, its
//! ticks and a 0..1 position.

#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    pub ticks: Vec<f64>,
    pub min: f64,
    pub max: f64,
    log: bool,
}
impl Scale {
    /// A fixed linear domain with the given ticks.
    pub fn fixed(ticks: Vec<f64>, min: f64, max: f64) -> Self {
        Self {
            ticks,
            min,
            max,
            log: false,
        }
    }
    /// `value`'s position from `min` (0) to `max` (1).
    pub fn at(&self, value: f64) -> f64 {
        if self.log {
            (value.ln() - self.min.ln()) / (self.max.ln() - self.min.ln())
        } else {
            (value - self.min) / (self.max - self.min)
        }
    }
}

/// `Number(x.toPrecision(12))`: drops the float noise a tick step leaves.
fn precise(x: f64) -> f64 {
    format!("{x:.11e}").parse().unwrap_or(x)
}

fn nice_step(rough: f64) -> f64 {
    let decade = 10f64.powf(rough.log10().floor());
    [1., 2., 2.5, 5., 10.]
        .into_iter()
        .find(|n| n * decade >= rough)
        .unwrap_or(10.)
        * decade
}

/// Round ticks covering `min..max`; pass 0 as `min` for a bar baseline.
pub fn linear_scale(mut min: f64, mut max: f64, count: usize) -> Scale {
    // `!(max > min)`, NaN included.
    if max.is_nan() || min.is_nan() || max <= min {
        let pad = if max.abs() / 2. != 0. {
            max.abs() / 2.
        } else {
            1.
        };
        min = (max - pad).max(0.);
        max += pad;
    }
    let step = nice_step((max - min) / count as f64);
    let low = (min / step + 1e-9).floor() * step;
    let high = (max / step - 1e-9).ceil() * step;
    let mut ticks = Vec::new();
    let mut i = 0.;
    while low + i * step <= high + step / 2. {
        ticks.push(precise(low + i * step));
        i += 1.;
    }
    Scale {
        ticks,
        min: low,
        max: high,
        log: false,
    }
}

/// 1-2-5 ticks per decade, for values that span an order of magnitude.
pub fn log_scale(min: f64, max: f64) -> Scale {
    let mut ticks = Vec::new();
    let mut e = min.log10().floor() as i32 - 1;
    loop {
        for n in [1., 2., 5.] {
            ticks.push(precise(n * 10f64.powi(e)));
        }
        if 10f64.powi(e) > max {
            break;
        }
        e += 1;
    }
    let first = ticks
        .iter()
        .filter(|tick| **tick <= min * (1. + 1e-9))
        .count()
        .saturating_sub(1);
    let last = ticks
        .iter()
        .position(|tick| *tick >= max * (1. - 1e-9))
        .unwrap_or(ticks.len() - 1);
    let kept = ticks[first..=last.max(first)].to_vec();
    Scale {
        min: kept[0],
        max: kept[kept.len() - 1],
        ticks: kept,
        log: true,
    }
}

/// A log axis once the values span a decade, where a linear one would crowd
/// the low end.
pub fn positive_scale(min: f64, max: f64) -> Scale {
    if max / min >= 10. {
        log_scale(min, max)
    } else {
        linear_scale(min, max, 4)
    }
}

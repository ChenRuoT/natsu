/** Axis scales for the usage charts: a domain, its ticks and a 0..1 position. */
export type Scale = {
  ticks: number[];
  min: number;
  max: number;
  at: (value: number) => number;
};

function niceStep(rough: number) {
  const decade = 10 ** Math.floor(Math.log10(rough));
  return ([1, 2, 2.5, 5, 10].find((n) => n * decade >= rough) ?? 10) * decade;
}

/** Round ticks covering `min`..`max`; pass 0 as `min` for a bar baseline. */
export function linearScale(min: number, max: number, count = 4): Scale {
  if (!(max > min)) {
    const pad = Math.abs(max) / 2 || 1;
    min = Math.max(0, max - pad);
    max = max + pad;
  }
  const step = niceStep((max - min) / count);
  const low = Math.floor(min / step + 1e-9) * step;
  const high = Math.ceil(max / step - 1e-9) * step;
  const ticks: number[] = [];
  for (let i = 0; low + i * step <= high + step / 2; i++)
    ticks.push(Number((low + i * step).toPrecision(12)));
  return {
    ticks,
    min: low,
    max: high,
    at: (value) => (value - low) / (high - low),
  };
}

/** 1-2-5 ticks per decade, for values that span an order of magnitude. */
export function logScale(min: number, max: number): Scale {
  const ticks: number[] = [];
  for (let e = Math.floor(Math.log10(min)) - 1; ; e++) {
    for (const n of [1, 2, 5])
      ticks.push(Number((n * 10 ** e).toPrecision(12)));
    if (10 ** e > max) break;
  }
  const first = ticks.filter((tick) => tick <= min * (1 + 1e-9)).length - 1;
  const last = ticks.findIndex((tick) => tick >= max * (1 - 1e-9));
  const kept = ticks.slice(Math.max(0, first), last + 1);
  const low = Math.log(kept[0]);
  const high = Math.log(kept[kept.length - 1]);
  return {
    ticks: kept,
    min: kept[0],
    max: kept[kept.length - 1],
    at: (value) => (Math.log(value) - low) / (high - low),
  };
}

/** A log axis once the values span a decade, where a linear one would crowd the low end. */
export function positiveScale(min: number, max: number): Scale {
  return max / min >= 10 ? logScale(min, max) : linearScale(min, max);
}

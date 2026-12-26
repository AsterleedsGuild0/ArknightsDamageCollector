/** A plotted sample: its game time and its place in the chart's coordinates. */
export interface LinePoint {
  seconds: number;
  x: number;
  y: number;
}

const digits = (value: number) => Number(value.toFixed(1));

/** The mean of each bucket of `bucket` game seconds, between the exact first and last points. */
function knots(points: LinePoint[], bucket: number): LinePoint[] {
  const result: LinePoint[] = [];
  const push = (knot: LinePoint) => {
    const last = result.at(-1);
    if (!last || knot.seconds > last.seconds) result.push(knot);
  };
  push(points[0]);
  let current = Math.floor(points[0].seconds / bucket);
  let sum = { seconds: 0, x: 0, y: 0, count: 0 };
  const mean = () => ({
    seconds: sum.seconds / sum.count,
    x: sum.x / sum.count,
    y: sum.y / sum.count,
  });
  for (const point of points) {
    const index = Math.floor(point.seconds / bucket);
    if (index !== current) {
      push(mean());
      sum = { seconds: 0, x: 0, y: 0, count: 0 };
      current = index;
    }
    sum = {
      seconds: sum.seconds + point.seconds,
      x: sum.x + point.x,
      y: sum.y + point.y,
      count: sum.count + 1,
    };
  }
  push(mean());
  push(points[points.length - 1]);
  return result;
}

/**
 * A smoothing bucket of game seconds at most about `pitch` chart units wide when `span` seconds
 * fill `width` units. A power of two: it changes only when the span doubles, and buckets follow
 * the game clock, so the curve stays put while the chart scrolls.
 */
export function smoothingBucket(span: number, width: number, pitch: number): number {
  return 2 ** Math.floor(Math.log2((span * pitch) / width));
}

/**
 * SVG path data for a line through `points`, which increase in time: Steffen's monotone cubic.
 * Between two points it stays within their values, so a rate never dips below zero, bulges
 * above a peak or turns back. With a `bucket` of game seconds, it runs through the mean of each
 * bucket instead of every point, between the exact first and last points. With smoothing
 * disabled, join the original samples with straight segments without bucketing.
 */
export function linePath(points: LinePoint[], bucket = 0, smooth = true): string {
  const at = smooth && bucket > 0 && points.length > 2 ? knots(points, bucket) : points;
  const straight = () =>
    at.map((p, i) => `${i === 0 ? 'M' : 'L'}${digits(p.x)} ${digits(p.y)}`).join(' ');
  if (!smooth || at.length < 3) return straight();
  const widths = at.slice(1).map((p, k) => p.x - at[k].x);
  if (widths.some((h) => !(h > 0))) return straight();
  const slopes = widths.map((h, k) => (at[k + 1].y - at[k].y) / h);
  const tangents = at.map(() => 0);
  for (let k = 1; k < at.length - 1; k++) {
    const [s0, s1, h0, h1] = [slopes[k - 1], slopes[k], widths[k - 1], widths[k]];
    if (s0 * s1 > 0) {
      const p = (s0 * h1 + s1 * h0) / (h0 + h1);
      tangents[k] = Math.sign(s0) * Math.min(2 * Math.abs(s0), 2 * Math.abs(s1), Math.abs(p));
    }
  }
  const n = at.length;
  tangents[0] = (3 * slopes[0] - tangents[1]) / 2;
  tangents[n - 1] = (3 * slopes[n - 2] - tangents[n - 2]) / 2;
  let d = `M${digits(at[0].x)} ${digits(at[0].y)}`;
  for (let k = 0; k < n - 1; k++) {
    const [a, b, third] = [at[k], at[k + 1], widths[k] / 3];
    d +=
      ` C${digits(a.x + third)} ${digits(a.y + third * tangents[k])}` +
      ` ${digits(b.x - third)} ${digits(b.y - third * tangents[k + 1])}` +
      ` ${digits(b.x)} ${digits(b.y)}`;
  }
  return d;
}

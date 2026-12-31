// The Band page's arithmetic, kept apart from the page so node can test it
// (scripts/bandView.test.mjs): the radio's own spectrum, by frequency, and
// where the radio must be tuned to put a signal in the middle of the modem.
import type { BandPicture } from "./bindings/BandPicture";
import { CENTRE_HZ } from "./spectrumView.ts";

/** The widths the radio has, each side of its frequency. */
export const SPANS_HZ = [2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000] as const;
/** The top of the radio's own scale. It says nothing about dB. */
export const POINT_MAX = 160;

/** One picture: levels from 0 to POINT_MAX, evenly spread from `lowHz` to `highHz`. */
export type Sweep = { lowHz: number; highHz: number; points: Uint8Array };
export type Range = Pick<Sweep, "lowHz" | "highHz">;

/** The picture's points, or null when there is nothing in it to draw. */
export function sweepOf(p: BandPicture | null): Sweep | null {
  if (p?.state !== "on" || !(p.highHz > p.lowHz) || p.points.length < 4) return null;
  const points = new Uint8Array(p.points.length >> 1);
  for (let i = 0; i < points.length; i++) points[i] = Math.min(POINT_MAX, Number.parseInt(p.points.slice(2 * i, 2 * i + 2), 16) || 0);
  return { lowHz: p.lowHz, highHz: p.highHz, points };
}

export const xOfHz = (hz: number, r: Range, width: number) => ((hz - r.lowHz) / (r.highHz - r.lowHz)) * width;
export const hzOfX = (x: number, r: Range, width: number) => r.lowHz + (x / width) * (r.highHz - r.lowHz);

/** `s` as `view` shows it, `width` pixels wide, 0 to 1; NaN where it has nothing. The
 *  strongest point under a pixel counts, so a narrow signal is never lost. */
export function levels(s: Sweep, view: Range, width: number): Float32Array {
  const out = new Float32Array(width);
  const last = s.points.length - 1;
  const at = (x: number) => xOfHz(hzOfX(x, view, width), s, last);
  for (let x = 0; x < width; x++) {
    const from = at(x);
    const to = at(x + 1);
    if (to < 0 || from > last) {
      out[x] = Number.NaN;
      continue;
    }
    const mid = Math.min(last, Math.max(0, (from + to) / 2));
    const i = Math.floor(mid);
    let v = s.points[i] + ((s.points[Math.min(last, i + 1)] ?? 0) - s.points[i]) * (mid - i);
    for (let k = Math.max(0, Math.ceil(from)); k <= Math.min(last, Math.floor(to)); k++) v = Math.max(v, s.points[k]);
    out[x] = v / POINT_MAX;
  }
  return out;
}

/** The dial frequency that puts `hz` in the middle of the modem's audio, to 100 Hz. */
export const dialFor = (hz: number) => Math.round((hz - CENTRE_HZ) / 100) * 100;

/** What the modem uses on the air, with the radio at `dial` in USB. */
export const modemBand = (dial: number, bandwidth: number): Range => ({ lowHz: dial + CENTRE_HZ - bandwidth / 2, highHz: dial + CENTRE_HZ + bandwidth / 2 });

/** The width the picture has, if it is one of the radio's. */
export const spanOf = (r: Range | null) => (r ? SPANS_HZ.find((s) => Math.abs((r.highHz - r.lowHz) / 2 - s) < s / 50) ?? null : null);

/** Five labels in MHz, from edge to edge. */
export function mhzTicks(r: Range): string[] {
  const digits = r.highHz - r.lowHz < 10_000 ? 5 : 4;
  return [0, 1, 2, 3, 4].map((i) => (hzOfX(i, r, 4) / 1e6).toFixed(digits));
}

/** "2.5" from 2500. */
export const khz = (hz: number) => String(hz / 1000);

// ---- clear spots: gaps wide enough for the modem where nothing was heard lately

/** Beyond this width one point covers more than 400 Hz, too coarse to call a gap clear. */
export const CLEAR_MAX_SPAN_HZ = 50_000;
/** How long a gap must have been quiet, and how much must have been heard before any is marked. */
export const CLEAR_MS = 10_000;
export const CLEAR_MIN_MS = 5_000;
/** Kept free on each side of a signal. */
const GUARD_HZ = 200;
/** This far above the quietest part counts as a signal, on the radio's scale. Chosen on made-up noise. */
const ABOVE_NOISE = 16;
/** A quietest part louder than this is not noise: the whole picture is in use. */
const NOISE_MAX = 90;

/** The strongest level at each point over the last CLEAR_MS, for one picture that did not move. */
export class Heard {
  private kept: { s: Sweep; at: number }[] = [];
  add(s: Sweep, at: number) {
    const before = this.kept[this.kept.length - 1]?.s;
    if (before && (before.lowHz !== s.lowHz || before.highHz !== s.highHz || before.points.length !== s.points.length)) this.kept = [];
    this.kept.push({ s, at });
    this.kept = this.kept.filter((k) => at - k.at <= CLEAR_MS);
  }
  clear() {
    this.kept = [];
  }
  /** Null until enough was heard. */
  peak(): Sweep | null {
    const last = this.kept[this.kept.length - 1];
    if (!last || last.at - this.kept[0].at < CLEAR_MIN_MS) return null;
    const points = Uint8Array.from(last.s.points);
    for (const { s } of this.kept) s.points.forEach((v, i) => (points[i] = Math.max(points[i], v)));
    return { ...last.s, points };
  }
}

/** The gaps in `peak` where a signal `bandwidth` wide fits. A hint: weak signals can be missed. */
export function clearSpots(peak: Sweep | null, bandwidth: number): Range[] {
  if (!peak || (peak.highHz - peak.lowHz) / 2 > CLEAR_MAX_SPAN_HZ * 1.02) return [];
  const { points, lowHz, highHz } = peak;
  const noise = [...points].sort((a, b) => a - b)[Math.floor(points.length / 10)];
  if (noise > NOISE_MAX) return [];
  const step = (highHz - lowHz) / (points.length - 1);
  const out: Range[] = [];
  let from = 0;
  for (let i = 0; i <= points.length; i++) {
    if (i < points.length && points[i] <= noise + ABOVE_NOISE) continue;
    // What lies beyond the picture's edge is not known, so the edge is treated as a signal.
    const gap = { lowHz: lowHz + (from - 1) * step + GUARD_HZ, highHz: lowHz + i * step - GUARD_HZ };
    if (from === 0) gap.lowHz = lowHz + GUARD_HZ;
    if (i === points.length) gap.highHz = highHz - GUARD_HZ;
    if (i > from && gap.highHz - gap.lowHz >= bandwidth) out.push(gap);
    from = i + 1;
  }
  return out;
}

/** Where a click at `hz` puts the modem's middle: inside a clear spot, so that all of it fits. */
export function placeIn(hz: number, spots: Range[], bandwidth: number): number {
  const spot = spots.find((r) => hz >= r.lowHz && hz <= r.highHz);
  return spot ? Math.min(spot.highHz - bandwidth / 2, Math.max(spot.lowHz + bandwidth / 2, hz)) : hz;
}

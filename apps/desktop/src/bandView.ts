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

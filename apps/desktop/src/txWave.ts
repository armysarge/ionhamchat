// The picture behind the header while the radio transmits (TxWave.vue): waves that
// leave the logo's aerial and run along the window's top edge. Only arithmetic here,
// tested on its own; the component draws it.

/** Pictures a second: smooth enough for waves, half the work of every screen refresh. */
export const FPS = 30;
/** How long it takes to come up at key-up and to go at key-down. */
export const RISE_MS = 120;
export const FALL_MS = 220;
/** How fast the waves travel and how far apart they are, in CSS pixels. */
export const SPEED = 420;
export const SPACING = 92;
/** Key-ups closer than this belong together (a link takes turns every few
 *  seconds): only the first sends the wide ring over the page. */
export const QUIET_MS = 20_000;

/** The strength (0 to 1) `dt` ms later: towards 1 while on, towards 0 when off. */
export function nextLevel(level: number, on: boolean, dt: number): number {
  return on ? Math.min(1, level + dt / RISE_MS) : Math.max(0, level - dt / FALL_MS);
}

/** The radii of the waves on their way after `ms`, nearest first, up to `reach`. */
export function waveRadii(ms: number, reach: number): number[] {
  const front = (ms / 1000) * SPEED;
  const out: number[] = [];
  for (let r = front % SPACING; r <= Math.min(front, reach); r += SPACING) out.push(r);
  return out;
}

/** A wave's strength at `r` of `reach`: full at the aerial, nothing at the end. */
export const fade = (r: number, reach: number): number => Math.max(0, 1 - r / reach) ** 1.4;

/** The carrier's height (0 to 1) at `x` pixels from the aerial after `ms`: a
 *  crest for every wave, with a data signal's unrest in it, travelling outwards. */
export function carrier(x: number, ms: number): number {
  const u = x - (ms / 1000) * SPEED;
  const packet = 0.5 + 0.5 * Math.sin(u * ((2 * Math.PI) / SPACING));
  const tones = 0.55 + 0.25 * Math.sin(u * 0.31 + ms * 0.004) + 0.2 * Math.sin(u * 0.53 - ms * 0.007);
  return (0.18 + 0.82 * packet * packet) * tones;
}

/** Whether this key-up opens a new over, so the wide ring goes out. */
export const opensOver = (lastKeyedMs: number | null, nowMs: number): boolean => lastKeyedMs === null || nowMs - lastKeyedMs > QUIET_MS;

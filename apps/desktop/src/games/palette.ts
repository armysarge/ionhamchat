// The game scene's colours, read from the theme (no colour literal lives here: the
// fallback grey is a number, and every real colour is a theme token).
/** The theme colours the scene uses, as numbers (themes/presets.ts sets them; applyTheme keeps them hex). */
export type Palette = Record<"board" | "square" | "mark" | "p1" | "p2" | "canvas" | "text" | "success" | "warning" | "danger", number>;
const PALETTE_TOKENS: Record<keyof Palette, string> = {
  board: "game-board", square: "game-square", mark: "game-mark", p1: "game-p1", p2: "game-p2",
  canvas: "canvas", text: "text", success: "success", warning: "warning", danger: "danger",
};
/** A hex colour to a number; anything else gives the fallback. */
export function hexNumber(value: string, fallback: number): number {
  const m = /^#([0-9a-f]{6})$/i.exec(value.trim()) ?? /^#([0-9a-f]{3})$/i.exec(value.trim());
  if (!m) return fallback;
  const h = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
  return parseInt(h, 16);
}
/** The palette from the window's current theme (a token that is missing reads as mid grey). */
export function readPalette(root: HTMLElement = document.documentElement): Palette {
  const style = getComputedStyle(root);
  const out = {} as Palette;
  for (const [key, token] of Object.entries(PALETTE_TOKENS) as [keyof Palette, string][])
    out[key] = hexNumber(style.getPropertyValue(`--${token}`), 0x808080);
  return out;
}
/** a and b mixed: t = 0 gives a, t = 1 gives b. */
export function mix(a: number, b: number, t: number): number {
  const ch = (shift: number) => Math.round(((a >> shift) & 255) * (1 - t) + ((b >> shift) & 255) * t);
  return (ch(16) << 16) | (ch(8) << 8) | ch(0);
}
/** Rough brightness of a colour, 0 to 255 (Rec. 709 weights; enough to pick the brighter of two). */
const brightness = (c: number) => 0.2126 * ((c >> 16) & 255) + 0.7152 * ((c >> 8) & 255) + 0.0722 * (c & 255);
/** The colour the scene is lit with: the brighter of the text and the background, so a light theme's dark text never dims the board and Night Red stays red. */
export function lightOf(c: Pick<Palette, "text" | "canvas">): number {
  return brightness(c.text) >= brightness(c.canvas) ? c.text : c.canvas;
}

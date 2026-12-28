// What the spectrum and waterfall canvases share.

/** A theme token's value, as CSS gives it. */
export const token = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(`--${name}`).trim();
/** A theme token's red, green and blue, read through a canvas so any CSS form works. */
export function channels(name: string): [number, number, number] {
  const value = token(name);
  const c = document.createElement("canvas").getContext("2d");
  if (!c || !value) return [0, 0, 0];
  c.fillStyle = value;
  const hex = c.fillStyle.replace("#", "");
  return [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) || 0) as [number, number, number];
}

/** The canvas at the screen's own pixels. */
export function fit(canvas: HTMLCanvasElement) {
  const w = Math.max(1, Math.round(canvas.clientWidth * devicePixelRatio));
  const h = Math.max(1, Math.round(canvas.clientHeight * devicePixelRatio));
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
}

// The tilted chess view (scene.ts): every square's outline is on the canvas, in perspective,
// and the outlines tile the board, so the HTML squares laid over it line up with what is drawn.
import test from "node:test";
import assert from "node:assert/strict";
import { cellQuads, chessCamera } from "../src/games/scene.ts";

const quads = cellQuads(chessCamera(8), 8);
const area = (q) => Math.abs(q.reduce((s, [x, y], i) => { const [x2, y2] = q[(i + 1) % 4]; return s + x * y2 - x2 * y; }, 0)) / 2;

test("all 64 squares are inside the canvas", () => {
  assert.equal(quads.length, 64);
  for (const q of quads) for (const [x, y] of q) assert.ok(x > 0 && x < 1 && y > 0 && y < 1, `${x}, ${y}`);
});

test("the view is in perspective: the near rank is drawn bigger than the far rank", () => {
  const far = quads.slice(0, 8).reduce((s, q) => s + area(q), 0);
  const near = quads.slice(56).reduce((s, q) => s + area(q), 0);
  assert.ok(near > far * 1.15, `near ${near} far ${far}`);
});

test("the view is turned: a rank is not level on screen", () => {
  const [a, b] = [quads[56][3], quads[63][2]];
  assert.ok(Math.abs(a[1] - b[1]) > 0.02, `${a} ${b}`);
});

test("each outline is convex and the squares do not overlap", () => {
  for (const q of quads) {
    const signs = q.map(([x, y], i) => { const [x2, y2] = q[(i + 1) % 4]; const [x3, y3] = q[(i + 2) % 4]; return Math.sign((x2 - x) * (y3 - y2) - (y2 - y) * (x3 - x2)); });
    assert.ok(signs.every((s) => s === signs[0]), "convex");
  }
  const total = quads.reduce((s, q) => s + area(q), 0);
  const board = area([quads[0][0], quads[7][1], quads[63][2], quads[56][3]]);
  assert.ok(total < board && total > board * 0.9, `${total} vs ${board}`);
});

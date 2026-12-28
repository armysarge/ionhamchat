// Unit tests for src/bandView.ts: the radio's own spectrum by frequency, and click to tune.
// Run from the repo root: node --test apps/desktop/scripts/bandView.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { dialFor, hzOfX, levels, mhzTicks, modemBand, spanOf, sweepOf, xOfHz } from "../src/bandView.ts";

const picture = (points, more) => ({ state: "on", lowHz: 14_080_000, highHz: 14_130_000, centred: true, points, ...more });

test("a picture's points are read from its hex digits, never above the radio's scale", () => {
  assert.deepEqual([...sweepOf(picture("0050A0FF")).points], [0, 80, 160, 160]);
  for (const p of [null, picture("0050A0", { state: "starting" }), picture(""), picture("0050A0", { highHz: 14_080_000 })]) assert.equal(sweepOf(p), null);
});

test("a click puts the signal in the middle of the modem's audio, to 100 Hz", () => {
  assert.equal(dialFor(14_106_500), 14_105_000);
  assert.equal(dialFor(14_106_549), 14_105_000);
  assert.equal(dialFor(14_106_551), 14_105_100);
  const used = modemBand(dialFor(14_106_500), 2300);
  assert.equal((used.lowHz + used.highHz) / 2, 14_106_500);
  assert.equal(used.highHz - used.lowHz, 2300);
});

test("a frequency is found where it is drawn", () => {
  const r = { lowHz: 14_080_000, highHz: 14_130_000 };
  assert.equal(xOfHz(14_105_000, r, 1000), 500);
  for (const x of [0, 137, 1000]) assert.ok(Math.abs(xOfHz(hzOfX(x, r, 1000), r, 1000) - x) < 1e-6);
});

test("the picture has the canvas's width, and one strong point is seen at any width", () => {
  const s = { lowHz: 0, highHz: 474, points: new Uint8Array(475) };
  s.points[200] = 160;
  for (const w of [50, 475, 1400]) {
    const row = levels(s, s, w);
    assert.equal(row.length, w);
    assert.equal(Math.max(...row), 1, `${w} wide`);
    assert.ok(Math.abs(row.indexOf(1) - (200 / 474) * w) <= 1.5, `${w} wide`);
  }
});

test("after a retune an older row keeps its place, and is empty where nothing was heard", () => {
  const s = { lowHz: 0, highHz: 100, points: Uint8Array.from({ length: 101 }, (_, i) => (i === 80 ? 160 : 40)) };
  const row = levels(s, { lowHz: 50, highHz: 150 }, 100);
  assert.ok(Math.abs(row.indexOf(1) - 30) <= 1);
  assert.equal(row[10], 0.25);
  assert.ok(row.slice(52).every(Number.isNaN));
});

test("the width in use and the labels", () => {
  assert.equal(spanOf({ lowHz: 14_080_000, highHz: 14_130_000 }), 25_000);
  assert.equal(spanOf({ lowHz: 14_000_000, highHz: 14_350_000 }), null);
  assert.equal(spanOf(null), null);
  assert.deepEqual(mhzTicks({ lowHz: 14_080_000, highHz: 14_130_000 }), ["14.0800", "14.0925", "14.1050", "14.1175", "14.1300"]);
  assert.equal(mhzTicks({ lowHz: 14_102_500, highHz: 14_107_500 })[1], "14.10375");
});

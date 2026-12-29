// Unit tests for src/bandView.ts: the radio's own spectrum by frequency, and click to tune.
// Run from the repo root: node --test apps/desktop/scripts/bandView.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { CLEAR_MIN_MS, CLEAR_MS, clearSpots, dialFor, Heard, hzOfX, levels, mhzTicks, modemBand, placeIn, spanOf, sweepOf, xOfHz } from "../src/bandView.ts";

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

/** Noise as a radio shows it, with `signals` as [middle, strength, width] on top. */
let seed = 1;
const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const sweep = (signals, span = 25_000) => {
  const [lowHz, highHz] = [14_105_000 - span, 14_105_000 + span];
  return { lowHz, highHz, points: Uint8Array.from({ length: 475 }, (_, i) => {
    const hz = lowHz + (i / 474) * 2 * span;
    return 26 + random() * 14 + signals.reduce((sum, [at, high, wide]) => sum + (Math.abs(hz - at) <= wide / 2 ? high : 0), 0);
  }) };
};
const listen = (frames) => {
  const h = new Heard();
  frames.forEach((s, i) => h.add(s, i * 200));
  return h.peak();
};
const always = (signals, span) => listen(Array.from({ length: 50 }, () => sweep(signals, span)));

test("clear spots lie between the signals, away from them, and hold the modem", () => {
  const signals = [[14_093_000, 60, 300], [14_110_000, 30, 2300], [14_113_500, 60, 500]];
  const spots = clearSpots(always(signals), 2300);
  assert.equal(spots.length, 3);
  for (const r of spots) {
    assert.ok(r.highHz - r.lowHz >= 2300);
    for (const [at, , wide] of signals) assert.ok(r.highHz <= at - wide / 2 - 90 || r.lowHz >= at + wide / 2 + 90, `${at} is too near ${r.lowHz} to ${r.highHz}`);
  }
  // The gap between the last two is some 2 kHz: enough for 500 Hz only.
  assert.equal(clearSpots(always(signals), 500).length, 4);
});

test("a station heard once in the last ten seconds still counts, an older one does not", () => {
  const quiet = (n) => Array.from({ length: n }, () => sweep([]));
  const burst = sweep([[14_105_000, 60, 2300]]);
  assert.equal(clearSpots(listen([...quiet(40), burst, ...quiet(20)]), 2300).length, 2);
  assert.equal(clearSpots(listen([burst, ...quiet(CLEAR_MS / 200 + 1)]), 2300).length, 1);
});

test("nothing is marked too soon, after a retune, at a coarse width or in a full band", () => {
  const few = CLEAR_MIN_MS / 200;
  assert.equal(listen(Array.from({ length: few }, () => sweep([]))), null);
  const moved = sweep([]);
  assert.equal(listen([...Array.from({ length: 40 }, () => sweep([])), { ...moved, lowHz: moved.lowHz + 100, highHz: moved.highHz + 100 }]), null);
  assert.deepEqual(clearSpots(null, 2300), []);
  assert.equal(clearSpots(always([], 50_000), 2300).length, 1);
  assert.deepEqual(clearSpots(always([], 100_000), 2300), []);
  assert.deepEqual(clearSpots(always([[14_105_000, 80, 60_000]]), 2300), []);
});

test("a click in a clear spot keeps the whole signal inside it", () => {
  const spots = [{ lowHz: 1000, highHz: 5000 }];
  assert.equal(placeIn(1100, spots, 2000), 2000);
  assert.equal(placeIn(4900, spots, 2000), 4000);
  assert.equal(placeIn(3000, spots, 2000), 3000);
  assert.equal(placeIn(900, spots, 2000), 900);
});

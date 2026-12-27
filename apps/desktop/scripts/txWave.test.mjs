// Unit tests for src/txWave.ts: the picture behind the header while the radio
// transmits. Run from the repo root: node --test apps/desktop/scripts/txWave.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { carrier, fade, FALL_MS, nextLevel, opensOver, QUIET_MS, RISE_MS, SPACING, SPEED, waveRadii } from "../src/txWave.ts";

test("it comes up at key-up, and is gone a moment after key-down", () => {
  assert.equal(nextLevel(0, true, RISE_MS), 1);
  assert.equal(nextLevel(1, true, 50), 1);
  assert.equal(nextLevel(1, false, FALL_MS), 0);
  assert.equal(nextLevel(0, false, 50), 0);
  assert.ok(RISE_MS <= 150 && FALL_MS <= 250, "it follows the PTT, not a slow fade");
});

test("the waves start at the aerial, keep their distance and end at the edge", () => {
  assert.deepEqual(waveRadii(0, 1000), [0]);
  const all = waveRadii(60_000, 1000);
  assert.ok(all.length <= Math.ceil(1000 / SPACING) + 1, `${all.length} waves`);
  for (let i = 1; i < all.length; i++) assert.ok(Math.abs(all[i] - all[i - 1] - SPACING) < 1e-6);
  assert.ok(all.at(-1) <= 1000);
  // Nothing is ahead of the first wave.
  assert.ok(waveRadii(500, 1000).every((r) => r <= SPEED / 2));
  assert.equal(fade(0, 1000), 1);
  assert.equal(fade(1000, 1000), 0);
  assert.equal(fade(1200, 1000), 0);
});

test("the carrier stays inside the header", () => {
  for (let ms = 0; ms < 5000; ms += 33) for (let x = 0; x < 2000; x += 5) {
    const y = carrier(x, ms);
    assert.ok(y >= 0 && y <= 1, `${y} at ${x}, ${ms}`);
  }
});

test("the wide ring goes out once an over, not at every turn of a link", () => {
  assert.ok(opensOver(null, 0));
  assert.ok(!opensOver(1000, 1000 + 4000));
  assert.ok(opensOver(1000, 1001 + QUIET_MS));
});

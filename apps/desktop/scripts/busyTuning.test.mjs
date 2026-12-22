import test from "node:test";
import assert from "node:assert/strict";
import { DEFAULTS, RANGES, RELEASE_MIN, sameSettings, withField } from "../src/busyTuning.ts";

test("moving one level takes the other along, never closer than Mercury allows", () => {
  assert.deepEqual(withField(DEFAULTS, "thresholdDb", 7), { ...DEFAULTS, thresholdDb: 7, hysteresisDb: 1 });
  assert.deepEqual(withField(DEFAULTS, "hysteresisDb", 8), { ...DEFAULTS, thresholdDb: 14, hysteresisDb: 8 });
  for (let t = RANGES.thresholdDb.min; t <= RANGES.thresholdDb.max; t++) {
    for (let h = RANGES.hysteresisDb.min; h <= RANGES.hysteresisDb.max; h++) {
      for (const s of [withField(withField(DEFAULTS, "thresholdDb", t), "hysteresisDb", h), withField(withField(DEFAULTS, "hysteresisDb", h), "thresholdDb", t)]) {
        assert.ok(s.thresholdDb - s.hysteresisDb >= RELEASE_MIN && s.thresholdDb <= 40 && s.hysteresisDb >= 0, JSON.stringify(s));
      }
    }
  }
});

test("a value stays in its range, and the times leave the levels alone", () => {
  assert.equal(withField(DEFAULTS, "thresholdDb", 99).thresholdDb, 40);
  assert.equal(withField(DEFAULTS, "thresholdDb", 0).thresholdDb, 6);
  assert.deepEqual(withField(DEFAULTS, "hangMs", 99999), { ...DEFAULTS, hangMs: 10000 });
  assert.deepEqual(withField(DEFAULTS, "debounceMs", -5), { ...DEFAULTS, debounceMs: 0 });
});

test("sameSettings compares every field", () => {
  assert.ok(sameSettings(DEFAULTS, { ...DEFAULTS }));
  for (const f of Object.keys(RANGES)) assert.ok(!sameSettings(DEFAULTS, { ...DEFAULTS, [f]: 12 }), f);
});

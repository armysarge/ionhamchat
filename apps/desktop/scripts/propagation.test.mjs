// Unit tests for src/propagation.ts (the Propagation page's maths and rules).
// Run from the repo root: node --test apps/desktop/scripts/propagation.test.mjs
// Reference: Johannesburg mid-December sunrise is about 05:10 SAST and sunset about 18:55 SAST (UTC+2).
import assert from "node:assert/strict";
import { test } from "node:test";
import { locatorToLatLon } from "../src/map/maidenhead.ts";
import { BANDS, bandHourGrid, bandLevel, heardOverlay, pathBetween, sunElevation, sunTimes } from "../src/propagation.ts";

const minutes = (d) => d.getUTCHours() * 60 + d.getUTCMinutes();
// A mid-latitude path of about 6000 km: Johannesburg (KG33) to Cairo-ish (KM50).
const A = locatorToLatLon("KG33");
const LONG = locatorToLatLon("IO91");

test("sun_is_overhead_at_equinox_noon", () => {
  const e = sunElevation(0, 0, new Date("2026-03-20T12:07:00Z"));
  assert.ok(e > 87 && e <= 90, `elevation ${e}`);
});

test("johannesburg_sunrise_and_sunset_in_december", () => {
  const t = sunTimes(-26.2, 28.0, new Date("2026-12-15T00:00:00Z"));
  assert.equal(t.polar, null);
  assert.ok(minutes(t.sunriseUtc) >= 180 && minutes(t.sunriseUtc) <= 210, `sunrise ${t.sunriseUtc.toISOString()}`);
  assert.ok(minutes(t.sunsetUtc) >= 16 * 60 + 30 && minutes(t.sunsetUtc) <= 17 * 60 + 15, `sunset ${t.sunsetUtc.toISOString()}`);
});

test("polar_day_and_night", () => {
  const day = sunTimes(80, 0, new Date("2026-06-21T00:00:00Z"));
  assert.equal(day.polar, "day");
  assert.equal(day.sunriseUtc, null);
  assert.equal(day.sunsetUtc, null);
  const night = sunTimes(80, 0, new Date("2026-12-21T00:00:00Z"));
  assert.equal(night.polar, "night");
  assert.equal(night.sunriseUtc, null);
});

test("path_johannesburg_to_london", () => {
  const p = pathBetween(A, LONG);
  assert.ok(p.km > 9000 && p.km < 9200, `km ${p.km}`);
  assert.ok(p.bearing > 335 && p.bearing < 345, `bearing ${p.bearing}`);
});

test("path_crosses_the_antimeridian", () => {
  const p = pathBetween({ lat: -36, lon: 174 }, { lat: -36, lon: -176 });
  assert.ok(p.km < 1000, `km ${p.km}`);
  assert.ok(p.bearing > 90 && p.bearing < 100, `bearing ${p.bearing}`);
});

test("grid_has_one_row_per_band_and_24_columns", () => {
  const g = bandHourGrid(A, null, 12);
  assert.equal(g.length, BANDS.length);
  assert.deepEqual(BANDS.slice(0, 3), ["160m", "80m", "60m"]);
  for (const row of g) {
    assert.equal(row.length, 24);
    for (const v of row) assert.ok([0, 1, 2, 3].includes(v));
  }
});

test("ten_metres_is_closed_at_night_and_open_by_day_on_a_long_path", () => {
  const a = locatorToLatLon("KG33");
  const b = locatorToLatLon("KM72"); // about 6000 km north-east
  assert.equal(bandLevel("10m", 22, a, b, 12), 0);
  assert.ok(bandLevel("10m", 9, a, b, 12) >= 2);
});

test("eighty_metres_is_better_at_night_than_noon", () => {
  const a = locatorToLatLon("KG33");
  const b = locatorToLatLon("KG46");
  assert.ok(bandLevel("80m", 22, a, b, 6) > bandLevel("80m", 10, a, b, 6));
});

test("heard_overlay_keeps_only_last_24h_and_known_bands", () => {
  const now = new Date("2026-12-15T12:30:00Z");
  const set = heardOverlay(
    [
      { band: "40m", lastHeardUtc: "2026-12-15T11:30:00Z" },
      { band: null, lastHeardUtc: "2026-12-15T11:30:00Z" },
      { band: "20m", lastHeardUtc: null },
      { band: "20m", lastHeardUtc: "not a date" },
      { band: "20m", lastHeardUtc: "2026-12-14T11:00:00Z" }, // 25.5 h old
      { band: "99m", lastHeardUtc: "2026-12-15T11:30:00Z" },
    ],
    now,
  );
  assert.deepEqual([...set], ["40m|11"]);
});

test("invalid_dates_and_nan_never_throw", () => {
  assert.doesNotThrow(() => sunElevation(NaN, NaN, new Date("x")));
  assert.doesNotThrow(() => sunTimes(NaN, 0, new Date("x")));
  assert.doesNotThrow(() => bandHourGrid({ lat: NaN, lon: NaN }, null, 13));
  assert.doesNotThrow(() => heardOverlay([], new Date("x")));
});

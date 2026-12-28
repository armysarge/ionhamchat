// Unit tests for src/map/night.ts (day and night on the Map).
// Run from the repo root: node --test apps/desktop/scripts/night.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { NIGHT_STEPS, nightPath } from "../src/map/night.ts";
import { sunElevation, sunOverhead } from "../src/propagation.ts";

/** The filled stretches of the path along a latitude, as SVG fills it (nonzero): whether a longitude is covered. */
function filled(shapes, lat) {
  const y = (90 - lat) * 10;
  const crossings = [];
  for (const pts of shapes) {
    let [x1, y1] = pts[pts.length - 1];
    for (const [x2, y2] of pts) {
      if (y1 <= y !== y2 <= y) crossings.push([x1 + ((y - y1) / (y2 - y1)) * (x2 - x1), y2 > y1 ? 1 : -1]);
      x1 = x2;
      y1 = y2;
    }
  }
  return (lon) => crossings.reduce((n, [x, turn]) => (x > (lon + 180) * 10 ? n + turn : n), 0) !== 0;
}
const shapesOf = (path) => path.split("M").slice(1).map((part) => part.replace("Z", "").split("L").map((p) => p.split(" ").map(Number)));

test("the_sun_is_overhead_where_it_is_highest", () => {
  for (const when of ["2026-03-20T12:00:00Z", "2026-06-21T00:00:00Z", "2026-12-28T15:20:30Z", "2026-11-03T23:59:00Z"]) {
    const date = new Date(when);
    const p = sunOverhead(date);
    assert.ok(p.lon >= -180 && p.lon < 180, `${when}: ${p.lon}`);
    assert.ok(sunElevation(p.lat, p.lon, date) > 89.9, `${when}: ${sunElevation(p.lat, p.lon, date)}`);
  }
});

test("the_shade_covers_exactly_where_the_sun_is_that_low", () => {
  // Solstices, equinoxes (night holds no pole, or only just) and every part of the day.
  for (const day of ["2026-01-05", "2026-03-20", "2026-03-21", "2026-06-21", "2026-09-22", "2026-09-23", "2026-12-21"]) {
    for (let hour = 0; hour < 24; hour += 3) {
      const date = new Date(`${day}T${String(hour).padStart(2, "0")}:10:00Z`);
      for (const step of NIGHT_STEPS) {
        const path = nightPath(sunOverhead(date), step);
        assert.ok(!path.includes("NaN"));
        const shapes = shapesOf(path);
        for (let lat = -87; lat <= 87; lat += 6) {
          const covers = filled(shapes, lat);
          for (let lon = -177; lon <= 177; lon += 6) {
            const sun = sunElevation(lat, lon, date);
            if (Math.abs(sun - step) < 0.2) continue; // on the edge itself
            assert.equal(covers(lon), sun < step, `${date.toISOString()} ${step} at ${lat}, ${lon}: sun ${sun}`);
          }
        }
      }
    }
  }
});

test("a_sun_on_the_equator_or_at_the_date_line_is_drawn_too", () => {
  for (const lat of [0, 0.833, -0.833, 23.4, -23.4]) {
    for (const lon of [-180, 0, 179.9]) assert.match(nightPath({ lat, lon }, -0.833), /^M[-\d. LMZ]+Z$/);
  }
});

// Day and night on the map: where the sun is lower than a given height, as an
// SVG path in the outline's units (map/world.ts: 0.1 degree, x from 180° W, y
// from the North Pole). Pure, so node tests it (scripts/night.test.mjs).
//
// Everywhere the sun is lower than -h degrees is a circle on the globe, centred
// opposite the sun, with a radius of 90 - h degrees.

import type { LatLon } from "./maidenhead.ts";

/** The sun's heights (degrees) where the map gets darker: sunset, then the ends of civil, nautical and astronomical twilight. */
export const NIGHT_STEPS = [-0.833, -6, -12, -18] as const;

const RAD = Math.PI / 180;
const U = 10; // units per degree
/** Points along the edge: one each half degree, so it stays smooth when zoomed in. */
const POINTS = 720;

/** The path of the area where the sun, overhead at `sun`, is below `elevation` degrees (0 to -90). */
export function nightPath(sun: LatLon, elevation: number): string {
  const lat0 = -sun.lat * RAD; // the point opposite the sun
  const lon0 = sun.lon + 180;
  const r = (90 + elevation) * RAD;

  // The edge, with longitudes that run on past 180° instead of jumping back.
  const edge: LatLon[] = [];
  for (let i = 0; i <= POINTS; i++) {
    const b = (2 * Math.PI * i) / POINTS;
    const sinLat = Math.sin(lat0) * Math.cos(r) + Math.cos(lat0) * Math.sin(r) * Math.cos(b);
    const lat = Math.asin(Math.min(1, Math.max(-1, sinLat)));
    let lon = lon0 + Math.atan2(Math.sin(b) * Math.sin(r) * Math.cos(lat0), Math.cos(r) - Math.sin(lat0) * sinLat) / RAD;
    const before = i ? edge[i - 1].lon : lon;
    lon -= 360 * Math.round((lon - before) / 360);
    edge.push({ lat: lat / RAD, lon });
  }

  const xy = (p: LatLon, shift: number) => `${((p.lon + shift + 180) * U).toFixed(1)} ${((90 - p.lat) * U).toFixed(1)}`;
  // Three turns of the globe side by side always cover the map, wherever the edge began.
  const start = edge[0].lon;
  const turns = [-360, 0, 360].map((t) => t - 360 * Math.round(start / 360));
  const round = edge[POINTS].lon - start; // ±360 when the edge goes round a pole, else 0
  if (Math.abs(round) < 180) return turns.map((t) => `M${edge.map((p) => xy(p, t)).join("L")}Z`).join("");

  // Night holds a pole: one line across the map, closed along that pole.
  if (round < 0) edge.reverse();
  const line = turns.flatMap((t) => edge.map((p) => xy(p, t)));
  const pole = sun.lat < 0 ? 0 : 180 * U;
  const x = (s: string) => s.split(" ")[0];
  return `M${line.join("L")}L${x(line[line.length - 1])} ${pole}L${x(line[0])} ${pole}Z`;
}

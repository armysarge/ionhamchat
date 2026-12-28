// The Propagation page's maths and rules (views/Propagation.vue). Pure, so
// node tests it (scripts/propagation.test.mjs). Nothing here uses the network:
// the sun's position comes from the date, the band estimate from a small table
// of rules of thumb, and the "heard" overlay from the heard list. It is an
// ESTIMATE, a mid-solar-cycle rule of thumb, never a forecast.

import { locatorToLatLon, validLocator, type LatLon } from "./map/maidenhead.ts";

/** The amateur bands, lowest first: the names ADIF and `HeardStation.band` use (crates/mc-core/src/band.rs). */
export const BANDS: readonly string[] = ["160m", "80m", "60m", "40m", "30m", "20m", "17m", "15m", "12m", "10m", "6m"];

/** How likely a band is open: none, poor, fair, good. */
export type Level = 0 | 1 | 2 | 3;

const RAD = Math.PI / 180;
const EARTH_KM = 6371;
const DAY_MS = 86_400_000;

// ---- the sun (NOAA's general solar-position approximation)

/** The fraction of the year as an angle, in radians. */
function yearAngle(date: Date): number {
  const start = Date.UTC(date.getUTCFullYear(), 0, 1);
  const dayOfYear = (date.getTime() - start) / DAY_MS; // 0 at 1 Jan 00:00 UTC
  return (2 * Math.PI * dayOfYear) / 365;
}

/** The sun's declination in degrees. */
export function sunDeclination(date: Date): number {
  const g = yearAngle(date);
  const d =
    0.006918 - 0.399912 * Math.cos(g) + 0.070257 * Math.sin(g) - 0.006758 * Math.cos(2 * g) +
    0.000907 * Math.sin(2 * g) - 0.002697 * Math.cos(3 * g) + 0.00148 * Math.sin(3 * g);
  return d / RAD;
}

/** The equation of time, in minutes. */
function equationOfTime(date: Date): number {
  const g = yearAngle(date);
  return 229.18 * (0.000075 + 0.001868 * Math.cos(g) - 0.032077 * Math.sin(g) - 0.014615 * Math.cos(2 * g) - 0.040849 * Math.sin(2 * g));
}

/** The sun's height above the horizon in degrees, negative below it; NaN when the input is not a place and a time. */
export function sunElevation(lat: number, lon: number, date: Date): number {
  const decl = sunDeclination(date) * RAD;
  const utcMinutes = date.getUTCHours() * 60 + date.getUTCMinutes() + date.getUTCSeconds() / 60;
  const solarMinutes = utcMinutes + equationOfTime(date) + 4 * lon;
  const hourAngle = (solarMinutes / 4 - 180) * RAD;
  const cosZenith = Math.sin(lat * RAD) * Math.sin(decl) + Math.cos(lat * RAD) * Math.cos(decl) * Math.cos(hourAngle);
  return 90 - Math.acos(Math.min(1, Math.max(-1, cosZenith))) / RAD;
}

/** The place where the sun is straight overhead. */
export function sunOverhead(date: Date): LatLon {
  const utcMinutes = (((date.getTime() % DAY_MS) + DAY_MS) % DAY_MS) / 60_000;
  const lon = (720 - utcMinutes - equationOfTime(date)) / 4;
  return { lat: sunDeclination(date), lon: ((((lon + 180) % 360) + 360) % 360) - 180 };
}

export interface SunTimes {
  sunriseUtc: Date | null;
  sunsetUtc: Date | null;
  /** `day` when the sun stays up all day, `night` when it stays down, else null. */
  polar: "day" | "night" | null;
}

/**
 * Sunrise and sunset at a place for the date's UTC day. Only the UTC time of
 * day is meaningful: where the sun rises or sets on the neighbouring UTC day
 * (far east or west), the Date still carries the asked day's date.
 */
export function sunTimes(lat: number, lon: number, date: Date): SunTimes {
  const none: SunTimes = { sunriseUtc: null, sunsetUtc: null, polar: null };
  if (!Number.isFinite(lat) || !Number.isFinite(lon) || !Number.isFinite(date.getTime())) return none;
  const midnight = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate());
  const noon = new Date(midnight + DAY_MS / 2);
  const decl = sunDeclination(noon) * RAD;
  const arg = Math.cos(90.833 * RAD) / (Math.cos(lat * RAD) * Math.cos(decl)) - Math.tan(lat * RAD) * Math.tan(decl);
  if (arg > 1) return { sunriseUtc: null, sunsetUtc: null, polar: "night" };
  if (arg < -1) return { sunriseUtc: null, sunsetUtc: null, polar: "day" };
  const ha = Math.acos(arg) / RAD;
  const eqt = equationOfTime(noon);
  const at = (minutes: number) => new Date(midnight + (((minutes % 1440) + 1440) % 1440) * 60_000);
  return { sunriseUtc: at(720 - 4 * (lon + ha) - eqt), sunsetUtc: at(720 - 4 * (lon - ha) - eqt), polar: null };
}

// ---- the path

/** Great-circle distance in km and the initial bearing in degrees (0 to 360) from `a` to `b`. */
export function pathBetween(a: LatLon, b: LatLon): { km: number; bearing: number } {
  const p1 = a.lat * RAD, p2 = b.lat * RAD;
  const dl = (b.lon - a.lon) * RAD;
  const h = Math.sin((p2 - p1) / 2) ** 2 + Math.cos(p1) * Math.cos(p2) * Math.sin(dl / 2) ** 2;
  const km = 2 * EARTH_KM * Math.asin(Math.min(1, Math.sqrt(h)));
  const y = Math.sin(dl) * Math.cos(p2);
  const x = Math.cos(p1) * Math.sin(p2) - Math.sin(p1) * Math.cos(p2) * Math.cos(dl);
  return { km, bearing: ((Math.atan2(y, x) / RAD) + 360) % 360 };
}

/**
 * The place a path goes to: a grid square typed in when it is valid, else the
 * picked station's grid, else none. A half-typed grid therefore never hides
 * the picked station.
 */
export function pickTarget(typed: string, pickedGrid: string | null): LatLon | null {
  const text = typed.trim();
  if (validLocator(text)) return locatorToLatLon(text);
  return pickedGrid ? locatorToLatLon(pickedGrid) : null;
}

/** The point halfway along the great circle from `a` to `b`. */
function midpoint(a: LatLon, b: LatLon): LatLon {
  const p1 = a.lat * RAD, p2 = b.lat * RAD, l1 = a.lon * RAD, dl = (b.lon - a.lon) * RAD;
  const bx = Math.cos(p2) * Math.cos(dl), by = Math.cos(p2) * Math.sin(dl);
  const lat = Math.atan2(Math.sin(p1) + Math.sin(p2), Math.hypot(Math.cos(p1) + bx, by));
  const lon = l1 + Math.atan2(by, Math.cos(p1) + bx);
  return { lat: lat / RAD, lon: ((lon / RAD + 540) % 360) - 180 };
}

// ---- the band estimate

/** With no target, the estimate is for a regional path of about this length from the station. */
const REGIONAL_KM = 2000;

/** The shortest path (km) a band can work: below it the signal skips over. 0 means no skip zone. */
const SKIP_KM: Record<string, number> = { "17m": 800, "15m": 1000, "12m": 1200, "10m": 1500 };
/** Average sun heights (degrees) at the path's control points for poor, fair, good. */
const HIGH_BAND_SUN: Record<string, [number, number, number]> = {
  "17m": [0, 10, 25], "15m": [5, 15, 30], "12m": [10, 25, 40], "10m": [15, 30, 45],
};
/** Beyond this distance (km) a low band is held to the level on the right. */
const LOW_BAND_CAP: Record<string, [number, Level]> = { "160m": [4000, 1], "80m": [10000, 2], "60m": [12000, 2] };

/** How likely `band` is open at an hour (0 to 23, UTC) of a month (1 to 12). `b` null means a regional path from `a`. */
export function bandLevel(band: string, hourUtc: number, a: LatLon, b: LatLon | null, month: number): Level {
  if (!BANDS.includes(band)) return 0;
  const when = new Date(Date.UTC(2026, month - 1, 15, hourUtc, 30));
  const points = b ? [a, midpoint(a, b), b] : [a];
  const km = b ? pathBetween(a, b).km : REGIONAL_KM;
  const sun = points.map((p) => sunElevation(p.lat, p.lon, when));
  if (!Number.isFinite(km) || sun.some((s) => !Number.isFinite(s))) return 0;
  const avg = sun.reduce((s, v) => s + v, 0) / sun.length;
  const hi = Math.max(...sun), lo = Math.min(...sun);

  const high = HIGH_BAND_SUN[band];
  if (high) {
    if (km < (SKIP_KM[band] ?? 0)) return 0;
    return high.filter((t) => avg > t).length as Level;
  }
  if (band === "6m") {
    // Mostly closed; a short sporadic-E path in the high-sun seasons is the one chance.
    const season = month >= 5 && month <= 8 || month === 12 || month === 1;
    return season && km >= 1000 && km <= 2500 && avg > 50 ? 1 : 0;
  }
  if (band === "40m") {
    if (avg < 6) return 3;
    return km < 2000 ? 2 : 1;
  }
  if (band === "30m") return avg > -6 && avg < 6 ? 3 : 2;
  if (band === "20m") {
    if (avg > 10) return km >= 500 ? 3 : 2;
    if (avg > -6) return 2;
    return km > 5000 ? 1 : 0;
  }
  // 160m, 80m, 60m: the day's absorption closes them; darkness opens them.
  const [capKm, cap] = LOW_BAND_CAP[band];
  let level: Level;
  if (hi < -6) level = 3;
  else if (hi < 6) level = 2;
  else if (lo < -6) level = 1;
  else level = band !== "160m" && km <= 1000 ? 1 : 0;
  return km > capKm && level > cap ? cap : level;
}

/** The estimate for every band (rows, in `BANDS` order) and every UTC hour (24 columns). */
export function bandHourGrid(a: LatLon, b: LatLon | null, month: number): Level[][] {
  return BANDS.map((band) => Array.from({ length: 24 }, (_, hour) => bandLevel(band, hour, a, b, month)));
}

// ---- what the station really heard

/**
 * The `"<band>|<hour UTC>"` cells where a station was heard in the 24 hours
 * before `now`, from rows that carry a band and a time. Fed the heard LIST
 * (one row per callsign, its latest) it marks only each station's latest cell,
 * so the page feeds it the full history (`historyCells`) and keeps the list as
 * the fallback. Rows with no known band or time are ignored.
 */
export function heardOverlay(heard: { band: string | null; lastHeardUtc: string | null }[], now: Date): Set<string> {
  const out = new Set<string>();
  const nowMs = now.getTime();
  if (!Number.isFinite(nowMs)) return out;
  for (const h of heard) {
    if (!h.band || !BANDS.includes(h.band) || !h.lastHeardUtc) continue;
    const t = Date.parse(h.lastHeardUtc);
    if (!Number.isFinite(t) || nowMs - t > DAY_MS || nowMs - t < -60_000) continue;
    out.add(`${h.band}|${new Date(t).getUTCHours()}`);
  }
  return out;
}

/** The same cells from the full observation history (every time a station was heard, with its band). */
export function historyCells(obs: { band: string | null; observedUtc: string }[], now: Date): Set<string> {
  return heardOverlay(obs.map((o) => ({ band: o.band, lastHeardUtc: o.observedUtc })), now);
}

// ---- where PSK Reporter says a station was received

/** The `"<band>|<hour UTC>"` cells where a station's signal was reported in the 24 hours before `now`. Reports with no known band or time are ignored. */
export function spotCells(spots: { band: string | null; flowStartUtc: string }[], now: Date): Set<string> {
  const out = new Set<string>();
  const nowMs = now.getTime();
  if (!Number.isFinite(nowMs)) return out;
  for (const s of spots) {
    if (!s.band || !BANDS.includes(s.band)) continue;
    const t = Date.parse(s.flowStartUtc);
    if (!Number.isFinite(t) || nowMs - t > DAY_MS || nowMs - t < -60_000) continue;
    out.add(`${s.band}|${new Date(t).getUTCHours()}`);
  }
  return out;
}

/** How many reports each band has, in band order (bands with none are left out). */
export function bandCounts(spots: { band: string | null }[]): { band: string; n: number }[] {
  return BANDS.map((band) => ({ band, n: spots.filter((s) => s.band === band).length })).filter((c) => c.n > 0);
}

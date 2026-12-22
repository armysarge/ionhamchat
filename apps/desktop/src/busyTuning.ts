// Busy detector settings: the sliders' ranges, and the pair Mercury keeps
// 6 dB apart (BusySettings in the core checks the same).
import type { BusySettings } from "./bindings/BusySettings";

export type BusyField = keyof BusySettings;

/** Mercury takes a threshold from 3 dB, but none under 6 with any hysteresis. */
export const RANGES: Record<BusyField, { min: number; max: number; step: number }> = {
  thresholdDb: { min: 6, max: 40, step: 1 },
  hysteresisDb: { min: 0, max: 20, step: 1 },
  debounceMs: { min: 0, max: 5000, step: 100 },
  hangMs: { min: 0, max: 10000, step: 100 },
};

/** Mercury's own defaults. */
export const DEFAULTS: BusySettings = { thresholdDb: 10, hysteresisDb: 3, debounceMs: 300, hangMs: 1500 };

/** The least the threshold may be over the hysteresis, dB. */
export const RELEASE_MIN = 6;

/** `s` with one slider moved. The other of the threshold and hysteresis
 *  gives way, so the two are never closer than Mercury allows. */
export function withField(s: BusySettings, field: BusyField, value: number): BusySettings {
  const { min, max } = RANGES[field];
  const next = { ...s, [field]: Math.min(max, Math.max(min, Math.round(value))) };
  if (field === "thresholdDb") next.hysteresisDb = Math.min(next.hysteresisDb, next.thresholdDb - RELEASE_MIN);
  if (field === "hysteresisDb") next.thresholdDb = Math.max(next.thresholdDb, next.hysteresisDb + RELEASE_MIN);
  return next;
}

export function sameSettings(a: BusySettings, b: BusySettings): boolean {
  return (Object.keys(RANGES) as BusyField[]).every((f) => a[f] === b[f]);
}

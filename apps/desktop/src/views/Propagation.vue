<script setup lang="ts">
// Propagation: a rough, offline estimate of which bands are open at which
// hours from this station's grid square, with the sun's times, a path to a
// chosen station and an overlay of what this station really heard. All of it
// is calculated here (propagation.ts) and nothing is fetched. The band grid is
// an ESTIMATE from the time of day and season, never a forecast.
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { locatorToLatLon, validLocator } from "../map/maidenhead";
import { call, describeError } from "../api";
import type { HeardObservation } from "../bindings/HeardObservation";
import type { PskSpot } from "../bindings/PskSpot";
import { BANDS, bandCounts, bandHourGrid, heardOverlay, historyCells, pathBetween, pickTarget, spotCells, sunTimes, type Level } from "../propagation";
import { activeProfile, discovery, snapshot, stationGrid } from "../store";

const { t } = useI18n();

// The page's clock: the grid marks the current UTC hour, and the heard overlay looks 24 h back from it.
const now = ref(new Date());
let ticker: ReturnType<typeof setInterval> | undefined;
// Every time a station was heard in the last 24 hours, with its band. Read when the page opens and
// each minute; until it arrives (or if it fails) the heard list's latest-row-per-station is used.
const history = ref<HeardObservation[] | null>(null);
let asked = 0;
async function loadHistory() {
  const mine = ++asked;
  const to = new Date();
  const from = new Date(to.getTime() - 24 * 3600_000);
  try {
    const r = await call({ type: "heardObservations", fromUtc: from.toISOString(), toUtc: new Date(to.getTime() + 60_000).toISOString() });
    if (mine === asked && r.type === "heardObservations") history.value = r.observations;
  } catch {
    if (mine === asked) history.value = null;
  }
}
// Another station has heard others.
watch(
  () => activeProfile.value?.id,
  () => {
    history.value = null;
    void loadHistory();
  },
);
onMounted(() => {
  void loadHistory();
  ticker = setInterval(() => { now.value = new Date(); void loadHistory(); }, 30_000);
});
onUnmounted(() => { if (ticker) clearInterval(ticker); });

const profileGrid = computed(() => stationGrid.value ?? "");
const me = computed(() => (profileGrid.value ? locatorToLatLon(profileGrid.value) : null));

// ---- the target: a heard station with a grid, or a valid grid typed in (a valid typed grid wins)
const picked = ref("");
const typed = ref("");
const heardWithGrid = computed(() => discovery.heard.filter((h) => h.grid && locatorToLatLon(h.grid)));
const typedText = computed(() => typed.value.trim());
const gridInvalid = computed(() => typedText.value !== "" && !validLocator(typedText.value));
const target = computed(() => pickTarget(typed.value, heardWithGrid.value.find((s) => s.callsign === picked.value)?.grid ?? null));
const path = computed(() => (me.value && target.value ? pathBetween(me.value, target.value) : null));

// ---- PSK Reporter: where the picked station was received (user-triggered, off by default in Settings)
const lookupOn = computed(() => snapshot.value?.psk.lookupOn ?? false);
const spots = ref<PskSpot[]>([]);
const spotsFor = ref("");
const spotsAge = ref(0);
const spotsBusy = ref(false);
const spotsError = ref("");
// A new pick clears the last result: its reports belong to the station that was looked up.
watch(picked, () => { spots.value = []; spotsFor.value = ""; spotsError.value = ""; });
async function lookup() {
  const callsign = picked.value;
  if (!callsign || spotsBusy.value) return;
  spotsBusy.value = true;
  spotsError.value = "";
  try {
    const r = await call({ type: "pskSpots", callsign });
    if (r.type === "pskSpots" && picked.value === callsign) {
      spots.value = r.spots;
      spotsFor.value = callsign;
      spotsAge.value = Math.floor(r.age_secs / 60);
    }
  } catch (err) {
    spotsError.value = describeError(err);
  } finally {
    spotsBusy.value = false;
  }
}
/** `MM-DD HH:MM` of a report's UTC start. */
const spotTime = (utc: string) => utc.slice(5, 16).replace("T", " ");
const spotList = computed(() => [...spots.value].sort((a, b) => b.flowStartUtc.localeCompare(a.flowStartUtc)).slice(0, 50));
const spotBands = computed(() => bandCounts(spots.value));
const spotMarks = computed(() => spotCells(spots.value, now.value));

// ---- the sun at this station
const sun = computed(() => (me.value ? sunTimes(me.value.lat, me.value.lon, now.value) : null));
const hhmm = (d: Date | null) => (d ? `${String(d.getUTCHours()).padStart(2, "0")}:${String(d.getUTCMinutes()).padStart(2, "0")}` : "");

// ---- the band-by-hour estimate and what was really heard
const grid = computed(() => (me.value ? bandHourGrid(me.value, target.value, now.value.getUTCMonth() + 1) : []));
const heard = computed(() => (history.value ? historyCells(history.value, now.value) : heardOverlay(discovery.heard, now.value)));
const hours = Array.from({ length: 24 }, (_, h) => h);
const nowHour = computed(() => now.value.getUTCHours());
// A shape as well as a colour, so the level does not rely on colour alone.
const GLYPH = ["", "○", "◐", "●"] as const;
const levelWords = computed(() => [t("propagation.level.none"), t("propagation.level.poor"), t("propagation.level.fair"), t("propagation.level.good")]);
const levelWord = (l: Level) => levelWords.value[l] ?? "";
const cellWords = (band: string, hour: number, l: Level) => {
  const key = `${band}|${hour}`;
  const words = t(heard.value.has(key) ? "propagation.cellHeard" : "propagation.cell", { band, hour: String(hour).padStart(2, "0"), level: levelWord(l) });
  return spotMarks.value.has(key) ? `${words}. ${t("propagation.cellSpot", { band, hour: String(hour).padStart(2, "0"), level: levelWord(l) })}` : words;
};
</script>

<template>
  <section data-help="propagation" class="prop-page">
    <header class="bar">
      <h1>{{ t("propagation.title") }}</h1>
    </header>
    <div class="body">
      <p class="note">{{ t("propagation.estimateNote") }}</p>
      <p v-if="!me" class="prompt" role="status">{{ profileGrid ? t("propagation.gridBad") : t("propagation.setGrid") }}</p>
      <template v-else>
        <div class="panels">
          <section class="panel" aria-labelledby="prop-sun">
            <h2 id="prop-sun">{{ t("propagation.sun") }}</h2>
            <p v-if="sun?.polar === 'day'">{{ t("propagation.sunUp") }}</p>
            <p v-else-if="sun?.polar === 'night'">{{ t("propagation.sunDown") }}</p>
            <dl v-else-if="sun" class="facts">
              <dt>{{ t("propagation.sunrise") }}</dt>
              <dd class="mono">{{ t("propagation.time", { time: hhmm(sun.sunriseUtc) }) }}</dd>
              <dt>{{ t("propagation.sunset") }}</dt>
              <dd class="mono">{{ t("propagation.time", { time: hhmm(sun.sunsetUtc) }) }}</dd>
            </dl>
          </section>

          <section class="panel" aria-labelledby="prop-path">
            <h2 id="prop-path">{{ t("propagation.path") }}</h2>
            <label class="field">
              {{ t("propagation.target") }}
              <select v-model="picked" :disabled="typedText !== '' && !gridInvalid">
                <option value="">{{ t("propagation.targetNone") }}</option>
                <option v-for="h in heardWithGrid" :key="h.callsign" :value="h.callsign">{{ h.callsign }} ({{ h.grid }})</option>
              </select>
            </label>
            <label class="field">
              {{ t("propagation.targetGrid") }}
              <input v-model="typed" type="text" class="mono" maxlength="8" autocomplete="off" spellcheck="false" :aria-invalid="gridInvalid" />
            </label>
            <p v-if="gridInvalid" class="err" role="alert">{{ t("propagation.gridInvalid") }}</p>
            <div data-help="psk" class="lookup">
              <button type="button" :disabled="!picked || !lookupOn || spotsBusy" @click="lookup">
                {{ spotsBusy ? t("propagation.lookupBusy") : t("propagation.lookup") }}
              </button>
              <p v-if="!lookupOn" class="small muted">{{ t("propagation.lookupOffHint") }}</p>
              <p v-else-if="!picked" class="small muted">{{ t("propagation.lookupNeedStation") }}</p>
            </div>
            <p v-if="spotsError" class="err" role="alert">{{ spotsError }}</p>
            <dl v-if="path" class="facts">
              <dt>{{ t("propagation.distance") }}</dt>
              <dd class="mono">{{ t("propagation.km", { n: Math.round(path.km) }) }}</dd>
              <dt>{{ t("propagation.bearing") }}</dt>
              <dd class="mono">{{ t("propagation.degrees", { n: Math.round(path.bearing) }) }}</dd>
            </dl>
          </section>
        </div>

        <section v-if="spotsFor" class="panel spots" aria-labelledby="prop-spots">
          <h2 id="prop-spots">{{ t("propagation.spotsTitle", { callsign: spotsFor }) }}</h2>
          <p class="small muted">{{ spotsAge > 0 ? t("propagation.spotsAge", { n: spotsAge }) : t("propagation.spotsFresh") }}</p>
          <p v-if="!spots.length">{{ t("propagation.spotsNone", { callsign: spotsFor }) }}</p>
          <template v-else>
            <ul class="chips">
              <li v-for="c in spotBands" :key="c.band" class="mono">{{ t("propagation.spotBand", { band: c.band, n: c.n }) }}</li>
            </ul>
            <div class="table-wrap">
              <table class="spot-table">
                <thead>
                  <tr>
                    <th scope="col">{{ t("propagation.colReceiver") }}</th>
                    <th scope="col">{{ t("propagation.colGrid") }}</th>
                    <th scope="col">{{ t("propagation.colBand") }}</th>
                    <th scope="col">{{ t("propagation.colTime") }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(s, i) in spotList" :key="i">
                    <td class="mono">{{ s.receiverCallsign }}</td>
                    <td class="mono">{{ s.receiverLocator ?? "" }}</td>
                    <td class="mono">{{ s.band ?? "" }}</td>
                    <td class="mono">{{ spotTime(s.flowStartUtc) }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </template>
        </section>

        <h2 id="prop-table-title" class="table-title">{{ t("propagation.bandTable") }}</h2>
        <p id="prop-hour-note" class="sr-only">{{ t("propagation.hour") }}</p>
        <div class="table-wrap">
          <table class="grid" aria-labelledby="prop-table-title" aria-describedby="prop-hour-note">
            <thead>
              <tr>
                <th scope="col">{{ t("propagation.band") }}</th>
                <th v-for="h in hours" :key="h" scope="col" :class="{ now: h === nowHour }" :aria-current="h === nowHour ? 'time' : undefined">
                  <span v-if="h === nowHour" class="nowtag">{{ t("propagation.now") }}</span>
                  <span class="mono">{{ String(h).padStart(2, "0") }}</span>
                </th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="(band, r) in BANDS" :key="band">
                <th scope="row" class="mono">{{ band }}</th>
                <td
                  v-for="h in hours"
                  :key="h"
                  :class="[`lvl-${grid[r]![h]}`, { heard: heard.has(`${band}|${h}`), spot: spotMarks.has(`${band}|${h}`), now: h === nowHour }]"
                >
                  <span aria-hidden="true">{{ GLYPH[grid[r]![h]!] }}</span>
                  <span class="sr-only">{{ cellWords(band, h, grid[r]![h]!) }}</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <ul class="legend">
          <li v-for="(w, i) in levelWords" :key="i"><span :class="['swatch', `lvl-${i}`]" aria-hidden="true">{{ GLYPH[i] }}</span> {{ w }}</li>
          <li><span class="swatch heard" aria-hidden="true"></span> {{ t("propagation.heardKey") }}</li>
          <li v-if="spotsFor"><span class="swatch spot" aria-hidden="true"></span> {{ t("propagation.spotsKey") }}</li>
        </ul>
      </template>
    </div>
  </section>
</template>

<style scoped>
.prop-page { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.bar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: calc(var(--space) * 1.5) calc(var(--space) * 2); border-bottom: 1px solid var(--border); background: var(--surface); }
.bar h1 { font-size: calc(18px * var(--font-scale)); margin: 0; margin-right: var(--space); }
.body { flex: 1; min-height: 0; overflow: auto; padding: calc(var(--space) * 2); }
.note { color: var(--text-2); margin: 0 0 var(--space); }
.prompt { padding: calc(var(--space) * 1.5); border: 1px solid var(--border); background: var(--raised); border-radius: var(--radius); }
.panels { display: flex; flex-wrap: wrap; gap: calc(var(--space) * 2); margin-bottom: calc(var(--space) * 2); }
.panel { flex: 1 1 260px; border: 1px solid var(--border); background: var(--surface); border-radius: var(--radius); padding: calc(var(--space) * 1.5); }
.panel h2, .table-title { font-size: calc(14px * var(--font-scale)); margin: 0 0 var(--space); }
.field { display: flex; flex-direction: column; gap: 4px; margin-bottom: var(--space); font-size: calc(13px * var(--font-scale)); }
.facts { display: grid; grid-template-columns: auto 1fr; gap: 4px calc(var(--space) * 2); margin: 0; }
.facts dt { color: var(--text-2); }
.facts dd { margin: 0; }
.err { color: var(--danger); margin: 0 0 var(--space); }
.table-wrap { overflow-x: auto; border: 1px solid var(--border); border-radius: var(--radius); }
.grid { border-collapse: collapse; width: 100%; min-width: 640px; font-size: calc(12px * var(--font-scale)); }
.grid th, .grid td { border: 1px solid var(--border); text-align: center; padding: 2px 0; min-width: 22px; height: 24px; }
.grid thead th { background: var(--surface); font-weight: normal; vertical-align: bottom; }
.grid tbody th { background: var(--surface); padding: 2px calc(var(--space) * 1.5); text-align: left; }
.grid th.now { border-bottom: 3px solid var(--accent); }
.nowtag { display: block; font-size: calc(10px * var(--font-scale)); color: var(--text-2); }
.lvl-0 { background: var(--canvas); }
.lvl-1 { background: color-mix(in srgb, var(--warning) 35%, var(--surface)); }
.lvl-2 { background: color-mix(in srgb, var(--accent) 35%, var(--surface)); }
.lvl-3 { background: color-mix(in srgb, var(--success) 55%, var(--surface)); }
td.now { box-shadow: inset 2px 0 0 var(--accent), inset -2px 0 0 var(--accent); }
td.heard { outline: 2px solid var(--text); outline-offset: -3px; }
td.spot { outline: 2px dashed var(--accent-text); outline-offset: -6px; }
td.heard.spot { outline-offset: -3px; box-shadow: inset 0 0 0 4px var(--surface), inset 0 0 0 6px var(--accent-text); }
.legend { display: flex; flex-wrap: wrap; gap: var(--space) calc(var(--space) * 2); list-style: none; padding: 0; margin: var(--space) 0 0; font-size: calc(12px * var(--font-scale)); }
.swatch { display: inline-block; width: 22px; height: 18px; line-height: 18px; text-align: center; border: 1px solid var(--border); vertical-align: middle; }
.swatch.spot { outline: 2px dashed var(--accent-text); outline-offset: -4px; background: var(--canvas); }
.lookup { margin-bottom: var(--space); }
.spots { margin-bottom: calc(var(--space) * 2); }
.chips { display: flex; flex-wrap: wrap; gap: var(--space); list-style: none; padding: 0; margin: 0 0 var(--space); }
.chips li { border: 1px solid var(--border); border-radius: var(--radius); padding: 2px calc(var(--space) * 1.5); }
.spot-table { border-collapse: collapse; width: 100%; font-size: calc(12px * var(--font-scale)); }
.spot-table th, .spot-table td { border-bottom: 1px solid var(--border); padding: 3px calc(var(--space) * 1.5); text-align: left; }
.swatch.heard { outline: 2px solid var(--text); outline-offset: -3px; background: var(--canvas); }
</style>

<script setup lang="ts">
// The Map: the stations heard and contacted, as pins with their callsigns, on
// a world outline drawn in the theme's colours, with the Maidenhead grid. A
// pin sits at the centre of the locator the station gave (a GPS position will
// replace it when stations can share one). The outline is bundled, so nothing
// is fetched: the map works with no internet. The date picker starts on today
// (UTC); the range reaches back from that day. The night side is shaded for the
// present moment, whatever day the pins are from.
import { computed, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError } from "../api";
import Switch from "../components/Switch.vue";
import type { MapStation } from "../bindings/MapStation";
import { gridLabels, gridLines, locatorToLatLon } from "../map/maidenhead";
import { NIGHT_STEPS, nightPath } from "../map/night";
import { WORLD_HEIGHT, WORLD_PATH, WORLD_WIDTH } from "../map/world";
import { sunOverhead } from "../propagation";
import { activeProfile, app, openPeer, stationGrid } from "../store";
import { activeTheme } from "../themes/state";

const { t } = useI18n();
const U = 10; // units per degree (the outline's)
const px = (lon: number) => (lon + 180) * U;
const py = (lat: number) => (90 - lat) * U;

// ---- what to show
const today = () => new Date().toISOString().slice(0, 10);
const day = ref(today());
const RANGES = [1, 7, 30] as const;
const range = ref<(typeof RANGES)[number]>(1);
const stations = ref<MapStation[]>([]);
const error = ref("");

/** The window: `range` days ending with the end of `day` (UTC). */
function window_(): { from: string; to: string } {
  const end = new Date(`${day.value}T00:00:00.000Z`);
  end.setUTCDate(end.getUTCDate() + 1);
  const from = new Date(end);
  from.setUTCDate(from.getUTCDate() - range.value);
  return { from: from.toISOString(), to: end.toISOString() };
}
/** Only the last request's answer shows: the day, or the station, may change meanwhile. */
let asked = 0;
async function load() {
  const mine = ++asked;
  error.value = "";
  try {
    // An emptied date box makes no window: say so, and show no old pins.
    if (!/^\d{4}-\d{2}-\d{2}$/.test(day.value)) {
      stations.value = [];
      error.value = t("map.dayInvalid");
      return;
    }
    const { from, to } = window_();
    const r = await call({ type: "mapStations", fromUtc: from, toUtc: to });
    if (mine === asked && r.type === "mapStations") stations.value = r.stations;
  } catch (e) {
    if (mine === asked) error.value = describeError(e);
  }
}
/** A map left open on today stays on today after 00:00 UTC. */
let lastToday = day.value;
function tick() {
  now.value = new Date();
  const was = lastToday;
  lastToday = today();
  if (day.value === was && lastToday !== was) day.value = lastToday; // the watch below loads it
  else void load();
}
let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  void load();
  timer = setInterval(tick, 60_000);
});
onUnmounted(() => clearInterval(timer));
watch([day, range], load);
// Another station's pins are its own.
watch(
  () => activeProfile.value?.id,
  () => {
    stations.value = [];
    picked.value = null;
    void load();
  },
);

// ---- day and night, now: on unless switched off, per computer
const NIGHT_KEY = "mc.mapNight";
const showNight = ref(
  (() => {
    try {
      return localStorage.getItem(NIGHT_KEY) !== "0";
    } catch {
      return true;
    }
  })(),
);
watch(showNight, (v) => {
  try {
    localStorage.setItem(NIGHT_KEY, v ? "1" : "0");
  } catch {
    // Storage may be unavailable: the choice then lasts for this run only.
  }
});
const now = ref(new Date());
const sun = computed(() => sunOverhead(now.value));
/** One shade over another: the deeper into the night, the darker. */
const shades = computed(() => (showNight.value ? NIGHT_STEPS.map((h) => nightPath(sun.value, h)) : []));

interface Pin {
  callsign: string;
  x: number;
  y: number;
  grid: string;
  source: string;
  lastUtc: string;
  count: number;
}
const placed = computed<Pin[]>(() =>
  stations.value.flatMap((s) => {
    const p = s.grid ? locatorToLatLon(s.grid) : null;
    return p && s.grid ? [{ callsign: s.callsign, x: px(p.lon), y: py(p.lat), grid: s.grid, source: s.source, lastUtc: s.lastUtc, count: s.count }] : [];
  }),
);
const unplaced = computed(() => stations.value.filter((s) => !s.grid || !locatorToLatLon(s.grid)));
const me = computed(() => {
  const p = activeProfile.value;
  const grid = stationGrid.value;
  const g = grid ? locatorToLatLon(grid) : null;
  return p && g ? { callsign: p.callsign, x: px(g.lon), y: py(g.lat), grid: grid ?? "" } : null;
});

// ---- the view: centre and zoom, in the outline's units
const box = ref<HTMLElement | null>(null);
const size = reactive({ w: 800, h: 450 });
const view = reactive({ cx: WORLD_WIDTH / 2, cy: WORLD_HEIGHT / 2, scale: 1 });
const MAX_SCALE = 60;
/** The least zoom shows the whole world's width, and no more than its height. */
const minScale = computed(() => Math.max(1, (size.h * WORLD_WIDTH) / (size.w * WORLD_HEIGHT)));
/** Pixels per outline unit. */
const ppu = computed(() => (size.w / WORLD_WIDTH) * view.scale);
const vbW = computed(() => size.w / ppu.value);
const vbH = computed(() => size.h / ppu.value);
const viewBox = computed(() => `${view.cx - vbW.value / 2} ${view.cy - vbH.value / 2} ${vbW.value} ${vbH.value}`);

function clamp() {
  view.scale = Math.min(MAX_SCALE, Math.max(minScale.value, view.scale));
  const hw = vbW.value / 2, hh = vbH.value / 2;
  view.cx = hw >= WORLD_WIDTH / 2 ? WORLD_WIDTH / 2 : Math.min(WORLD_WIDTH - hw, Math.max(hw, view.cx));
  view.cy = hh >= WORLD_HEIGHT / 2 ? WORLD_HEIGHT / 2 : Math.min(WORLD_HEIGHT - hh, Math.max(hh, view.cy));
}
function zoomAt(factor: number) {
  view.scale = Math.min(MAX_SCALE, Math.max(minScale.value, view.scale * factor));
  clamp();
}
function onWheel(e: WheelEvent) {
  const rect = box.value?.getBoundingClientRect();
  if (!rect) return;
  const factor = e.deltaY < 0 ? 1.25 : 0.8;
  const ux = view.cx - vbW.value / 2 + ((e.clientX - rect.left) / size.w) * vbW.value;
  const uy = view.cy - vbH.value / 2 + ((e.clientY - rect.top) / size.h) * vbH.value;
  const oldScale = view.scale;
  view.scale = Math.min(MAX_SCALE, Math.max(minScale.value, view.scale * factor));
  const k = oldScale / view.scale; // the new view is k times the old one
  view.cx = ux - (ux - view.cx) * k;
  view.cy = uy - (uy - view.cy) * k;
  clamp();
}
let drag: { x: number; y: number } | null = null;
function down(e: PointerEvent) {
  drag = { x: e.clientX, y: e.clientY };
  (e.currentTarget as Element).setPointerCapture(e.pointerId);
}
function move(e: PointerEvent) {
  if (!drag) return;
  view.cx -= (e.clientX - drag.x) / ppu.value;
  view.cy -= (e.clientY - drag.y) / ppu.value;
  drag = { x: e.clientX, y: e.clientY };
  clamp();
}
const up = () => (drag = null);
function reset() {
  view.scale = minScale.value;
  view.cx = WORLD_WIDTH / 2;
  view.cy = WORLD_HEIGHT / 2;
  clamp();
}
/** Zoom to the pins (and this station), with a margin. */
function fit() {
  const pts = [...placed.value, ...(me.value ? [me.value] : [])];
  if (!pts.length) return reset();
  const xs = pts.map((p) => p.x), ys = pts.map((p) => p.y);
  const w = Math.max(60, Math.max(...xs) - Math.min(...xs)) * 1.4, h = Math.max(40, Math.max(...ys) - Math.min(...ys)) * 1.4;
  view.scale = Math.min(MAX_SCALE, Math.max(minScale.value, Math.min(WORLD_WIDTH / w, ((size.h / size.w) * WORLD_WIDTH) / h)));
  view.cx = (Math.max(...xs) + Math.min(...xs)) / 2;
  view.cy = (Math.max(...ys) + Math.min(...ys)) / 2;
  clamp();
}

let ro: ResizeObserver | undefined;
onMounted(() => {
  if (!box.value) return;
  ro = new ResizeObserver(() => {
    if (!box.value) return;
    size.w = Math.max(200, box.value.clientWidth);
    size.h = Math.max(150, box.value.clientHeight);
    clamp();
  });
  ro.observe(box.value);
});
onUnmounted(() => ro?.disconnect());

// ---- the grid and the pins' look at this zoom
const bounds = computed(() => ({
  minLon: view.cx / U - 180 - vbW.value / U / 2,
  maxLon: view.cx / U - 180 + vbW.value / U / 2,
  maxLat: 90 - (view.cy - vbH.value / 2) / U,
  minLat: 90 - (view.cy + vbH.value / 2) / U,
}));
const lines = computed(() => gridLines(bounds.value.minLon, bounds.value.maxLon, bounds.value.minLat, bounds.value.maxLat));
const labels = computed(() => gridLabels(bounds.value.minLon, bounds.value.maxLon, bounds.value.minLat, bounds.value.maxLat));
/** A size in screen pixels, as outline units. */
const px_ = (n: number) => n / ppu.value;

const picked = ref<string | null>(null);
const pickedPin = computed(() => placed.value.find((p) => p.callsign === picked.value) ?? null);
const when = (utc: string) => utc.slice(0, 10) + " " + utc.slice(11, 16);
async function openChat(call_: string) {
  picked.value = null;
  await openPeer(call_);
  // Show it, as the Heard list does (audit 2 M14).
  app.page = "operate";
}
</script>

<template>
  <section data-help="map" class="map-page" :aria-label="t('map.title')">
    <header class="bar">
      <h1>{{ t("map.title") }}</h1>
      <label class="small">
        {{ t("map.day") }}
        <input v-model="day" type="date" class="map-day" :max="today()" />
      </label>
      <label class="small">
        {{ t("map.range") }}
        <select v-model.number="range" class="map-range">
          <option v-for="r in RANGES" :key="r" :value="r">{{ t(`map.rangeOpt.${r}`) }}</option>
        </select>
      </label>
      <button class="quiet small" @click="day = today()">{{ t("map.today") }}</button>
      <label class="small">
        <Switch :checked="showNight" input-class="map-night" @change="showNight = !showNight" />
        {{ t("map.night") }}
      </label>
      <span class="grow"></span>
      <div class="row">
        <button class="quiet small" :aria-label="t('map.zoomIn')" :title="t('map.zoomIn')" @click="zoomAt(1.5)">+</button>
        <button class="quiet small" :aria-label="t('map.zoomOut')" :title="t('map.zoomOut')" @click="zoomAt(1 / 1.5)">−</button>
        <button class="quiet small map-fit" @click="fit">{{ t("map.fit") }}</button>
        <button class="quiet small" @click="reset">{{ t("map.world") }}</button>
      </div>
    </header>

    <div ref="box" class="stage" @wheel.prevent="onWheel">
      <svg
        class="world"
        :viewBox="viewBox"
        role="img"
        :aria-label="t('map.aria', { n: placed.length })"
        @pointerdown="down"
        @pointermove="move"
        @pointerup="up"
        @pointercancel="up"
      >
        <rect x="0" y="0" :width="WORLD_WIDTH" :height="WORLD_HEIGHT" class="sea" />
        <path :d="WORLD_PATH" class="land" fill-rule="evenodd" />
        <g v-if="showNight" class="night" aria-hidden="true">
          <rect v-if="activeTheme.scheme === 'dark'" class="daylight" x="0" y="0" :width="WORLD_WIDTH" :height="WORLD_HEIGHT" />
          <path v-for="(d, i) in shades" :key="i" class="shade" :d="d" />
          <g class="sun" :transform="`translate(${px(sun.lon)} ${py(sun.lat)}) scale(${px_(1)})`">
            <circle r="5" />
            <path d="M0-9V-13M0 9V13M-9 0H-13M9 0H13M-6.4-6.4L-9.2-9.2M6.4 6.4L9.2 9.2M-6.4 6.4L-9.2 9.2M6.4-6.4L9.2-9.2" />
          </g>
        </g>
        <path :d="WORLD_PATH" class="coast" aria-hidden="true" />
        <g class="grid" aria-hidden="true">
          <line v-for="l in lines.lon" :key="`x${l.at}`" :x1="px(l.at)" :x2="px(l.at)" y1="0" :y2="WORLD_HEIGHT" :class="{ major: l.major }" vector-effect="non-scaling-stroke" />
          <line v-for="l in lines.lat" :key="`y${l.at}`" :y1="py(l.at)" :y2="py(l.at)" x1="0" :x2="WORLD_WIDTH" :class="{ major: l.major }" vector-effect="non-scaling-stroke" />
        </g>
        <g class="cells" aria-hidden="true" :font-size="px_(11)">
          <text v-for="l in labels" :key="l.text" :x="px(l.lon)" :y="py(l.lat)" text-anchor="middle" dominant-baseline="middle">{{ l.text }}</text>
        </g>
        <g v-if="me" class="links" aria-hidden="true">
          <line v-for="p in placed" :key="p.callsign" :class="['link', p.source]" :x1="me.x" :y1="me.y" :x2="p.x" :y2="p.y" />
        </g>
        <g v-for="p in placed" :key="p.callsign" class="pin" :class="[p.source, { on: p.callsign === picked }]" tabindex="0" role="button" :aria-label="t('map.pinAria', { call: p.callsign, grid: p.grid })" @pointerdown.stop @click.stop="picked = p.callsign" @keydown.enter="picked = p.callsign">
          <circle :cx="p.x" :cy="p.y" :r="px_(5)" />
          <text :x="p.x + px_(8)" :y="p.y" :font-size="px_(12)" dominant-baseline="middle">{{ p.callsign }}</text>
        </g>
        <g v-if="me" class="pin me" :aria-label="t('map.me')">
          <circle :cx="me.x" :cy="me.y" :r="px_(6)" />
          <text :x="me.x + px_(9)" :y="me.y" :font-size="px_(12)" dominant-baseline="middle">{{ me.callsign }}</text>
        </g>
      </svg>

      <div v-if="pickedPin" class="card pop" role="dialog" :aria-label="pickedPin.callsign">
        <b class="mono">{{ pickedPin.callsign }}</b>
        <span class="muted small">{{ pickedPin.grid }} · {{ t(`map.source.${pickedPin.source}`) }}</span>
        <span class="muted small">{{ t("map.last", { when: when(pickedPin.lastUtc), n: pickedPin.count }) }}</span>
        <div class="row">
          <button class="small primary map-open" @click="openChat(pickedPin.callsign)">{{ t("map.open") }}</button>
          <button class="small quiet" @click="picked = null">{{ t("map.close") }}</button>
        </div>
      </div>
    </div>

    <footer class="foot small muted">
      <span class="map-count">{{ t("map.count", { placed: placed.length, total: stations.length }) }}</span>
      <span v-if="!me && activeProfile" class="warn">{{ t("map.noOwnGrid") }}</span>
      <span v-if="unplaced.length" class="map-unplaced">{{ t("map.unplaced", { calls: unplaced.map((s) => s.callsign).slice(0, 12).join(", ") }) }}</span>
      <span v-if="!stations.length && !error">{{ t("map.empty") }}</span>
      <span v-if="error" class="err" role="alert">{{ error }}</span>
      <span class="grow"></span>
      <span v-if="showNight" class="map-night-at">{{ t("map.nightAt", { time: now.toISOString().slice(11, 16) }) }}</span>
      <span>{{ t("map.credit") }}</span>
    </footer>
  </section>
</template>

<style scoped>
.map-page { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.bar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: calc(var(--space) * 1.5) calc(var(--space) * 2); border-bottom: 1px solid var(--border); background: var(--surface); }
.bar h1 { font-size: calc(18px * var(--font-scale)); margin: 0; margin-right: var(--space); }
.bar label { display: flex; align-items: center; gap: 6px; }
.grow { flex: 1; }
.stage { position: relative; flex: 1; min-height: 0; overflow: hidden; background: var(--canvas); touch-action: none; }
.world { width: 100%; height: 100%; display: block; cursor: grab; user-select: none; }
.world:active { cursor: grabbing; }
.sea { fill: var(--canvas); }
.land { fill: var(--raised); }
/* Over the night shade, so that the continents stay clear in the dark. */
.coast { fill: none; stroke: var(--text-2); stroke-width: 1; stroke-linejoin: round; vector-effect: non-scaling-stroke; pointer-events: none; }
.night { pointer-events: none; }
/* In a dark theme only: lifts the land and sea a little, so that they stay readable at night. */
.night .daylight { fill: color-mix(in srgb, var(--text) 12%, transparent); }
.night .shade { fill: var(--shadow); opacity: 0.6; }
.night .sun { fill: none; stroke: var(--warning); stroke-width: 2; stroke-linecap: round; }
.grid line { stroke: var(--border); stroke-width: 1; opacity: 0.45; }
.grid line.major { opacity: 0.9; }
.cells text { fill: var(--text-2); opacity: 0.7; pointer-events: none; font-family: var(--font-mono); }
.link { stroke: var(--accent); stroke-width: 1.2; stroke-dasharray: 5 4; opacity: 0.55; vector-effect: non-scaling-stroke; fill: none; }
.link.qso { stroke: var(--success); stroke-width: 2; stroke-dasharray: none; opacity: 0.85; }
.pin { cursor: pointer; }
.pin circle { fill: var(--accent); stroke: var(--canvas); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.pin.qso circle { fill: var(--success); }
.pin.me circle { fill: var(--warning); }
.pin text { fill: var(--text); font-family: var(--font-mono); paint-order: stroke; stroke: var(--canvas); stroke-width: 3px; stroke-linejoin: round; vector-effect: non-scaling-stroke; pointer-events: none; }
.pin.on circle, .pin:focus-visible circle { stroke: var(--text); }
.pin:focus-visible { outline: none; }
.pop { position: absolute; top: var(--space); right: var(--space); display: grid; gap: 4px; padding: calc(var(--space) * 1.5); min-width: 200px; box-shadow: 0 6px 20px var(--shadow); }
.row { display: flex; gap: var(--space); }
.foot { display: flex; flex-wrap: wrap; gap: var(--space) calc(var(--space) * 2); align-items: center; padding: 6px calc(var(--space) * 2); border-top: 1px solid var(--border); background: var(--surface); }
</style>

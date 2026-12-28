<script setup lang="ts">
// The Band page: the spectrum the radio itself sends over its USB cable, with
// a waterfall below. A click tunes the radio so that the signal lands in the
// middle of the modem's audio. The data comes from the radio, so the page is
// the same with every modem; only the shaded width follows the modem. The
// radio sends it only while this page is on the screen (set_band_visible), at
// most 5 pictures a second. With no picture the page says why, and draws
// nothing. While the station transmits the picture stands still: the radio
// cannot hear the band then.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { computed, onMounted, onUnmounted, ref, useId, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError } from "../api";
import { CLEAR_MAX_SPAN_HZ, clearSpots, dialFor, Heard, hzOfX, khz, levels, mhzTicks, modemBand, placeIn, type Range, SPANS_HZ, spanOf, type Sweep, sweepOf, xOfHz } from "../bandView";
import type { BandPicture } from "../bindings/BandPicture";
import type { BandState } from "../bindings/BandState";
import { settingsTabRequest } from "../builtin";
import { channels, fit, token } from "../canvas";
import { formatDigits } from "../components/freqStep";
import WaterfallLook from "../components/WaterfallLook.vue";
import { refusalText, rigFreq, rigSet, rigUi, rigUp, rigWhy } from "../rig";
import { bandwidthHz } from "../spectrumView";
import { app, onAirNow, session } from "../store";
import { storedLook } from "../storedLook";
import { linkUp, otherStation } from "../viewerState";
import { adjust, paletteLut, rowEvery } from "../waterfallLook";

const { t } = useI18n();

// ---- the picture
/** Rows the waterfall keeps: half a minute at 5 a second. */
const ROWS = 150;
const state = ref<BandState | null>(null);
const sweep = ref<Sweep | null>(null);
/** The station on the screen runs a version without this page. */
const tooOld = ref(false);
let rows: Sweep[] = [];
let frames = 0;
let lastDraw = 0;
const look = storedLook();
const lookOpen = ref(false);
const lookId = useId();
const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");

function onPicture(p: BandPicture | null) {
  state.value = p?.state ?? null;
  const s = sweepOf(p);
  // What the radio sends while it transmits is not the band.
  if (onAirNow.value) return;
  if (!s) {
    if (p?.state !== "on") {
      sweep.value = null;
      rows = [];
      heard.clear();
      spots.value = [];
    }
    return;
  }
  sweep.value = s;
  findSpots(s);
  if (frames++ % rowEvery(look.value.speed) === 0) rows = [s, ...rows.slice(0, ROWS - 1)];
  const now = performance.now();
  if (reduced.matches && now - lastDraw < 1000) return;
  lastDraw = now;
  draw();
}

// ---- clear spots
const MARK_KEY = "mc.bandClearSpots";
const marking = ref((() => {
  try {
    return localStorage.getItem(MARK_KEY) !== "0";
  } catch {
    return true;
  }
})());
watch(marking, (v) => {
  try {
    localStorage.setItem(MARK_KEY, v ? "1" : "0");
  } catch {
    // Storage may be unavailable: the choice then lasts for this run only.
  }
});
const heard = new Heard();
/** Null: not enough was heard yet. */
const spots = ref<Range[] | null>([]);
function findSpots(s: Sweep) {
  heard.add(s, performance.now());
  if (!marking.value || tooWide.value) {
    spots.value = [];
    return;
  }
  const peak = heard.peak();
  spots.value = peak && clearSpots(peak, bandwidth.value);
}
const tooWide = computed(() => (span.value ?? 0) > CLEAR_MAX_SPAN_HZ);
const spotsAt = computed(() => (marking.value ? spots.value ?? [] : []).map(over));
const spotsNote = computed(() => {
  if (!marking.value) return "";
  if (tooWide.value) return t("band.clearTooWide");
  if (!spots.value) return t("band.clearWait");
  return t(spots.value.length ? "band.clearNote" : "band.clearNone");
});

// ---- asking the radio for it, only while the page can be seen
const error = ref("");
const asking = ref(false);
async function show(on: boolean) {
  try {
    tooOld.value = !(await invoke<boolean>("set_band_visible", { visible: on }));
    error.value = "";
  } catch (e) {
    error.value = describeError(e);
  }
}
const seen = () => document.visibilityState === "visible";
const onVisibility = () => void show(seen());
/** Looking away and back again asks the radio once more. */
async function again() {
  asking.value = true;
  await show(false);
  await new Promise((done) => setTimeout(done, 700));
  if (!gone && seen()) await show(true);
  asking.value = false;
}
// The station on the screen is back after a lost connection: it has forgotten who was looking.
watch(linkUp, (up) => { if (up && otherStation.value) void show(seen()); });

// ---- why there is none
const WITH_SETTINGS: readonly BandState[] = ["noRadio", "notBuiltIn", "otherRadio", "tooSlow"];
const WITH_RETRY: readonly BandState[] = ["refused", "noData", "stopped"];
const WHY = ["starting", "linkDown", "tooOld", "noRadio", "notBuiltIn", "otherRadio", "tooSlow", "refused", "noData", "stopped"] as const;
const why = computed((): (typeof WHY)[number] | "" => {
  if (tooOld.value) return "tooOld";
  const s = state.value;
  if (sweep.value) return "";
  if (s && s !== "off" && s !== "starting" && s !== "on") return s;
  return s && !rigUp.value ? "linkDown" : "starting";
});
/** The two settings on the radio itself. */
const steps = computed(() => ["tooSlow", "refused", "noData"].includes(why.value));
function openRig() {
  settingsTabRequest.value = "rig";
  app.page = "settings";
}

// ---- tuning
const bandwidth = computed(() => bandwidthHz(session.value?.bandwidth));
const inUse = computed(() => (rigFreq.value === null ? null : modemBand(rigFreq.value, bandwidth.value)));
const noTune = computed(() => rigWhy("frequency") || (onAirNow.value ? refusalText("pttOn") : ""));
/** Where the pointer is, in Hz; in a clear spot, where the modem fits. */
const pointed = ref<number | null>(null);
const hzAt = (e: MouseEvent) => {
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
  return sweep.value && r.width ? placeIn(hzOfX(e.clientX - r.left, sweep.value, r.width), marking.value ? spots.value ?? [] : [], bandwidth.value) : null;
};
async function tuneTo(e: MouseEvent) {
  const hz = hzAt(e);
  if (hz === null) return;
  if (noTune.value) {
    error.value = noTune.value;
    return;
  }
  error.value = (await rigSet({ type: "frequency", hz: dialFor(hz) })) ? "" : rigUi.error;
}
watch(noTune, () => (error.value = ""));

/** `r` as a share of the picture, for what lies over it. */
const over = (r: Range | null) => {
  const s = sweep.value;
  if (!r || !s) return null;
  const left = Math.max(0, xOfHz(r.lowHz, s, 100));
  const right = Math.min(100, xOfHz(r.highHz, s, 100));
  return right > left ? { left: `${left}%`, width: `${right - left}%` } : null;
};
const inUseAt = computed(() => over(inUse.value));
const wouldUse = computed(() => (pointed.value === null || noTune.value ? null : modemBand(dialFor(pointed.value), bandwidth.value)));
const wouldUseAt = computed(() => over(wouldUse.value));
const labels = computed(() => (sweep.value ? mhzTicks(sweep.value) : []));
const hint = computed(() => {
  if (onAirNow.value) return t("band.onAir");
  if (pointed.value !== null && !noTune.value) return t("band.tuneTo", { freq: formatDigits(dialFor(pointed.value)) });
  return t("band.hint", { hz: bandwidth.value });
});

// ---- the width
const span = computed(() => spanOf(sweep.value));
const noSpan = computed(() => !sweep.value || onAirNow.value);
async function setSpan(hz: number) {
  try {
    await call({ type: "setBandSpan", hz });
    error.value = "";
  } catch (e) {
    error.value = describeError(e);
  }
}

// ---- drawing
const spectrumCanvas = ref<HTMLCanvasElement | null>(null);
const waterfallCanvas = ref<HTMLCanvasElement | null>(null);

function drawSpectrum(s: Sweep) {
  const canvas = spectrumCanvas.value;
  const ctx = canvas?.getContext("2d");
  if (!canvas || !ctx) return;
  fit(canvas);
  const { width: w, height: h } = canvas;
  ctx.clearRect(0, 0, w, h);
  ctx.strokeStyle = token("border");
  ctx.lineWidth = 1;
  for (const part of [0.2, 0.4, 0.6, 0.8]) {
    const y = Math.round(h * part) + 0.5;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(w, y);
    ctx.stroke();
  }
  ctx.strokeStyle = token("accent");
  ctx.lineWidth = Math.max(1, devicePixelRatio);
  ctx.lineJoin = "round";
  ctx.beginPath();
  levels(s, s, w).forEach((v, x) => (x ? ctx.lineTo(x, h - v * (h - 2) - 1) : ctx.moveTo(x, h - v * (h - 2) - 1)));
  ctx.stroke();
}

/** One pixel for each row, before they are stretched to the canvas's height. */
const rowCanvas = document.createElement("canvas");
function drawWaterfall(view: Sweep) {
  const canvas = waterfallCanvas.value;
  const ctx = canvas?.getContext("2d");
  const rctx = rowCanvas.getContext("2d");
  if (!canvas || !ctx || !rctx) return;
  fit(canvas);
  const { width: w, height: h } = canvas;
  if (rowCanvas.width !== w || rowCanvas.height !== ROWS) {
    rowCanvas.width = w;
    rowCanvas.height = ROWS;
  }
  const { palette, brightness, contrast } = look.value;
  const lut = paletteLut(palette, channels("waterfall-low"), channels("waterfall-high"));
  const img = rctx.createImageData(w, ROWS);
  // Each row keeps its own frequencies, so signals stay in place when the radio is retuned.
  rows.forEach((row, y) => {
    levels(row, view, w).forEach((v, x) => {
      if (Number.isNaN(v)) return;
      const i = Math.round(adjust(v, brightness, contrast) * 255) * 3;
      const o = (y * w + x) * 4;
      img.data[o] = lut[i];
      img.data[o + 1] = lut[i + 1];
      img.data[o + 2] = lut[i + 2];
      img.data[o + 3] = 255;
    });
  });
  rctx.putImageData(img, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.clearRect(0, 0, w, h);
  ctx.drawImage(rowCanvas, 0, 0, w, ROWS, 0, 0, w, h);
}

function draw() {
  const s = sweep.value;
  if (!s) return;
  drawSpectrum(s);
  drawWaterfall(s);
}
// The first picture comes before its canvases; a new look or size shows at once, also while it stands still.
watch([look, spectrumCanvas], draw, { deep: true, flush: "post" });

let unlisten: UnlistenFn | null = null;
let gone = false;
onMounted(async () => {
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("resize", draw);
  const off = await listen<BandPicture | null>("mc://band", (e) => onPicture(e.payload));
  if (gone) return off();
  unlisten = off;
  void show(seen());
});
onUnmounted(() => {
  gone = true;
  document.removeEventListener("visibilitychange", onVisibility);
  window.removeEventListener("resize", draw);
  unlisten?.();
  void show(false);
});
</script>

<template>
  <section data-help="band" class="band-page">
    <header class="bar">
      <h1>{{ t("band.title") }}</h1>
      <span class="muted">{{ t("band.from") }}</span>
      <span v-if="rigFreq !== null" class="dial"><span class="mono">{{ formatDigits(rigFreq) }}</span> <span class="muted small">{{ t("band.dial") }}</span></span>
    </header>
    <div class="body">
      <template v-if="!why">
        <div class="tools">
          <div v-needs="'setBandSpan'" class="widths" role="group" :aria-label="t('band.width')" data-help="band-width">
            <span class="muted small" aria-hidden="true">{{ t("band.width") }}</span>
            <button v-for="s in SPANS_HZ" :key="s" type="button" class="small width" :aria-pressed="span === s" :disabled="noSpan" @click="setSpan(s)">{{ t("band.span", { khz: khz(s) }) }}</button>
          </div>
          <span class="right">
            <label class="mark small" data-help="clear-spots"><input v-model="marking" type="checkbox" class="mark-clear" /> {{ t("band.mark") }}</label>
            <button type="button" class="quiet small wf-settings" :aria-expanded="lookOpen" :aria-controls="lookId" @click="lookOpen = !lookOpen">{{ t("waterfall.settings") }}</button>
          </span>
        </div>
        <WaterfallLook :id="lookId" v-model="look" :open="lookOpen" />
        <!-- Tuning with the keyboard is done in the station panel; here it takes a pointer. -->
        <div :class="['picture', { off: !!noTune, still: onAirNow }]" :title="noTune || undefined" @click="tuneTo" @pointermove="pointed = hzAt($event)" @pointerleave="pointed = null">
          <figure class="spectrum"><canvas ref="spectrumCanvas" role="img" :aria-label="t('band.spectrumAria')"></canvas><template v-for="(at, i) in spotsAt" :key="i"><span v-if="at" class="spot" :style="at"></span></template></figure>
          <div class="axis mono" aria-hidden="true"><span v-for="l in labels" :key="l">{{ l }}</span></div>
          <figure class="fall"><canvas ref="waterfallCanvas" role="img" :aria-label="t('band.waterfallAria')"></canvas></figure>
          <span v-if="inUseAt" class="in-use" :style="inUseAt"></span>
          <span v-if="wouldUseAt" class="would-use" :style="wouldUseAt"></span>
        </div>
        <p v-if="spotsNote" class="note small muted"><span v-if="spots?.length && !tooWide" class="swatch" aria-hidden="true"></span>{{ spotsNote }}</p>
        <div class="foot small muted">
          <span class="hint" :role="onAirNow ? 'status' : undefined">{{ hint }}</span>
          <span>{{ t("band.scale") }}</span>
        </div>
      </template>
      <div v-else class="none" role="status" :data-why="why">
        <p>{{ t(`band.why.${why}`) }}</p>
        <ol v-if="steps">
          <li>{{ t("band.step.link") }}</li>
          <li>{{ t("band.step.baud") }}</li>
          <li>{{ t("band.step.app") }}</li>
        </ol>
        <p class="buttons">
          <button v-if="WITH_SETTINGS.includes(why as BandState)" type="button" class="open-rig" @click="openRig">{{ t("band.openRig") }}</button>
          <button v-if="WITH_RETRY.includes(why as BandState)" type="button" class="again" :disabled="asking" @click="again">{{ t("band.again") }}</button>
        </p>
      </div>
      <p v-if="error" class="err small" role="alert">{{ error }}</p>
    </div>
  </section>
</template>

<style scoped>
.band-page { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.bar { display: flex; flex-wrap: wrap; align-items: baseline; gap: var(--space); padding: calc(var(--space) * 1.5) calc(var(--space) * 2); border-bottom: 1px solid var(--border); background: var(--surface); }
.bar h1 { font-size: calc(18px * var(--font-scale)); margin: 0; }
.dial { margin-left: auto; }
.dial .mono { font-size: calc(20px * var(--font-scale)); color: var(--freq-display); }
.body { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; padding: calc(var(--space) * 2); }
.tools { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--space); margin-bottom: var(--space); }
.widths { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; }
.right { display: flex; align-items: center; gap: calc(var(--space) * 1.5); }
.mark { display: inline-flex; flex-direction: row; align-items: center; gap: 6px; white-space: nowrap; }
.mark input { width: auto; margin: 0; }
.width[aria-pressed="true"] { background: var(--accent); color: var(--accent-text); border-color: var(--accent); }
.picture { position: relative; flex: 1; min-height: 300px; display: flex; flex-direction: column; cursor: crosshair; }
.picture.off { cursor: not-allowed; }
.picture.still canvas { opacity: 0.6; }
figure { margin: 0; min-height: 0; border: solid var(--border); border-width: 1px 0; background: var(--canvas); overflow: hidden; }
.spectrum { position: relative; flex: 2 1 0; }
.fall { flex: 3 1 0; }
canvas { width: 100%; height: 100%; display: block; }
.axis { display: flex; justify-content: space-between; padding: 3px 0; font-size: calc(11px * var(--font-scale)); color: var(--text-2); }
.in-use, .would-use { position: absolute; top: 0; bottom: 0; pointer-events: none; border: dashed var(--accent); border-width: 0 1px; }
.in-use { background: color-mix(in srgb, var(--accent) 14%, transparent); }
.would-use { border-style: solid; border-color: var(--text-2); }
.spot { position: absolute; bottom: 0; height: 6px; background: var(--success); pointer-events: none; }
.note { margin: var(--space) 0 0; }
.swatch { display: inline-block; width: 18px; height: 6px; margin-right: 6px; vertical-align: middle; background: var(--success); }
.foot { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px calc(var(--space) * 2); margin-top: var(--space); }
.none { max-width: 640px; padding: calc(var(--space) * 1.5) calc(var(--space) * 2); border: 1px solid var(--border); background: var(--raised); border-radius: var(--radius); }
.none p:first-child { margin-top: 0; }
.none p:last-child { margin-bottom: 0; }
.none li { margin: 4px 0; }
.buttons { display: flex; gap: var(--space); }
.buttons:empty { display: none; }
.err { color: var(--danger); margin: var(--space) 0 0; }
</style>

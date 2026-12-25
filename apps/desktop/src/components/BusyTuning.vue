<script setup lang="ts">
// Busy detector calibration (ROADMAP, before 1.0): measure this station's
// noise and take the suggestion, or set the four values by hand. A change is
// sent only by Save or Use the suggestion.
import { computed, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import { useBusy } from "../busy";
import { DEFAULTS, RANGES, sameSettings, withField, type BusyField } from "../busyTuning";
import type { BusySettings } from "../bindings/BusySettings";
import { clearBusyCalibration, modemCapabilities, modemState, setBusySettings, snapshot, startBusyCalibration } from "../store";
import { markUnsaved } from "../unsavedForms";

const { t } = useI18n();
const FIELDS = Object.keys(RANGES) as BusyField[];
const view = computed(() => snapshot.value?.busyTuning ?? null);
const stored = computed(() => view.value?.settings ?? DEFAULTS);
const cal = computed(() => view.value?.calibration ?? null);
const draft = ref<BusySettings>({ ...stored.value });
const changed = computed(() => !sameSettings(draft.value, stored.value));
const error = ref("");
const { busy, run } = useBusy();

// Saved, or another station's: the sliders follow. Its own event also comes
// for a calibration's progress, which must leave an edit alone.
watch(
  () => [snapshot.value?.activeProfileId, stored.value] as const,
  ([id, now], [oldId, old]) => {
    if (id !== oldId || !sameSettings(now, old)) draft.value = { ...now };
  },
);
watch(changed, (on) => markUnsaved("busyTuning.title", on));
onUnmounted(() => markUnsaved("busyTuning.title", false));

const idle = computed(() => modemState.value === "ready" || modemState.value === "listening");
const whyNot = computed(() => {
  if (modemCapabilities.value?.telemetry === false) return t("busyTuning.noTelemetry");
  return idle.value ? "" : t("busyTuning.idleOnly");
});
const status = computed(() => {
  if (changed.value) return { key: "notSaved", tone: "warn" };
  if (!view.value?.saved) return { key: "unset", tone: "muted" };
  if (view.value.taken === null) return { key: "waiting", tone: "muted" };
  return view.value.taken ? { key: "taken", tone: "ok" } : { key: "refused", tone: "warn" };
});

function act(step: () => Promise<unknown>) {
  return run(async () => {
    error.value = "";
    try {
      await step();
    } catch (e) {
      error.value = describeError(e);
    }
  });
}
const move = (f: BusyField, e: Event) => (draft.value = withField(draft.value, f, Number((e.target as HTMLInputElement).value)));
const save = () => act(() => setBusySettings({ ...draft.value }));
const useSuggestion = (s: BusySettings) =>
  act(async () => {
    await setBusySettings(s);
    draft.value = { ...s };
    await clearBusyCalibration();
  });
</script>

<template>
  <section data-help="busy-detector" class="card stack busy-tuning" aria-labelledby="h-busy-tuning">
    <h2 id="h-busy-tuning">{{ t("busyTuning.title") }}</h2>
    <p class="muted small">{{ t("busyTuning.intro") }}</p>

    <template v-if="cal?.type === 'measuring'">
      <p class="small">{{ t("busyTuning.measuring", { n: cal.percent }) }}</p>
      <progress :value="cal.percent" max="100" :aria-label="t('busyTuning.measure')"></progress>
      <div><button type="button" class="busy-stop" :disabled="busy" @click="act(clearBusyCalibration)">{{ t("busyTuning.stop") }}</button></div>
    </template>
    <template v-else>
      <div v-if="cal?.type === 'done'" class="stack result" role="status">
        <p class="small">{{ t("busyTuning.result", { noise: cal.noiseDb, threshold: cal.suggestion.thresholdDb, hysteresis: cal.suggestion.hysteresisDb, hang: cal.suggestion.hangMs }) }}</p>
        <p v-if="cal.steady" class="warn small">{{ t("busyTuning.steady") }}</p>
        <div class="row">
          <button type="button" class="primary busy-use" :disabled="busy" @click="useSuggestion(cal.suggestion)">{{ t("busyTuning.use") }}</button>
          <button type="button" class="quiet busy-dismiss" :disabled="busy" @click="act(clearBusyCalibration)">{{ t("busyTuning.dismiss") }}</button>
        </div>
      </div>
      <p v-else-if="cal?.type === 'failed'" class="warn small" role="alert">{{ t(`busyTuning.failed.${cal.reason}`) }}</p>
      <div class="row">
        <button type="button" class="busy-measure" :disabled="busy || !!whyNot" @click="act(startBusyCalibration)">{{ t(cal ? "busyTuning.again" : "busyTuning.measure") }}</button>
        <span v-if="whyNot" class="muted small">{{ whyNot }}</span>
      </div>
    </template>

    <label v-for="f in FIELDS" :key="f" class="field">
      <span>{{ t(`busyTuning.field.${f}`, { n: draft[f] }) }}</span>
      <input :class="`busy-${f}`" type="range" v-bind="RANGES[f]" :value="draft[f]" @input="move(f, $event)" />
      <span class="hint">{{ t(`busyTuning.hint.${f}`) }}</span>
    </label>
    <div class="row">
      <button type="button" class="primary busy-save" :disabled="busy || (!changed && !!view?.saved)" @click="save">{{ t("busyTuning.save") }}</button>
      <button type="button" class="quiet busy-defaults" :disabled="busy || sameSettings(draft, DEFAULTS)" @click="draft = { ...DEFAULTS }">{{ t("busyTuning.defaults") }}</button>
    </div>
    <p :class="[status.tone, 'small', 'busy-status']" role="status">{{ t(`busyTuning.${status.key}`) }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
.busy-tuning p { margin: 0; }
.field { display: grid; gap: 4px; }
.field input, progress { width: 100%; }
.hint { color: var(--text-2); font-size: calc(12px * var(--font-scale)); }
.row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); }
.result { padding: var(--space); border: 1px solid var(--border); border-radius: var(--radius); }
</style>

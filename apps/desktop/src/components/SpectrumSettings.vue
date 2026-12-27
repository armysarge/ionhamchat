<script setup lang="ts">
// Settings → Audio with VARA HF, XARA HF, Data2G or Aether HF: they keep their own sound
// settings, so what is chosen here is only where the spectrum comes from.
// XARA has one on its web page; for the others, and as another way for XARA,
// the app listens to the sound input the modem uses, which it finds by itself
// while the modem runs on this computer. The choice is part of the station's
// modem settings, so saving it attaches to the modem again.
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { otherStation } from "../viewerState";
import { describeError } from "../api";
import type { SpectrumSource } from "../bindings/SpectrumSource";
import { isPairedModem, pairedModemNames, XARA_PAGE_PORT } from "../modems";
import { activeProfile, snapshot, stationSwitchBlocked, switchModem } from "../store";

const { t } = useI18n();
const modem = computed(() => (isPairedModem(activeProfile.value?.modem) ? activeProfile.value.modem : null));
const name = computed(() => (modem.value ? pairedModemNames[modem.value.kind] : ""));
const link = computed(() => snapshot.value?.telemetry.link ?? null);

const from = ref<SpectrumSource["from"]>("auto");
const port = ref<number | "">(XARA_PAGE_PORT);
const input = ref("");
/** The sound inputs of this computer; null until asked. */
const inputs = ref<string[] | null>(null);
/** The input the modem uses, or why it is not known; null until asked. */
const found = ref<{ name: string } | { reason: string } | null>(null);
const error = ref("");
const busy = ref(false);

/** The form shows what is saved, whenever that changes. */
watch(() => JSON.stringify([activeProfile.value?.id, modem.value?.kind, modem.value?.spectrum]), () => {
  const s = modem.value?.spectrum;
  if (!s) return;
  from.value = s.from;
  if (s.from === "modem") port.value = s.port;
  if (s.from === "input") input.value = s.name;
  error.value = "";
}, { immediate: true });

async function refresh() {
  // The inputs listed would be this computer's, not the station's.
  if (otherStation.value) return;
  try {
    inputs.value = await invoke<string[]>("sound_inputs");
  } catch (e) {
    inputs.value = [];
    error.value = describeError(e);
  }
}
onMounted(refresh);

/** Look for the modem's own input, when that is what is chosen. */
async function find() {
  const m = modem.value;
  if (!m || from.value !== "auto" || otherStation.value) return;
  const answer = await invoke<string>("modem_sound_input", { host: m.host, controlPort: m.controlPort })
    .then((name) => ({ name }), (e) => ({ reason: describeError(e) }));
  if (m === modem.value || JSON.stringify(m) === JSON.stringify(modem.value)) found.value = answer;
}
// Again whenever the spectrum comes or goes: the modem was started, or stopped.
watch(() => JSON.stringify([from.value, modem.value?.kind, modem.value?.host, modem.value?.controlPort, link.value?.type]), find, { immediate: true });

const wanted = computed<SpectrumSource>(() => {
  if (from.value === "modem") return { from: "modem", port: Number(port.value) };
  if (from.value === "input") return { from: "input", name: input.value };
  return { from: from.value === "auto" ? "auto" : "off" };
});
const changed = computed(() => JSON.stringify(wanted.value) !== JSON.stringify(modem.value?.spectrum));
const complete = computed(() => from.value !== "input" || input.value !== "");

async function save() {
  if (!modem.value || busy.value || !changed.value || !complete.value) return;
  busy.value = true;
  error.value = "";
  try {
    await switchModem({ ...modem.value, spectrum: wanted.value });
  } catch (e) {
    error.value = describeError(e);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section data-help="spectrum-source" v-if="modem" class="card stack spectrum-settings span-all" aria-labelledby="h-spectrum">
    <h2 id="h-spectrum">{{ t("spectrumSource.title") }}</h2>
    <p class="muted small">{{ t("spectrumSource.intro", { modem: name }) }}</p>
    <form class="stack" @submit.prevent="save">
      <fieldset class="stack">
        <legend class="label">{{ t("spectrumSource.legend") }}</legend>
        <template v-if="modem.kind === 'xara'">
          <label class="source"><input v-model="from" type="radio" name="spectrum-from" value="modem" class="from-modem" /> {{ t("spectrumSource.modem", { modem: name }) }}</label>
          <div v-if="from === 'modem'" class="detail stack">
            <label class="field port">{{ t("spectrumSource.port") }} <input v-model.number="port" class="mono spectrum-port" type="number" min="1" max="65535" required /></label>
            <p class="muted small">{{ t("spectrumSource.modemHint", { modem: name }) }}</p>
          </div>
        </template>
        <label class="source"><input v-model="from" type="radio" name="spectrum-from" value="auto" class="from-auto" /> {{ t("spectrumSource.auto", { modem: name }) }}</label>
        <div v-if="from === 'auto'" class="detail stack">
          <p v-if="found && 'name' in found" class="small spectrum-found" role="status">{{ t("spectrumSource.found", { modem: name, name: found.name }) }}</p>
          <p v-else-if="found" class="warn small spectrum-found" role="status">{{ t("spectrumSource.notFound", { modem: name, reason: found.reason }) }}</p>
          <p class="muted small">{{ t("spectrumSource.autoHint", { modem: name }) }}</p>
          <div v-if="!otherStation"><button type="button" class="quiet small find-input" @click="find">{{ t("spectrumSource.find") }}</button></div>
        </div>
        <label class="source"><input v-model="from" type="radio" name="spectrum-from" value="input" class="from-input" :disabled="!!otherStation && !input" /> {{ t("spectrumSource.input") }}</label>
        <div v-if="from === 'input'" class="detail stack">
          <label class="field">
            {{ t("spectrumSource.device") }}
            <select v-model="input" class="spectrum-input" required>
              <option value="" disabled>{{ t("spectrumSource.choose") }}</option>
              <option v-if="input && inputs && !inputs.includes(input)" :value="input">{{ t("sounds.unavailable", { name: input }) }}</option>
              <option v-for="i in inputs ?? []" :key="i" :value="i">{{ i }}</option>
            </select>
          </label>
          <p v-if="inputs?.length === 0" class="warn small no-inputs" role="status">{{ t("spectrumSource.noInputs") }}</p>
          <p class="muted small">{{ t("spectrumSource.inputHint", { modem: name }) }}</p>
          <p v-if="otherStation" class="muted small">{{ t("viewer.inputsAtStation") }}</p>
          <div v-else><button type="button" class="quiet small refresh-inputs" @click="refresh">{{ t("spectrumSource.refresh") }}</button></div>
        </div>
        <label class="source"><input v-model="from" type="radio" name="spectrum-from" value="off" class="from-off" /> {{ t("spectrumSource.off") }}</label>
      </fieldset>
      <div class="buttons">
        <button type="submit" class="primary spectrum-save" :disabled="busy || !changed || !complete || stationSwitchBlocked">{{ t("spectrumSource.save") }}</button>
        <span v-if="changed" class="muted small">{{ t(stationSwitchBlocked ? "spectrumSource.busy" : "spectrumSource.reconnects", { modem: name }) }}</span>
      </div>
    </form>
    <template v-if="!changed && link">
      <p v-if="link.type === 'up'" class="ok small spectrum-state" role="status">{{ t("spectrumSource.up") }}</p>
      <p v-else-if="link.type === 'connecting'" class="muted small spectrum-state" role="status">{{ t("spectrumSource.connecting") }}</p>
      <p v-else-if="link.type === 'lost'" class="warn small spectrum-state" role="status">{{ t("spectrumSource.lost", { reason: link.reason }) }}</p>
    </template>
    <p v-if="error" class="err" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
fieldset { border: 0; margin: 0; padding: 0; min-width: 0; }
.source { flex-direction: row; align-items: center; gap: var(--space); color: var(--text); font-size: calc(13px * var(--font-scale)); cursor: pointer; }
.detail { margin-left: 26px; }
.detail p { margin: 0; }
.field { display: grid; gap: 2px; max-width: 32em; }
.field select { width: 100%; min-width: 0; }
.field.port { max-width: 12em; }
.buttons { display: flex; flex-wrap: wrap; gap: var(--space); align-items: center; }
</style>

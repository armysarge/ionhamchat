<script setup lang="ts">
// Settings → Audio (M3b.1 design §6): Mercury's sound system, input, output
// and input channel, as Mercury lists them on its UI link (it needs -G).
// Apply sends them to Mercury, which restarts its audio and saves the choice
// only if that works; its verdict arrives in the activity log. The other modems
// keep their own sound settings: with them, the spectrum is chosen here.
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError } from "../api";
import type { AudioSettingsView } from "../bindings/AudioSettingsView";
import { activeProfile } from "../store";
import { builtinSystems } from "../builtin";
import { isPairedModem } from "../modems";
import SpectrumSettings from "./SpectrumSettings.vue";

const { t } = useI18n();
const CHANNELS = ["left", "right", "stereo"] as const;

const view = ref<AudioSettingsView | null>(null);
/** The systems offered: for a built-in Mercury, this platform's two, preferred
 *  first (M5 §5.5), of those Mercury has; otherwise all Mercury lists. */
const systems = computed(() => {
  const listed = view.value?.systems ?? [];
  if (activeProfile.value?.modem.kind !== "builtIn") return listed;
  const ours = builtinSystems().filter((s) => listed.includes(s));
  return ours.length ? ours : listed;
});
const system = ref("");
const input = ref("");
const output = ref("");
const channel = ref("left");
const touched = ref(false);
const error = ref("");
const sent = ref(false);
// What Apply sent: the form keeps showing it until Mercury reports it (audit 2 L32).
let applied: { system: string; input: string; output: string; channel: string } | null = null;

async function refresh() {
  if (isPairedModem(activeProfile.value?.modem)) return; // it has no such settings to give
  try {
    const r = await call({ type: "audioSettings" });
    if (r.type !== "audio") return;
    view.value = r;
    const a = applied;
    if (a && a.system === r.system && a.input === r.input && a.output === r.output && a.channel === (r.channel || "left")) {
      applied = null;
      touched.value = false;
    }
    // The form follows Mercury until the operator changes something.
    if (!touched.value) {
      // A built-in Mercury's first start runs on "null": offer the preferred system.
      system.value = systems.value.includes(r.system) || !systems.value.length ? r.system : systems.value[0];
      input.value = r.input;
      output.value = r.output;
      channel.value = r.channel || "left";
    }
  } catch (e) {
    error.value = describeError(e);
  }
}
let timer: ReturnType<typeof setInterval> | null = null;
onMounted(() => {
  void refresh();
  timer = setInterval(refresh, 2000);
});
onUnmounted(() => {
  if (timer) clearInterval(timer);
});
watch(() => activeProfile.value?.id, () => {
  applied = null;
  touched.value = false;
  void refresh();
});

/** The operator changed a box: the form stops following Mercury (and any earlier Apply). */
function edit() {
  applied = null;
  touched.value = true;
}
async function apply() {
  error.value = "";
  sent.value = false;
  try {
    const choice = { system: system.value, input: input.value, output: output.value, channel: channel.value };
    await call({ type: "setAudio", ...choice });
    sent.value = true;
    applied = choice;
  } catch (e) {
    error.value = describeError(e);
  }
}
</script>

<template>
  <SpectrumSettings v-if="isPairedModem(activeProfile?.modem)" />
  <section data-help="audio" v-else class="card stack audio-settings span-all" aria-labelledby="h-audio">
    <h2 id="h-audio">{{ t("audioSettings.title") }}</h2>
    <p v-if="!activeProfile" class="muted">{{ t("audioSettings.noStation") }}</p>
    <p v-else-if="!view?.available && !view?.canChoose" class="muted audio-unavailable">{{ t("waterfall.howLost") }}</p>
    <template v-else>
      <p v-if="!view.available" class="muted small audio-kept">{{ t("audioSettings.notConnected") }}</p>
      <p v-if="view.pending" class="ok small audio-pending" role="status">{{ t("audioSettings.pending") }}</p>
      <div class="grid">
        <label>
          {{ t("audioSettings.input") }}
          <select v-model="input" class="audio-input" @change="edit">
            <option v-for="d in view.inputs" :key="d.id" :value="d.id">{{ d.name }}</option>
          </select>
        </label>
        <label>
          {{ t("audioSettings.output") }}
          <select v-model="output" class="audio-output" @change="edit">
            <option v-for="d in view.outputs" :key="d.id" :value="d.id">{{ d.name }}</option>
          </select>
        </label>
      </div>
      <!-- Owner, 24 Nov: the sound system is chosen for you (this computer's
           usual one) and the input channel is almost always Left: both under
           Advanced, for the rare radio that needs them. -->
      <details class="advanced">
        <summary>{{ t("audioSettings.advanced") }}</summary>
        <div class="grid">
          <label v-if="systems.length > 1">
            {{ t("audioSettings.system") }}
            <select v-model="system" class="audio-system" @change="edit">
              <option v-for="s in systems" :key="s" :value="s">{{ s }}</option>
            </select>
          </label>
          <label>
            {{ t("audioSettings.channel") }}
            <select v-model="channel" class="audio-channel" @change="edit">
              <option v-for="c in CHANNELS" :key="c" :value="c">{{ t(`audioSettings.channelOpt.${c}`) }}</option>
            </select>
          </label>
        </div>
        <p class="muted small">{{ t("audioSettings.advancedHint") }}</p>
      </details>
      <div class="buttons">
        <button class="audio-apply" @click="apply">{{ view.available ? t("audioSettings.apply") : t("audioSettings.keep") }}</button>
        <span v-if="sent" class="small muted" role="status">{{ t("audioSettings.sent") }}</span>
      </div>
      <p v-if="view.audioOk === true" class="ok small">{{ t("audioSettings.ok") }}</p>
      <p v-else-if="view.audioOk === false" class="err small">{{ t("audioSettings.bad", { error: view.audioError ?? "?" }) }}</p>
      <p class="muted small">{{ t("audioSettings.hint") }}</p>
    </template>
    <p v-if="error" class="err" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
.grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 16em), 1fr)); gap: 6px 12px; }
.grid label { display: grid; gap: 2px; }
.buttons { display: flex; gap: var(--space); align-items: center; }
.grid select { width: 100%; min-width: 0; }
.advanced summary { cursor: pointer; color: var(--text-2); }
.advanced[open] { display: grid; gap: 6px; }
</style>

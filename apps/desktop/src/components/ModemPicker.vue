<script setup lang="ts">
import { isPairedModem, pairedModemNames } from "../modems";
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import type { ModemTarget } from "../bindings/ModemTarget";
import { settingsTabRequest } from "../builtin";
import { activeProfile, app, modemLabel, snapshot, stationSwitchBlocked, switchModem } from "../store";
import { stripOpen } from "../stripState";
import ModemFeatures from "./ModemFeatures.vue";
import Popover from "./Popover.vue";

const { t } = useI18n();
const anchor = ref<HTMLButtonElement | null>(null);
const open = ref(false);
const working = ref(false);
const error = ref("");
const current = computed(() => activeProfile.value?.modem);
const alternatives = computed(() => snapshot.value?.stationModems?.slice(1) ?? []);
const label = (m: ModemTarget) => {
  switch (m.kind) {
    case "builtIn": return t("settings.builtIn");
    case "existing": return t("profile.existingTitle");
    case "data2g": return t("profile.data2g");
    case "varaHf": return t("profile.varaHf");
    case "xara": return t("profile.xara");
    case "aether": return t("profile.aether");
    case "simulator": return t("settings.simulator");
  }
};
const address = (m: ModemTarget) => {
  if (m.kind === "simulator") return "";
  if (m.kind === "builtIn") return `127.0.0.1:${m.ports.control}`;
  return `${m.host}:${m.controlPort}`;
};
const shortLabel = (m: ModemTarget) => isPairedModem(m) ? pairedModemNames[m.kind] : "Mercury";
const encrypted = computed(() => snapshot.value?.encryption?.on === true);
watch(() => activeProfile.value?.id, () => { open.value = false; });
async function choose(m: ModemTarget) {
  working.value = true;
  error.value = "";
  try {
    if (await switchModem(m)) open.value = false;
  } catch (e) {
    error.value = describeError(e);
  } finally {
    working.value = false;
  }
}
function configure() {
  open.value = false;
  stripOpen.value = false;
  settingsTabRequest.value = "profiles";
  app.page = "settings";
}
</script>

<template>
  <template v-if="current && current.kind !== 'simulator'">
    <button ref="anchor" data-help="modem-menu" class="modem-picker small" aria-haspopup="dialog" :aria-expanded="open"
      :title="t('switching.title')" :aria-label="t('switching.title') + ' · ' + label(current)"
      @click="error = ''; open = !open">
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
        <path d="M1 8h2l2-5 3 10 3-9 2 4h2" stroke-linejoin="round" />
      </svg>
      <span>{{ shortLabel(current) }}</span>
      <span aria-hidden="true">▾</span>
    </button>
    <Popover :open="open" :anchor="anchor" :label="t('switching.title')" @close="open = false">
      <div data-help="modem-menu" class="modem-panel">
        <strong>{{ label(current) }} · {{ activeProfile?.callsign }}</strong>
        <div class="muted">{{ address(current) }} · {{ modemLabel }}</div>
        <ModemFeatures />
        <strong class="section-title">{{ t("switching.title") }}</strong>
        <p v-if="stationSwitchBlocked" class="warn" role="status">{{ t("switching.busy") }}</p>
        <p v-else-if="encrypted && alternatives.some(isPairedModem)" class="warn">{{ t("switching.encrypted") }}</p>
        <p v-else class="muted">{{ t("switching.history") }}</p>
        <button v-for="m in alternatives" :key="JSON.stringify(m)" class="choice"
          v-needs="'switchModem'" :disabled="stationSwitchBlocked || working || (encrypted && isPairedModem(m))" @click="choose(m)">
          <b>{{ label(m) }}</b><span class="mono small">{{ address(m) }}</span>
        </button>
        <p v-if="alternatives.some(m => m.kind === 'data2g')" class="muted">{{ t("profile.data2gBody") }}</p>
        <p v-if="alternatives.some(m => m.kind === 'varaHf')" class="muted">{{ t("profile.varaHfBody") }}</p>
        <p v-if="alternatives.some(m => m.kind === 'xara')" class="muted">{{ t("profile.xaraBody") }}</p>
        <p v-if="alternatives.some(m => m.kind === 'aether')" class="muted">{{ t("profile.aetherBody") }}</p>
        <button class="quiet" @click="configure">{{ t("switching.configure") }}</button>
        <p v-if="error" class="err" role="alert">{{ error }}</p>
      </div>
    </Popover>
  </template>
</template>

<style scoped>
.modem-picker, .choice { display: inline-flex; align-items: center; gap: 6px; }
.modem-picker { border-radius: 999px; height: 32px; white-space: nowrap; }
.modem-panel { display: grid; gap: 8px; padding: 6px; width: min(302px, 80vw); }
.modem-panel p { margin: 0; }
.section-title { border-top: 1px solid var(--border); padding-top: 10px; }
.choice { justify-content: space-between; flex-wrap: wrap; text-align: left; }
.choice span { overflow-wrap: anywhere; }
@media (max-width: 1020px) { .modem-picker svg { display: none; } }
@media (max-width: 760px) { .modem-picker { padding: 0 4px; } }
</style>

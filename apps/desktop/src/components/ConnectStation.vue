<script setup lang="ts">
// "Connect to a station": pairs this computer with another station by its code,
// lists the stations it is paired with, and puts one on the screen. On the
// first page (`brief`: only the pairing) and in Settings → Remote access.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import { stationSwitchBlocked } from "../store";
import type { KnownStation } from "../viewer";
import { forgetStationOf, linkUp, otherStation, pairWith, setStationAddress, showStation, stopPairingWith, viewer } from "../viewerState";

const props = defineProps<{ brief?: boolean }>();
const { t } = useI18n();
const error = ref("");
const { busy, run } = useBusy();
const act = (step: () => Promise<string>) =>
  run(async () => {
    error.value = "";
    error.value = await step();
  });

const code = ref("");
const name = ref("");
watch(() => viewer.value?.deviceName, (n) => (name.value ||= n ?? ""), { immediate: true });
const pairing = ref(false);
async function pair() {
  if (pairing.value || !code.value.trim()) return;
  pairing.value = true;
  error.value = "";
  const done = await pairWith(code.value, name.value);
  pairing.value = false;
  if ("error" in done) {
    error.value = done.error;
    return;
  }
  code.value = "";
  // A link here goes first: the station is on the list, to connect to later.
  if (!stationSwitchBlocked.value || otherStation.value) error.value = await showStation(done.id);
}

const stations = computed(() => (props.brief ? [] : viewer.value?.stations ?? []));
const forgetting = ref<string | null>(null);
const moving = ref<string | null>(null);
const address = ref("");
function move(s: KnownStation) {
  moving.value = s.id;
  address.value = s.hosts[0] ?? "";
}
const saveAddress = (s: KnownStation) =>
  act(async () => {
    const refused = await setStationAddress(s.id, address.value);
    if (!refused) moving.value = null;
    return refused;
  });
function forget(s: KnownStation) {
  forgetting.value = null;
  // The one on the screen goes with it: back to this computer's own first.
  return act(async () => (await forgetStationOf(s.id)) || (viewer.value?.current === s.id ? showStation(null) : ""));
}
const onScreen = (s: KnownStation) => viewer.value?.current === s.id;
const blocked = computed(() => !otherStation.value && stationSwitchBlocked.value);
</script>

<template>
  <section data-help="connect-station" class="card stack connect-station" aria-labelledby="h-connect-station">
    <h2 id="h-connect-station">{{ t("viewer.title") }}</h2>
    <p class="muted small">{{ t("viewer.body") }}</p>

    <template v-if="otherStation && !brief">
      <p class="now-on">
        {{ t(linkUp ? "viewer.nowOn" : "viewer.notReached", { name: otherStation.name }) }}
        <span class="muted small">{{ t(`remote.levelHint.${otherStation.role}`) }}</span>
      </p>
      <div><button type="button" class="primary back-to-own" :disabled="busy" @click="act(() => showStation(null))">{{ t("viewer.backToOwn") }}</button></div>
    </template>

    <ul v-if="stations.length" class="stations">
      <li v-for="s in stations" :key="s.id" :data-station="s.name">
        <b class="name mono">{{ s.name }}</b>
        <span class="muted small where">{{ s.hosts.join(", ") }}</span>
        <span class="grow"></span>
        <template v-if="forgetting === s.id">
          <p class="wide confirm small" role="alert">{{ t("viewer.forgetQuestion", { name: s.name }) }}</p>
          <button type="button" class="danger forget-yes" :disabled="busy" @click="forget(s)">{{ t("viewer.forget") }}</button>
          <button type="button" @click="forgetting = null">{{ t("settings.cancel") }}</button>
        </template>
        <form v-else-if="moving === s.id" class="wide address" @submit.prevent="saveAddress(s)">
          <label class="stack grow">
            <span class="small">{{ t("viewer.newAddress") }}</span>
            <input v-model="address" class="station-address mono" maxlength="260" autocomplete="off" spellcheck="false" />
          </label>
          <button type="submit" class="address-save" :disabled="busy || !address.trim()">{{ t("viewer.saveAddress") }}</button>
          <button type="button" @click="moving = null">{{ t("settings.cancel") }}</button>
        </form>
        <template v-else>
          <span v-if="onScreen(s)" class="ok small">{{ t("viewer.onScreen") }}</span>
          <button v-else type="button" class="show-station" :disabled="busy || blocked" @click="act(() => showStation(s.id))">{{ t("viewer.connect") }}</button>
          <button type="button" class="quiet change-address" :aria-label="t('viewer.addressOf', { name: s.name })" @click="move(s)">{{ t("viewer.address") }}</button>
          <button type="button" class="quiet forget" :aria-label="t('viewer.forgetAria', { name: s.name })" @click="forgetting = s.id">{{ t("viewer.forget") }}</button>
        </template>
      </li>
    </ul>
    <p v-if="blocked" class="warn small" role="status">{{ t("switching.busy") }}</p>

    <form class="stack pair-form" @submit.prevent="pair">
      <p class="small">{{ t("viewer.how") }}</p>
      <label class="stack">
        <span>{{ t("viewer.code") }}</span>
        <textarea v-model="code" class="station-code mono" rows="3" maxlength="8000" autocomplete="off" spellcheck="false" :disabled="pairing"></textarea>
      </label>
      <label class="stack">
        <span>{{ t("viewer.deviceName") }}</span>
        <input v-model="name" class="device-name" maxlength="40" autocomplete="off" :disabled="pairing" />
      </label>
      <p v-if="pairing" class="waiting" role="status">{{ t("viewer.waiting", { name }) }}</p>
      <div class="buttons">
        <button v-if="!pairing" type="submit" class="pair-station" :class="{ primary: !otherStation }" :disabled="busy || !code.trim() || !name.trim()">{{ t("viewer.pair") }}</button>
        <button v-else type="button" class="pair-cancel" @click="stopPairingWith">{{ t("settings.cancel") }}</button>
      </div>
    </form>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
.stations { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
.stations li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: 6px 8px; border-radius: 8px; background: var(--raised); }
.name, .where { overflow-wrap: anywhere; }
.wide { flex-basis: 100%; margin: 0; }
.confirm { color: var(--warning); }
.address { display: flex; align-items: end; gap: var(--space); }
.station-code { width: 100%; resize: vertical; overflow-wrap: anywhere; }
.device-name { max-width: 24em; }
.now-on { display: grid; gap: 2px; margin: 0; }
.buttons { display: flex; flex-wrap: wrap; gap: var(--space); }
</style>

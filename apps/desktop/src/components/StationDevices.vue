<script setup lang="ts">
// The devices paired with the other station on this screen, for a device that
// may change its settings: a lost one can be removed from here.
import { onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import type { RemoteDevice } from "../remote";
import { otherStation, removeStationDevice, stationDevices } from "../viewerState";

const { t } = useI18n();
const devices = ref<RemoteDevice[] | null>(null);
const error = ref("");
const confirming = ref<string | null>(null);
async function load() {
  try {
    devices.value = await stationDevices();
  } catch (e) {
    error.value = describeError(e);
  }
}
onMounted(load);
async function remove(d: RemoteDevice) {
  confirming.value = null;
  error.value = await removeStationDevice(d.id);
  if (!error.value) await load();
}
</script>

<template>
  <section data-help="remote-devices" class="card stack station-devices" aria-labelledby="h-station-devices">
    <h2 id="h-station-devices">{{ t("viewer.devicesOf", { name: otherStation?.name ?? "" }) }}</h2>
    <ul v-if="devices?.length" class="devices">
      <li v-for="d in devices" :key="d.id" :data-device="d.name">
        <b class="name">{{ d.name }}</b><span class="muted small">{{ t(`remote.level.${d.role}`) }}</span>
        <span class="grow"></span>
        <template v-if="confirming === d.id">
          <p class="confirm small" role="alert">{{ t("remote.removeQuestion", { name: d.name }) }}</p>
          <button type="button" class="danger remove-yes" @click="remove(d)">{{ t("remote.remove") }}</button>
          <button type="button" @click="confirming = null">{{ t("settings.cancel") }}</button>
        </template>
        <button v-else type="button" class="quiet remove" :aria-label="t('remote.removeAria', { name: d.name })" @click="confirming = d.id">{{ t("remote.remove") }}</button>
      </li>
    </ul>
    <p class="muted small">{{ t("viewer.pairAtStation") }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
.devices { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
.devices li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: 6px 8px; border-radius: 8px; background: var(--raised); }
.name { overflow-wrap: anywhere; }
.confirm { flex-basis: 100%; margin: 0; color: var(--warning); }
</style>

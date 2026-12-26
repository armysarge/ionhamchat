<script setup lang="ts">
// Settings → Remote access: this station used from another device over an
// encrypted connection. Off until switched on. It pairs devices with a QR
// code or its text, lists them, changes their level and removes them.
import { computed, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { REMOTE_PORT, REMOTE_ROLES, qrPath, timeLeft, validPort, type RemoteDevice, type RemoteRole } from "../remote";
import { pairDevice, remote, removeDevice, setDeviceRole, setRemote, stopPairing } from "../remoteState";
import { useBusy } from "../busy";
import { linkUp, otherStation } from "../viewerState";
import ConnectStation from "./ConnectStation.vue";
import StationDevices from "./StationDevices.vue";
import Switch from "./Switch.vue";

const { t } = useI18n();
const error = ref("");
const { busy, run } = useBusy();
const act = (step: () => Promise<string>) =>
  run(async () => {
    error.value = "";
    error.value = await step();
  });

const port = ref(REMOTE_PORT.default);
watch(() => remote.value?.port, (n) => (port.value = n ?? REMOTE_PORT.default), { immediate: true });

async function toggle(e: Event) {
  const input = e.target as HTMLInputElement;
  const on = input.checked;
  await act(() => setRemote(on, remote.value?.port ?? REMOTE_PORT.default));
  // Refused: the switch shows what is so.
  if (error.value) input.checked = !on;
}
function savePort() {
  if (!validPort(port.value)) {
    error.value = t("remote.portRange", { min: REMOTE_PORT.min, max: REMOTE_PORT.max });
    return;
  }
  void act(() => setRemote(remote.value?.on ?? false, port.value));
}

const code = computed(() => remote.value?.code ?? null);
const qr = computed(() => (code.value?.qr.length ? qrPath(code.value.qr) : null));
const now = ref(Date.now());
const clock = setInterval(() => (now.value = Date.now()), 1000);
onUnmounted(() => clearInterval(clock));

const copied = ref(false);
watch(code, () => (copied.value = false));
async function copy() {
  error.value = "";
  try {
    await navigator.clipboard.writeText(code.value?.text ?? "");
    copied.value = true;
  } catch {
    error.value = t("remote.copyFailed");
  }
}

const confirming = ref<string | null>(null);
const remove = (d: RemoteDevice) => {
  confirming.value = null;
  return act(() => removeDevice(d.id));
};
const pickRole = (d: RemoteDevice, e: Event) => act(() => setDeviceRole(d.id, (e.target as HTMLSelectElement).value as RemoteRole));
const isConnected = (d: RemoteDevice) => remote.value?.connected.includes(d.id) ?? false;
const last = (d: RemoteDevice) => (d.lastUtc ? t("remote.last", { time: new Date(d.lastUtc).toLocaleString() }) : t("remote.never"));
</script>

<template>
  <!-- While another station is on the screen, only that one: this computer's own service goes on by itself. -->
  <ConnectStation v-if="otherStation" />
  <StationDevices v-if="otherStation?.role === 'settings' && linkUp" />
  <template v-if="!otherStation">
  <section data-help="remote" class="card stack remote-access" aria-labelledby="h-remote">
    <h2 id="h-remote">{{ t("remote.title") }}</h2>
    <p class="muted small">{{ t("remote.body") }}</p>
    <label class="switch-row">
      <span>{{ t("remote.on") }}</span>
      <Switch input-class="remote-on" :checked="remote?.on ?? false" :disabled="!remote || busy" @change="toggle" />
    </label>
    <p class="muted small">{{ t("remote.reach") }}</p>
    <p class="muted small">{{ t("remote.licence") }}</p>
    <label class="stack">
      <span>{{ t("remote.port") }}</span>
      <input v-model.number="port" class="remote-port mono" type="number" :min="REMOTE_PORT.min" :max="REMOTE_PORT.max" step="1" inputmode="numeric" :disabled="!remote || busy" @change="savePort" />
    </label>
    <p v-if="remote?.on && remote.hosts.length" class="small remote-hosts">{{ t("remote.address") }} <span class="mono">{{ remote.hosts.join(", ") }}</span></p>
    <p v-if="remote?.error" class="err small" role="alert">{{ t("remote.notStarted", { reason: remote.error }) }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>

  <section v-if="remote?.on && !remote.error" data-help="remote-devices" class="card stack remote-devices" aria-labelledby="h-remote-devices">
    <h2 id="h-remote-devices">{{ t("remote.devices") }}</h2>
    <ul v-if="remote.devices.length" class="devices">
      <li v-for="d in remote.devices" :key="d.id" :data-device="d.name">
        <b class="name">{{ d.name }}</b>
        <span :class="['small', isConnected(d) ? 'ok' : 'muted']">{{ isConnected(d) ? t("remote.connected") : last(d) }}</span>
        <span class="grow"></span>
        <template v-if="confirming === d.id">
          <p class="confirm small" role="alert">{{ t("remote.removeQuestion", { name: d.name }) }}</p>
          <button type="button" class="danger remove-yes" :disabled="busy" @click="remove(d)">{{ t("remote.remove") }}</button>
          <button type="button" @click="confirming = null">{{ t("settings.cancel") }}</button>
        </template>
        <template v-else>
          <select class="device-role" :value="d.role" :disabled="busy" :aria-label="t('remote.levelOf', { name: d.name })" @change="pickRole(d, $event)">
            <option v-for="r in REMOTE_ROLES" :key="r" :value="r">{{ t(`remote.level.${r}`) }}</option>
          </select>
          <button type="button" class="quiet remove" :disabled="busy" :aria-label="t('remote.removeAria', { name: d.name })" @click="confirming = d.id">{{ t("remote.remove") }}</button>
        </template>
      </li>
    </ul>
    <p v-else class="muted">{{ t("remote.none") }}</p>
    <template v-if="code">
      <p>{{ t("remote.scan") }}</p>
      <!-- Always black on white: a camera needs that in every theme. -->
      <svg v-if="qr" class="qr" :viewBox="`0 0 ${qr.size} ${qr.size}`" role="img" :aria-label="t('remote.qrAlt')" shape-rendering="crispEdges">
        <rect class="qr-paper" :width="qr.size" :height="qr.size" />
        <path class="qr-ink" :d="qr.path" />
      </svg>
      <p class="muted small">{{ t("remote.codeEnds", { time: timeLeft(code.endsUtc, now) }) }}</p>
      <div class="row buttons">
        <button type="button" class="copy-code" @click="copy">{{ t(copied ? "remote.copied" : "remote.copy") }}</button>
        <button type="button" class="stop-pairing" :disabled="busy" @click="act(stopPairing)">{{ t("remote.stop") }}</button>
      </div>
      <p class="warn small">{{ t("remote.secret") }}</p>
    </template>
    <div v-else><button type="button" class="primary pair-device" :disabled="busy" @click="act(pairDevice)">{{ t("remote.pair") }}</button></div>
  </section>
  <ConnectStation />
  </template>
</template>

<style scoped>
.remote-port { width: 8em; }
.remote-hosts { overflow-wrap: anywhere; }
.devices { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
.devices li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: 6px 8px; border-radius: 8px; background: var(--raised); }
.name { overflow-wrap: anywhere; }
.confirm { flex-basis: 100%; margin: 0; color: var(--warning); }
.qr-paper { fill: var(--qr-paper); }
.qr-ink { fill: var(--qr-ink); }
.qr { width: min(260px, 100%); border-radius: 8px; justify-self: start; }
.buttons { display: flex; flex-wrap: wrap; gap: var(--space); }
</style>

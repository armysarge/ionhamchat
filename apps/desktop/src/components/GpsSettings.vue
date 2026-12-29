<script setup lang="ts">
// Settings → GPS: a receiver that keeps the station's locator right. Off by
// default. The exact position is only shown here; everything else uses the
// locator. The core never opens a port that was not picked, nor the radio's.
import { computed, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError, wrongField } from "../api";
import type { GpsSource } from "../bindings/GpsSource";
import { activeProfile, setGps, setGpsOn, snapshot } from "../store";
import { changeSwitch } from "../switchChange";
import Switch from "./Switch.vue";

const { t } = useI18n();
const KINDS = ["serial", "gpsd", "network"] as const satisfies readonly GpsSource["kind"][];
const BAUDS = [4800, 9600, 19200, 38400, 57600, 115200];
const LENGTHS = [4, 6, 8] as const;
const gps = computed(() => snapshot.value?.gps ?? null);

const form = reactive({ kind: "serial" as GpsSource["kind"], serial: "", baud: 9600, gpsdHost: "127.0.0.1", gpsdPort: 2947 as number | "", host: "", port: 10110 as number | "", chars: 6 });
watch(
  () => JSON.stringify([gps.value?.source, gps.value?.chars]),
  () => {
    if (!gps.value) return;
    const s = gps.value.source;
    form.kind = s.kind;
    form.chars = gps.value.chars;
    if (s.kind === "serial") [form.serial, form.baud] = [s.port, s.baud];
    if (s.kind === "gpsd") [form.gpsdHost, form.gpsdPort] = [s.host, s.port];
    if (s.kind === "network") [form.host, form.port] = [s.host, s.port];
  },
  { immediate: true },
);

const ports = ref<string[]>([]);
async function loadPorts() {
  try {
    const r = await call({ type: "serialPorts" });
    if (r.type === "serialPorts") ports.value = r.ports;
  } catch {
    // It can still be typed.
  }
}
void loadPorts();

const error = ref("");
const saved = ref(false);
const busy = ref(false);
async function save() {
  error.value = "";
  saved.value = false;
  const port = Number(form.kind === "gpsd" ? form.gpsdPort : form.port);
  if (form.kind === "serial" && !form.serial.trim()) {
    error.value = t("gps.noPort");
    return;
  }
  if (form.kind !== "serial" && (!Number.isInteger(port) || port < 1 || port > 65535)) {
    error.value = t("logging.portRange");
    return;
  }
  const source: GpsSource =
    form.kind === "serial" ? { kind: "serial", port: form.serial.trim(), baud: form.baud } : { kind: form.kind, host: (form.kind === "gpsd" ? form.gpsdHost : form.host).trim(), port };
  busy.value = true;
  try {
    await setGps(source, form.chars);
    saved.value = true;
  } catch (e) {
    error.value = wrongField(e, "host") ? t("logging.hostWrong") : describeError(e);
  } finally {
    busy.value = false;
  }
}
async function toggle(e: Event) {
  const err = await changeSwitch(e, setGpsOn);
  error.value = err ? describeError(err) : "";
}

// The age of the position, which only matters once it is not fresh.
const now = ref(Date.now());
let clock: ReturnType<typeof setInterval> | undefined;
onMounted(() => (clock = setInterval(() => (now.value = Date.now()), 1000)));
onUnmounted(() => clearInterval(clock));
const age = computed(() => {
  const s = Math.max(0, Math.floor((now.value - Date.parse(gps.value?.atUtc ?? "")) / 1000));
  if (s < 60) return t("heard.age.s", { n: s });
  if (s < 3600) return t("heard.age.min", { n: Math.floor(s / 60) });
  return s < 86400 ? t("heard.age.h", { n: Math.floor(s / 3600) }) : t("heard.age.d", { n: Math.floor(s / 86400) });
});
const place = computed(() => {
  const g = gps.value;
  if (g?.lat == null || g.lon == null) return "";
  return `${Math.abs(g.lat).toFixed(5)}° ${g.lat < 0 ? "S" : "N"}, ${Math.abs(g.lon).toFixed(5)}° ${g.lon < 0 ? "W" : "E"}`;
});
const state = computed(() => {
  const g = gps.value;
  if (!g || g.state === "off") return "";
  if (g.state === "problem" && g.problem) return t(`gps.problem.${g.problem}`) + (g.detail ? ` ${g.detail}` : "");
  return t(`gps.state.${g.state === "searching" && g.locator ? "lost" : g.state}`);
});
</script>

<template>
  <section v-if="gps" data-help="gps" class="card stack gps" aria-labelledby="h-gps">
    <h2 id="h-gps">{{ t("gps.title") }}</h2>
    <p class="muted small">{{ t("gps.what") }}</p>
    <label class="switch-row">
      <span>{{ t("gps.switch") }}</span>
      <Switch v-needs="'setGpsOn'" input-class="gps-on" :checked="gps.on" @change="toggle" />
    </label>
    <template v-if="gps.on">
      <p :class="['small', 'gps-state', gps.state === 'fix' ? 'ok' : gps.state === 'problem' ? 'err' : 'warn']" role="status">{{ state }}</p>
      <dl>
        <template v-if="place">
          <dt>{{ t("gps.position") }}</dt>
          <dd><span class="mono gps-place">{{ place }}</span> <span class="muted small">{{ age }}</span></dd>
        </template>
        <dt>{{ t("gps.locator") }}</dt>
        <dd class="gps-locator"><span class="mono">{{ gps.locator ?? activeProfile?.grid ?? "" }}</span> <span v-if="!gps.locator" class="muted small">{{ t(activeProfile?.grid ? "gps.typed" : "gps.none") }}</span></dd>
      </dl>
    </template>
    <p v-if="place" class="muted small">{{ t("gps.private") }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>
  <section v-if="gps" data-help="gps" class="card stack gps-source" aria-labelledby="h-gps-source">
    <h2 id="h-gps-source">{{ t("gps.receiver") }}</h2>
    <form v-needs="'setGps'" class="stack" @submit.prevent="save" @input="saved = false">
      <label class="stack">
        <span>{{ t("gps.source") }}</span>
        <select v-model="form.kind" class="gps-kind">
          <option v-for="k in KINDS" :key="k" :value="k">{{ t(`gps.kind.${k}`) }}</option>
        </select>
      </label>
      <p class="muted small">{{ t(`gps.kindHint.${form.kind}`) }}</p>
      <div v-if="form.kind === 'serial'" class="pair">
        <label>{{ t("gps.serialPort") }}
          <input v-model="form.serial" class="mono gps-port" list="gps-ports" autocomplete="off" spellcheck="false" @focus="loadPorts" />
        </label>
        <label>{{ t("gps.speed") }}
          <select v-model.number="form.baud" class="gps-baud"><option v-for="b in BAUDS" :key="b" :value="b">{{ b }}</option></select>
        </label>
      </div>
      <datalist id="gps-ports"><option v-for="p in ports" :key="p" :value="p" /></datalist>
      <div v-if="form.kind === 'gpsd'" class="pair">
        <label>{{ t("logging.host") }} <input v-model="form.gpsdHost" class="mono" maxlength="45" autocomplete="off" spellcheck="false" /></label>
        <label>{{ t("logging.port") }} <input v-model.number="form.gpsdPort" class="mono" type="number" min="1" max="65535" /></label>
      </div>
      <div v-if="form.kind === 'network'" class="pair">
        <label>{{ t("logging.host") }} <input v-model="form.host" class="mono gps-host" maxlength="45" placeholder="192.168.1.20" autocomplete="off" spellcheck="false" /></label>
        <label>{{ t("logging.port") }} <input v-model.number="form.port" class="mono" type="number" min="1" max="65535" /></label>
      </div>
      <label class="stack">
        <span>{{ t("gps.exact") }}</span>
        <select v-model.number="form.chars" class="gps-chars">
          <option v-for="n in LENGTHS" :key="n" :value="n">{{ t(`gps.chars.${n}`) }}</option>
        </select>
      </label>
      <p class="muted small">{{ t("gps.exactHint") }}</p>
      <div class="row">
        <button type="submit" class="primary gps-save" :disabled="busy">{{ t("gps.save") }}</button>
        <span class="small ok" role="status">{{ saved ? t("gps.saved") : "" }}</span>
      </div>
    </form>
  </section>
</template>

<style scoped>
dl { display: grid; grid-template-columns: auto 1fr; gap: 4px var(--space); margin: 0; }
dt { color: var(--text-2); }
dd { margin: 0; min-width: 0; overflow-wrap: anywhere; }
.pair { display: grid; grid-template-columns: 2fr 1fr; gap: var(--space); }
.pair :is(input, select) { width: 100%; min-width: 0; }
</style>

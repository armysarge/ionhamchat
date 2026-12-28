<script setup lang="ts">
// Settings → Logging: when a contact's record is finished, and where finished
// contacts go: programs on this computer or the own network, and an ADIF file.
// Nothing goes anywhere until a place is added. The same with every modem.
import { save } from "@tauri-apps/plugin-dialog";
import { computed, reactive, ref } from "vue";
import { useI18n } from "vue-i18n";
import { describeError, wrongField } from "../api";
import type { LogFormat } from "../bindings/LogFormat";
import type { LogTarget } from "../bindings/LogTarget";
import { placeName, USUAL_PORT } from "../logSend";
import { changeSwitch } from "../switchChange";
import { deleteLogTarget, saveLogFile, saveLogProgram, setFinaliseOnDisconnect, setLogTarget, snapshot, testLogTarget } from "../store";
import Switch from "./Switch.vue";

const { t } = useI18n();
const FORMATS = ["adif", "wsjtx"] as const satisfies readonly LogFormat[];
const targets = computed(() => snapshot.value?.logTargets ?? []);
const error = ref("");
const finaliseError = ref("");
const busy = ref(false);
/** What the last test of each place said. */
const tested = reactive<Record<string, { ok: boolean; text: string }>>({});

const form = reactive({ format: "adif" as LogFormat, host: "127.0.0.1", port: USUAL_PORT.adif as number | "" });
function pickFormat() {
  if (form.port === "" || Object.values(USUAL_PORT).includes(form.port)) form.port = USUAL_PORT[form.format];
}

async function act(step: () => Promise<unknown>) {
  error.value = "";
  busy.value = true;
  try {
    await step();
  } catch (e) {
    error.value = wrongField(e, "host") ? t("logging.hostWrong") : describeError(e);
  } finally {
    busy.value = false;
  }
}
async function changeFinalise(e: Event) {
  const err = await changeSwitch(e, setFinaliseOnDisconnect);
  finaliseError.value = err ? describeError(err) : "";
}
async function toggle(target: LogTarget, e: Event) {
  const err = await changeSwitch(e, (on) => setLogTarget(target.id, on));
  error.value = err ? describeError(err) : "";
}
function addProgram() {
  const port = Number(form.port);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    error.value = t("logging.portRange");
    return;
  }
  return act(() => saveLogProgram(form.format, form.host.trim(), port));
}
const addFile = () =>
  act(async () => {
    const path = await save({ defaultPath: "ionhamchat-log.adi", filters: [{ name: "ADIF", extensions: ["adi", "adif"] }] });
    if (path) await saveLogFile(path);
  });
const test = (target: LogTarget) =>
  act(async () => {
    delete tested[target.id];
    const { failure, detail } = await testLogTarget(target.id);
    const ok = target.place.kind === "file" ? "logging.testFile" : "logging.testProgram";
    tested[target.id] = { ok: !failure, text: failure ? t(`logging.failure.${failure}`) + (detail ? ` ${detail}` : "") : t(ok) };
  });
</script>

<template>
  <section data-help="auto-log" class="card stack" aria-labelledby="h-finish">
    <h2 id="h-finish">{{ t("logbook.title") }}</h2>
    <label class="switch-row">
      <span>{{ t("logbook.finaliseOnDisconnect") }}</span>
      <Switch v-needs="'setFinaliseOnDisconnect'" input-class="finalise-on-disconnect" :checked="snapshot?.finaliseOnDisconnect ?? false" @change="changeFinalise" />
    </label>
    <p class="muted small">{{ t("logbook.finaliseNote") }}</p>
    <p v-if="finaliseError" class="err small" role="alert">{{ finaliseError }}</p>
  </section>
  <section data-help="logging" class="card stack logging" aria-labelledby="h-logging">
    <h2 id="h-logging">{{ t("logging.title") }}</h2>
    <p class="muted small">{{ t("logging.what") }}</p>
    <p class="muted small">{{ t("logging.noAnswer") }}</p>
    <ul v-if="targets.length" class="places">
      <li v-for="x in targets" :key="x.id" :data-place="placeName(x)">
        <div class="place">
          <span class="what">
            <span>{{ t(x.place.kind === "file" ? "logging.file" : `logging.format.${x.place.format}`) }}</span>
            <span class="mono small muted where" :title="x.place.kind === 'file' ? x.place.path : undefined">{{ placeName(x) }}</span>
          </span>
          <button v-needs="'testLogTarget'" class="quiet small test-place" :disabled="busy" @click="test(x)">{{ t("logging.test") }}</button>
          <button v-needs="'deleteLogTarget'" class="quiet small remove-place" :disabled="busy" :aria-label="t('logging.removeAria', { name: placeName(x) })" @click="act(() => deleteLogTarget(x.id))">{{ t("logging.remove") }}</button>
          <Switch v-needs="'setLogTarget'" input-class="place-on" :aria-label="t('logging.onAria', { name: placeName(x) })" :checked="x.on" @change="toggle(x, $event)" />
        </div>
        <p v-if="tested[x.id]" :class="['small', tested[x.id]!.ok ? 'ok' : 'err']" role="status">{{ tested[x.id]!.text }}</p>
      </li>
    </ul>
    <p v-else class="muted">{{ t("logging.none") }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
    <form v-needs="'saveLogProgram'" class="stack add-program" @submit.prevent="addProgram">
      <h3>{{ t("logging.addProgram") }}</h3>
      <label class="stack">
        <span>{{ t("logging.sendAs") }}</span>
        <select v-model="form.format" class="log-format" @change="pickFormat">
          <option v-for="f in FORMATS" :key="f" :value="f">{{ t(`logging.format.${f}`) }}</option>
        </select>
      </label>
      <p class="muted small">{{ t(`logging.formatHint.${form.format}`) }}</p>
      <div class="address">
        <label>{{ t("logging.host") }} <input v-model="form.host" class="mono log-host" maxlength="45" autocomplete="off" spellcheck="false" /></label>
        <label>{{ t("logging.port") }} <input v-model.number="form.port" class="mono log-port" type="number" min="1" max="65535" /></label>
      </div>
      <p class="muted small">{{ t("logging.hostHint") }}</p>
      <div><button type="submit" class="add-log-program" :disabled="busy">{{ t("logging.add") }}</button></div>
    </form>
    <div class="stack">
      <h3>{{ t("logging.addFile") }}</h3>
      <p class="muted small">{{ t("logging.fileHint") }}</p>
      <div><button v-needs="'saveLogFile'" class="add-log-file" :disabled="busy" @click="addFile">{{ t("logging.chooseFile") }}</button></div>
    </div>
  </section>
</template>

<style scoped>
.places { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--space); }
.places li { border-bottom: 1px solid var(--border); padding-bottom: var(--space); }
.place { display: flex; flex-wrap: wrap; gap: var(--space); align-items: center; }
.what { flex: 1 1 12em; min-width: 0; display: grid; }
.where { overflow-wrap: anywhere; }
h3 { margin: 0; font-size: calc(14px * var(--font-scale)); }
.address { display: grid; grid-template-columns: 2fr 1fr; gap: var(--space); }
.address input { width: 100%; min-width: 0; }
</style>

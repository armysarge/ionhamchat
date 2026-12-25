<script setup lang="ts">
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError } from "../api";
import { activeProfile } from "../store";
import type { ModemLaunch } from "../bindings/ModemLaunch";

const { t } = useI18n();
const available = ref(false);
const enabled = ref(false);
const executable = ref("");
const args = ref("");
const saving = ref(false);
const saved = ref(false);
const error = ref("");
const selected = () => {
  const p = activeProfile.value;
  return p ? JSON.stringify([p.id, p.modem]) : "";
};

function populate(launch: ModemLaunch | null) {
  enabled.value = launch !== null;
  executable.value = launch?.executable ?? "";
  args.value = launch?.args.join("\n") ?? "";
}

watch(selected, async (key) => {
  available.value = false;
  saved.value = false;
  error.value = "";
  const p = activeProfile.value;
  if (!p || p.modem.kind === "builtIn" || p.modem.kind === "simulator") return;
  try {
    const result = await call({ type: "getModemLaunch", id: p.id, modem: p.modem });
    if (selected() !== key || result.type !== "modemLaunch") return;
    available.value = result.available;
    populate(result.launch);
  } catch (e) {
    if (selected() === key) error.value = describeError(e);
  }
}, { immediate: true });

async function browse() {
  const key = selected();
  try {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({ multiple: false });
    if (selected() === key && typeof picked === "string") executable.value = picked;
  } catch (e) {
    if (selected() === key) error.value = describeError(e);
  }
}

async function save() {
  const p = activeProfile.value;
  if (!p || saving.value) return;
  const key = selected();
  saving.value = true;
  saved.value = false;
  error.value = "";
  try {
    const launch = enabled.value ? {
      executable: executable.value,
      args: args.value.split(/\r?\n/).filter(line => line.length > 0),
    } : null;
    const result = await call({ type: "setModemLaunch", id: p.id, modem: p.modem, launch });
    if (selected() !== key || result.type !== "modemLaunch") return;
    populate(result.launch);
    saved.value = true;
  } catch (e) {
    if (selected() === key) error.value = describeError(e);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <section data-help="modem-launch" v-if="available || error" class="card stack" aria-labelledby="modem-launch-title">
    <h2 id="modem-launch-title">{{ t("modemLaunch.title") }}</h2>
    <form v-if="available" class="stack" @submit.prevent="save" @input="saved = false">
      <label class="switch-row">
        <span>{{ t("modemLaunch.enable") }}</span>
        <input v-model="enabled" type="checkbox" />
      </label>
      <template v-if="enabled">
        <label class="stack">
          <span class="label">{{ t("modemLaunch.executable") }}</span>
          <input v-model="executable" required />
        </label>
        <div><button type="button" class="quiet" @click="browse">{{ t("modemLaunch.browse") }}</button></div>
        <label class="stack">
          <span class="label">{{ t("modemLaunch.arguments") }}</span>
          <textarea v-model="args" rows="4" />
          <span class="small muted">{{ t("modemLaunch.argumentsHint") }}</span>
        </label>
      </template>
      <p class="small muted">{{ t("modemLaunch.hint") }}</p>
      <div><button type="submit" :disabled="saving">{{ t("modemLaunch.save") }}</button></div>
    </form>
    <p v-if="error" class="err" role="alert">{{ error }}</p>
    <p v-else-if="saved" class="ok small" role="status">{{ t("modemLaunch.saved") }}</p>
  </section>
</template>

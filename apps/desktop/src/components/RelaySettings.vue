<script setup lang="ts">
// Settings → Relay (relay/1): whether this station carries messages for
// others, for whom, whether each one waits for the operator, and how many.
// Off by default. It works with every modem: it only uses the link.
import { onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { RelayPolicy } from "../bindings/RelayPolicy";
import { RELAY_HELD_MAX, RELAY_WHO } from "../relay";
import { activeProfile, relay, reloadRelay, setRelaySettings, snapshot } from "../store";
import Switch from "./Switch.vue";

const { t } = useI18n();
const error = ref("");
const held = ref(RELAY_HELD_MAX);
onMounted(reloadRelay);
watch(() => relay.settings?.maxHeld, (n) => (held.value = n ?? RELAY_HELD_MAX), { immediate: true });

async function save(change: Partial<RelayPolicy>, input?: HTMLInputElement) {
  if (!relay.settings) return;
  error.value = await setRelaySettings({ ...relay.settings, ...change });
  // A refused change puts the switch back.
  if (error.value && input) input.checked = !input.checked;
}
const toggle = (k: "on" | "ask", e: Event) => {
  const input = e.target as HTMLInputElement;
  return save({ [k]: input.checked }, input);
};
const pickWho = (e: Event) => save({ who: (e.target as HTMLSelectElement).value as RelayPolicy["who"] });
function saveHeld() {
  const n = Math.round(Number(held.value));
  if (!Number.isFinite(n) || n < 1 || n > RELAY_HELD_MAX) {
    error.value = t("relay.settings.heldRange", { max: RELAY_HELD_MAX });
    return;
  }
  void save({ maxHeld: n });
}
</script>

<template>
  <section data-help="relay-settings" class="card stack relay-settings" aria-labelledby="h-relay">
    <h2 id="h-relay">{{ t("relay.settings.title") }}</h2>
    <p class="muted small">{{ t("relay.settings.body") }}</p>
    <p v-if="!activeProfile" class="muted">{{ t("relay.settings.noStation") }}</p>
    <template v-else>
      <label class="switch-row">
        <span>{{ t("relay.settings.on") }}</span>
        <Switch input-class="relay-on" :checked="relay.settings?.on ?? false" :disabled="!relay.settings" @change="toggle('on', $event)" />
      </label>
      <p v-if="relay.settings?.on && snapshot?.receiveOnly" class="warn small">{{ t("relay.settings.receiveOnly") }}</p>
      <label class="stack">
        <span>{{ t("relay.settings.who") }}</span>
        <select class="relay-who" :value="relay.settings?.who ?? 'favourites'" :disabled="!relay.settings" @change="pickWho">
          <option v-for="w in RELAY_WHO" :key="w" :value="w">{{ t(`relay.settings.whoIs.${w}`) }}</option>
        </select>
      </label>
      <label class="switch-row">
        <span>{{ t("relay.settings.ask") }}</span>
        <Switch input-class="relay-ask" :checked="relay.settings?.ask ?? true" :disabled="!relay.settings" @change="toggle('ask', $event)" />
      </label>
      <p :class="['small', relay.settings?.ask === false ? 'warn' : 'muted']">{{ t(relay.settings?.ask === false ? "relay.settings.askOff" : "relay.settings.askHint") }}</p>
      <label class="stack held">
        <span>{{ t("relay.settings.held") }}</span>
        <input v-model.number="held" class="relay-held" type="number" min="1" :max="RELAY_HELD_MAX" step="1" inputmode="numeric" :disabled="!relay.settings" @change="saveHeld" />
      </label>
      <p class="muted small">{{ t("relay.settings.rules") }}</p>
      <p v-if="error" class="err small" role="alert">{{ error }}</p>
    </template>
  </section>
</template>

<style scoped>
.relay-who { max-width: 24em; }
.relay-held { width: 7em; }
</style>

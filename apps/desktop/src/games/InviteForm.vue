<script setup lang="ts">
import { computed, ref } from "vue";
import { call, describeError } from "../api";
import { t } from "../i18n";
import { activeProfile, chat, discovery, session, snapshot } from "../store";
import { OFFERED, randomFleet, wire, type Kind, type Row } from "./rules";

const props = defineProps<{ fixedPeer?: string; disabled?: boolean }>();
const emit = defineEmits<{ invited: [row: Row]; busy: [value: boolean] }>();
const stationId = activeProfile.value?.id;
const peer = ref(chat.open || session.value?.peer || "");
const kind = ref<Kind>("T");
const busy = ref(false);
const error = ref("");
const candidates = computed(() => [
  ...new Set([...chat.conversations.map((c) => c.peer), ...discovery.heard.map((h) => h.callsign)]),
]);
const readOnly = computed(
  () => snapshot.value?.receiveOnlyPending || (snapshot.value?.receiveOnly ?? activeProfile.value?.receiveOnly),
);
const disabled = computed(
  () =>
    props.disabled ||
    busy.value ||
    readOnly.value ||
    !stationId ||
    stationId !== activeProfile.value?.id ||
    (props.fixedPeer !== undefined && props.fixedPeer !== chat.open),
);

async function invite() {
  if (disabled.value) return;
  const raw = (props.fixedPeer ?? peer.value).trim();
  const to = raw.toUpperCase();
  if (
    !/^[A-Za-z0-9/-]{1,15}$/.test(raw) ||
    !/[A-Z0-9]/.test(to) ||
    to === activeProfile.value?.callsign.toUpperCase()
  ) {
    error.value = t("games.invalid");
    return;
  }
  error.value = "";
  busy.value = true;
  emit("busy", true);
  try {
    const id = Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("");
    if (kind.value === "B")
      localStorage.setItem(JSON.stringify(["MCG1", stationId, to, id]), JSON.stringify(randomFleet()));
    const reply = await call({ type: "sendChat", peer: to, text: wire(id, 0, "I" + kind.value) });
    if (reply.type === "message" && activeProfile.value?.id === stationId) emit("invited", reply);
  } catch (e) {
    error.value = describeError(e);
  } finally {
    busy.value = false;
    emit("busy", false);
  }
}
</script>
<template>
  <form v-needs="'sendChat'" @submit.prevent="invite">
    <template v-if="fixedPeer === undefined">
      <input v-model="peer" :placeholder="t('games.call')" :aria-label="t('games.opponent')" list="players" required />
      <datalist id="players"><option v-for="p in candidates" :key="p" :value="p" /></datalist>
    </template>
    <select v-model="kind" :disabled="busy" :aria-label="t('games.game')">
      <option v-for="k in OFFERED" :key="k" :value="k">{{ t(`games.${k}`) }}</option>
    </select>
    <button class="primary" :disabled="disabled">{{ t("games.invite") }}</button>
  </form>
  <p class="muted">{{ readOnly ? t("games.rx") : t("games.hint") }}</p>
  <p v-if="error" class="err" role="alert">{{ error }}</p>
</template>
<style scoped>
form {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-block: 10px;
}
input {
  max-width: min(12em, 100%);
  text-transform: uppercase;
}
select {
  max-width: 100%;
}
</style>

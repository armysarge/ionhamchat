<script setup lang="ts">
// "Send via a relay" (relay/1), from the composer: the text in the box goes to
// a third station, which holds it and hands it over. The operator picks that
// station and how long it may be held. Nothing is called from here: it leaves
// with the next link to the relay.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { isCallsign } from "../callsignLimit";
import { RELAY_HOURS, RELAY_MAX_BYTES } from "../relay";
import { activeProfile, chat, discovery, sendViaRelay } from "../store";
import Modal from "./Modal.vue";

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ close: []; sent: [] }>();
const { t } = useI18n();

const via = ref("");
const hours = ref<number>(24);
const error = ref("");
const busy = ref(false);
watch(() => props.open, () => (error.value = ""));
// It belongs to one conversation.
watch(() => chat.open, () => emit("close"));

const call = computed(() => via.value.trim().toUpperCase());
const local = computed(() => activeProfile.value?.callsign.toUpperCase() ?? "");
const heard = computed(() => discovery.heard.map((h) => h.callsign).filter((c) => c !== chat.open && c !== local.value));
const bytes = computed(() => new TextEncoder().encode(chat.draft).length);
const third = computed(() => call.value !== chat.open && call.value !== local.value);
const ready = computed(() => isCallsign(via.value) && third.value && !!chat.draft.trim() && bytes.value <= RELAY_MAX_BYTES);

async function submit() {
  if (!ready.value || busy.value) return;
  busy.value = true;
  error.value = "";
  const text = chat.draft;
  const current = chat.open;
  try {
    error.value = await sendViaRelay(current, text, call.value, hours.value);
    if (error.value) return;
    if (chat.open === current && chat.draft === text) chat.draft = "";
    emit("sent");
    emit("close");
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal help="relay-send" :open="open" :title="t('relay.send.title')" @close="emit('close')">
    <form class="stack via-relay" @submit.prevent="submit">
      <p class="small">{{ t("relay.send.body", { peer: chat.open }) }}</p>
      <label class="stack">
        <span>{{ t("relay.send.via") }}</span>
        <input v-model="via" class="relay-via mono" list="relay-heard" maxlength="15" autocomplete="off" spellcheck="false" />
        <datalist id="relay-heard"><option v-for="c in heard" :key="c" :value="c" /></datalist>
      </label>
      <p v-if="call && !third" class="field-error">{{ t("relay.send.third") }}</p>
      <label class="stack">
        <span>{{ t("relay.send.hours") }}</span>
        <select v-model.number="hours" class="relay-hours">
          <option v-for="h in RELAY_HOURS" :key="h" :value="h">{{ t("relay.send.hour", h) }}</option>
        </select>
      </label>
      <p :class="['small', bytes > RELAY_MAX_BYTES ? 'err' : 'muted']">{{ t("relay.send.bytes", { used: bytes, max: RELAY_MAX_BYTES }) }}</p>
      <p class="muted small">{{ t("relay.send.open") }}</p>
      <p v-if="error" class="err small" role="alert">{{ error }}</p>
      <div class="actions">
        <button type="submit" class="primary relay-send" :disabled="!ready || busy">{{ t("relay.send.go") }}</button>
        <button type="button" class="quiet" @click="emit('close')">{{ t("relay.send.cancel") }}</button>
      </div>
    </form>
  </Modal>
</template>

<style scoped>
.via-relay p { margin: 0; }
.actions { display: flex; gap: 8px; justify-content: flex-end; }
</style>

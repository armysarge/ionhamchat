<script setup lang="ts">
import { defineAsyncComponent, ref, watch } from "vue";
import { t } from "../i18n";
import { activeProfile, app, chat } from "../store";
const InviteForm = defineAsyncComponent(() => import("./InviteForm.vue"));
const dialog = ref<HTMLDialogElement>();
const target = ref("");
const busy = ref(false);
function show() {
  busy.value = false;
  target.value = chat.open;
  dialog.value?.showModal();
}
function close() {
  dialog.value?.close();
  target.value = "";
}
watch([() => chat.open, () => activeProfile.value?.id], close);
function invited() {
  if (!dialog.value?.open || target.value !== chat.open) return;
  close();
  app.drawer = null;
  app.page = "games";
}
</script>
<template>
  <button v-if="chat.open && activeProfile" data-help="games" type="button" class="quiet" aria-haspopup="dialog" @click="show">
    {{ t("games.start") }}
  </button>
  <dialog ref="dialog" :aria-label="t('games.start')" @cancel="busy && $event.preventDefault()" @close="!dialog?.open && (target = '')">
    <h2>
      {{ t("games.start") }} · <b class="mono">{{ target }}</b>
    </h2>
    <InviteForm v-if="target" :fixed-peer="target" @busy="busy = $event" @invited="invited" />
    <button type="button" :disabled="busy" @click="close">{{ t("games.cancel") }}</button>
  </dialog>
</template>
<style scoped>
dialog {
  margin:auto;
  width: min(380px, 90vw);
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 18px;
}
dialog::backdrop {
  background: var(--scrim);
}
dialog > button {
  margin-top: 12px;
}
</style>

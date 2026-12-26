<script setup lang="ts">
// A new device showed the right pairing code: the operator says whether it may
// use this station, and for what. Over any page, as they may have left the
// settings. Closing the box is a no.
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { REMOTE_ROLES, type RemoteRole } from "../remote";
import { answerDevice, remote } from "../remoteState";
import { useBusy } from "../busy";
import Modal from "./Modal.vue";

const { t } = useI18n();
const role = ref<RemoteRole>("operate");
const error = ref("");
const { busy, run } = useBusy();
watch(
  () => remote.value?.asking?.id,
  () => {
    role.value = remote.value?.asking?.role ?? "operate";
    error.value = "";
  },
);
const answer = (yes: boolean) =>
  run(async () => {
    const id = remote.value?.asking?.id;
    if (id) error.value = await answerDevice(id, yes ? role.value : null);
  });
</script>

<template>
  <Modal :open="!!remote?.asking" :title="t('remote.ask.title', { name: remote?.asking?.name ?? '' })" help="remote-devices" focus=".ask-no" @close="answer(false)">
    <p>{{ t("remote.ask.body", { address: remote?.asking?.address ?? "" }) }}</p>
    <fieldset class="levels">
      <legend>{{ t("remote.ask.may") }}</legend>
      <label v-for="r in REMOTE_ROLES" :key="r" class="level">
        <input v-model="role" type="radio" name="remote-level" :value="r" />
        <span>{{ t(`remote.level.${r}`) }}<span class="hint">{{ t(`remote.levelHint.${r}`) }}</span></span>
      </label>
    </fieldset>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
    <div class="ask-buttons">
      <button type="button" class="ask-no" :disabled="busy" @click="answer(false)">{{ t("remote.ask.no") }}</button>
      <button type="button" class="primary ask-yes" :disabled="busy" @click="answer(true)">{{ t("remote.ask.yes") }}</button>
    </div>
  </Modal>
</template>

<style scoped>
.levels { border: 0; margin: 0; padding: 0; display: grid; gap: var(--space); }
.level { flex-direction: row; gap: var(--space); align-items: baseline; color: var(--text); font-size: calc(14px * var(--font-scale)); cursor: pointer; }
.hint { display: block; color: var(--text-2); font-size: calc(12px * var(--font-scale)); }
.ask-buttons { display: flex; flex-wrap: wrap; gap: var(--space); justify-content: flex-end; }
</style>

<script setup lang="ts">
// Switching station with unsaved edits (audit 2 L39, owner 16 Dec): the
// forms are named; "Switch and discard" goes, "Keep editing" (or Escape, or
// a click outside) stays on the station in use.
import { useI18n } from "vue-i18n";
import { answerSwitch, switchAsk } from "../switchConfirmState";
import Modal from "./Modal.vue";

const { t } = useI18n();
</script>

<template>
  <Modal :open="switchAsk.open" :title="t('switchAsk.title')" focus=".switch-keep" @close="answerSwitch(false)">
    <div class="switch-confirm">
      <p>{{ t("switchAsk.body", { forms: switchAsk.forms.map((k) => t(k)).join(", ") }) }}</p>
      <div class="row buttons">
        <span class="grow"></span>
        <button type="button" class="switch-go" @click="answerSwitch(true)">{{ t("switchAsk.go") }}</button>
        <button type="button" class="primary switch-keep" @click="answerSwitch(false)">{{ t("switchAsk.keep") }}</button>
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.switch-confirm { display: grid; gap: calc(var(--space) * 1.5); min-width: min(340px, calc(100vw - 64px)); }
.switch-confirm p { margin: 0; }
.row { display: flex; align-items: center; gap: var(--space); }
.buttons .grow { flex: 1; }
</style>

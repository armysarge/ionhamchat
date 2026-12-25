<script setup lang="ts">
// Settings → Encryption & signing: "Sign my messages" (signed messages, 12 Dec
// 2026). Off by default; on only with a station key. Signatures from others
// are always checked.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import { setSigningOn, snapshot } from "../store";
import Switch from "./Switch.vue";

const { t } = useI18n();
const state = computed(() => snapshot.value?.encryption);
const error = ref("");
async function toggle(e: Event) {
  const input = e.target as HTMLInputElement;
  error.value = "";
  try {
    await setSigningOn(input.checked);
  } catch (err) {
    input.checked = !input.checked;
    error.value = describeError(err);
  }
}
</script>

<template>
  <section data-help="signing" class="stack signing" aria-labelledby="h-signing">
    <h3 id="h-signing" class="label">{{ t("signing.title") }}</h3>
    <p class="muted small">{{ t("signing.body") }}</p>
    <label class="switch-row">
      <span>{{ t("signing.title") }}</span>
      <Switch input-class="signing-on" :checked="state?.signingOn ?? false" :disabled="!state?.hasKey" @change="toggle" />
    </label>
    <p v-if="!state?.hasKey" class="muted small">{{ t("signing.needsKey") }}</p>
    <p class="muted small">{{ t("signing.cost") }}</p>
    <p class="muted small">{{ t("signing.help") }}</p>
    <p v-if="error" class="err small" role="alert">{{ error }}</p>
  </section>
</template>

<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { modemCapabilities, session, snapshot } from "../store";

const { t } = useI18n();
const features = computed<Record<string, boolean>>(() => {
  const caps = modemCapabilities.value;
  if (!caps) return {};
  // Who sets Tune's level, and who does the encrypting, are not features of
  // their own.
  const { tuneLevel: _, nativeEncryption: __, ...shown } = caps;
  return {
    ...shown,
    tune: caps.tune && snapshot.value?.tune?.supported !== false,
    files: caps.files && session.value?.files !== false,
  };
});
</script>

<template>
  <dl class="features">
    <template v-for="(available, feature) in features" :key="feature">
      <dt>{{ t(`features.${feature}`) }}</dt>
      <dd :class="available ? 'ok' : 'muted'">{{ t(available ? "features.yes" : "features.no") }}</dd>
    </template>
  </dl>
</template>

<style scoped>
.features { display: grid; grid-template-columns: 1fr auto; gap: 5px 12px; margin: 0; }
dd { margin: 0; text-align: right; font-weight: 600; }
</style>

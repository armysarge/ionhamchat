<script setup lang="ts">
// The connection to the other station on this screen, when it is not there:
// the whole page until it has answered once (`page`), a banner after that.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { otherStation, showStation, tryAgain, viewer } from "../viewerState";

defineProps<{ page?: boolean }>();
const { t } = useI18n();
const link = computed(() => viewer.value?.link ?? null);
const name = computed(() => otherStation.value?.name ?? "");
const error = ref("");
const act = async (step: () => Promise<string>) => (error.value = await step());
</script>

<template>
  <component :is="page ? 'section' : 'div'" v-if="otherStation && link?.state !== 'up'" data-help="connect-station" :class="['station-link', page ? 'card stack' : 'banner warn']" role="status">
    <h2 v-if="page">{{ t("viewer.connecting", { name }) }}</h2>
    <span v-if="link?.state === 'down'" class="trouble">
      <b v-if="!page">{{ t("viewer.notConnected", { name }) }}</b>
      {{ t(`viewer.trouble.${link.why}`) }} <template v-if="link.again">{{ t("viewer.again") }}</template>
    </span>
    <span v-else-if="!page">{{ t("viewer.connecting", { name }) }}</span>
    <span v-else class="muted">{{ otherStation.hosts.join(", ") }}</span>
    <span class="row">
      <button type="button" class="try-again" :disabled="link?.state !== 'down'" @click="act(tryAgain)">{{ t("viewer.tryNow") }}</button>
      <button type="button" class="quiet back-to-own" @click="act(() => showStation(null))">{{ t("viewer.backToOwn") }}</button>
    </span>
    <span v-if="error" class="err small" role="alert">{{ error }}</span>
  </component>
</template>

<style scoped>
.station-link.card { max-width: 560px; margin: calc(var(--space) * 6) auto; }
.row { display: flex; flex-wrap: wrap; gap: var(--space); }
</style>

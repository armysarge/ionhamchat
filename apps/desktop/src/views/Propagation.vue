<script setup lang="ts">
// Propagation: a rough, offline estimate of which bands are open at which
// hours from this station's grid square, with the sun's times, a path to a
// chosen station and an overlay of what this station really heard. All of it
// is calculated here (propagation.ts) and nothing is fetched.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { locatorToLatLon } from "../map/maidenhead";
import { activeProfile } from "../store";

const { t } = useI18n();
const me = computed(() => (activeProfile.value?.grid ? locatorToLatLon(activeProfile.value.grid) : null));
</script>

<template>
  <section class="prop-page">
    <header class="bar">
      <h1>{{ t("propagation.title") }}</h1>
    </header>
    <div class="body">
      <p class="note">{{ t("propagation.estimateNote") }}</p>
      <p v-if="!me" class="prompt" role="status">{{ t("propagation.setGrid") }}</p>
    </div>
  </section>
</template>

<style scoped>
.prop-page { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.bar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: calc(var(--space) * 1.5) calc(var(--space) * 2); border-bottom: 1px solid var(--border); background: var(--surface); }
.bar h1 { font-size: calc(18px * var(--font-scale)); margin: 0; margin-right: var(--space); }
.body { flex: 1; min-height: 0; overflow: auto; padding: calc(var(--space) * 2); }
.note { color: var(--text-2); margin: 0 0 var(--space); }
.prompt { padding: calc(var(--space) * 1.5); border: 1px solid var(--border); background: var(--raised); border-radius: var(--radius); }
</style>

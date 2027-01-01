<script setup lang="ts">
// Full or simple: how much of the app the window shows (layout.ts). In Settings → Appearance and
// at the end of the setup guide. It applies at once.
import { useI18n } from "vue-i18n";
import { LAYOUTS } from "../layout";
import { layout } from "../layoutState";

const { t } = useI18n();
</script>

<template>
  <section data-help="layout" class="card stack layout-picker" aria-labelledby="h-layout">
    <h2 id="h-layout">{{ t("layout.title") }}</h2>
    <div class="choices" role="radiogroup" aria-labelledby="h-layout">
      <label v-for="l in LAYOUTS" :key="l" :class="['choice', { chosen: layout === l }]">
        <input v-model="layout" type="radio" name="layout" :value="l" />
        <b>{{ t(`layout.name.${l}`) }}</b>
        <span class="muted small">{{ t(`layout.about.${l}`) }}</span>
      </label>
    </div>
    <p class="muted small">{{ t("layout.hint") }}</p>
  </section>
</template>

<style scoped>
.choices { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 200px), 1fr)); gap: var(--space); }
.choice {
  display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px var(--space); align-items: center; align-content: start;
  padding: calc(var(--space) * 1.25); border: 1px solid var(--border); border-radius: 12px; cursor: pointer;
}
.choice.chosen { border-color: var(--accent); }
.choice span { grid-column: 2; }
p { margin: 0; }
</style>

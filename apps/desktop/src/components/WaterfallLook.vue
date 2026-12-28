<script setup lang="ts">
// How a waterfall looks: a small panel that slides down from its settings button.
import { useI18n } from "vue-i18n";
import { BRIGHTNESS, CONTRAST, type Look, PALETTES, readLook, SPEEDS } from "../waterfallLook";

defineProps<{ id: string; open: boolean }>();
const look = defineModel<Look>({ required: true });
const { t } = useI18n();
</script>

<template>
  <Transition name="look-slide">
    <div v-if="open" :id="id" class="look small" role="group" :aria-label="t('waterfall.settings')">
      <label>
        {{ t("waterfall.speed") }}
        <select v-model="look.speed" class="wf-speed">
          <option v-for="s in SPEEDS" :key="s" :value="s">{{ t(`waterfall.speedOpt.${s}`) }}</option>
        </select>
      </label>
      <label>
        {{ t("waterfall.colours") }}
        <select v-model="look.palette" class="wf-palette">
          <option v-for="p in PALETTES" :key="p" :value="p">{{ t(`waterfall.palette.${p}`) }}</option>
        </select>
      </label>
      <label>
        {{ t("waterfall.brightness") }}
        <input v-model.number="look.brightness" class="wf-brightness" type="range" :min="BRIGHTNESS.min" :max="BRIGHTNESS.max" step="0.05" />
      </label>
      <label>
        {{ t("waterfall.contrast") }}
        <input v-model.number="look.contrast" class="wf-contrast" type="range" :min="CONTRAST.min" :max="CONTRAST.max" step="0.1" />
      </label>
      <button class="quiet small wf-reset" type="button" @click="look = readLook(null)">{{ t("waterfall.reset") }}</button>
    </div>
  </Transition>
</template>

<style scoped>
.look {
  display: flex; flex-wrap: wrap; align-items: end; gap: 6px 16px; margin: 6px 0 8px; padding: 8px 10px;
  color: var(--text-2); background: var(--raised); border: 1px solid var(--border); border-radius: 8px; overflow: hidden;
}
.look-slide-enter-active, .look-slide-leave-active { transition: max-height 160ms ease-out, opacity 160ms ease-out; max-height: 160px; }
.look-slide-enter-from, .look-slide-leave-to { max-height: 0; opacity: 0; }
@media (prefers-reduced-motion: reduce) {
  .look-slide-enter-active, .look-slide-leave-active { transition: none; }
}
.look label { display: grid; gap: 2px; }
.look input[type="range"] { width: 120px; }
</style>

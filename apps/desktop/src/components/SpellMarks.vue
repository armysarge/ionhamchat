<script setup lang="ts">
// Red lines under misspelled words, drawn over the message box where the web
// view cannot check in the app's language (Windows). A see-through copy of the
// text lies exactly on the box: same font, padding, width and scroll.
import { onMounted, onUnmounted, ref, watch } from "vue";
import { currentLocale } from "../i18n";
import { pieces, type Misspelled } from "../spelling";
import { findMisspelled } from "../spellState";

const props = defineProps<{ text: string; box: HTMLTextAreaElement | null }>();
const WAIT_MS = 250;

const layer = ref<HTMLElement | null>(null);
/** What was checked, and what was found in it. */
const found = ref<{ text: string; errors: Misspelled[] }>({ text: "", errors: [] });
/** Where a word is being typed; null once the cursor goes elsewhere. */
const typing = ref<number | null>(null);
let timer: ReturnType<typeof setTimeout> | undefined;

async function check() {
  const text = props.text, locale = currentLocale();
  const errors = text.trim() ? await findMisspelled(text).catch(() => []) : [];
  if (text === props.text && locale === currentLocale()) found.value = { text, errors };
}
watch(
  [() => props.text, currentLocale],
  () => {
    clearTimeout(timer);
    timer = setTimeout(check, WAIT_MS);
  },
  { immediate: true },
);

function onInput() {
  typing.value = props.box?.selectionStart ?? null;
}
function onMoved() {
  if (props.box?.selectionStart !== typing.value) typing.value = null;
}
const onLeft = () => (typing.value = null);
function follow() {
  const el = props.box;
  if (!el || !layer.value) return;
  layer.value.style.width = `${el.clientWidth}px`; // without a scroll bar
  layer.value.scrollTop = el.scrollTop;
}
let sizes: ResizeObserver | undefined;
onMounted(() => {
  const el = props.box;
  if (!el) return;
  el.addEventListener("input", onInput);
  el.addEventListener("keyup", onMoved);
  el.addEventListener("mouseup", onMoved);
  el.addEventListener("blur", onLeft);
  el.addEventListener("scroll", follow);
  sizes = new ResizeObserver(follow);
  sizes.observe(el);
});
onUnmounted(() => {
  clearTimeout(timer);
  sizes?.disconnect();
  const el = props.box;
  el?.removeEventListener("input", onInput);
  el?.removeEventListener("keyup", onMoved);
  el?.removeEventListener("mouseup", onMoved);
  el?.removeEventListener("blur", onLeft);
  el?.removeEventListener("scroll", follow);
});
watch(found, follow, { flush: "post" });
</script>

<template>
  <div ref="layer" class="spell-marks" aria-hidden="true">
    <template v-if="found.text === text"><span v-for="(p, i) in pieces(text, found.errors, typing)" :key="i" :class="{ bad: p.bad }">{{ p.text }}</span></template>
  </div>
</template>

<style scoped>
.spell-marks {
  position: absolute; inset: 0 auto 0 0; box-sizing: border-box; overflow: hidden; pointer-events: none; color: transparent;
  white-space: pre-wrap; overflow-wrap: break-word;
}
.bad { text-decoration: underline wavy var(--danger) 1px; text-decoration-skip-ink: none; text-underline-offset: 2px; }
</style>

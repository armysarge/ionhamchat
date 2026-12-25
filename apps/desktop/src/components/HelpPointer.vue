<script setup lang="ts">
// The question mark (roadmap 10): while it is on, a click or Enter explains what it lands on
// instead of using it. A layer over the whole window takes the mouse, so nothing under it is
// pressed or changed and buttons that are off can be asked about too. What listens on the page
// itself (a menu that closes at a click elsewhere) is kept from hearing of it, so an open menu
// stays open and can be asked about. It ends with Escape, with Done, or when a link starts.
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import HelpIcon from "./HelpIcon.vue";
import { HELP, helpText, topicAt, type HelpId } from "../help";
import { help, openManual, startPointing } from "../helpState";
import { modemState, session } from "../store";
import { linkCutsTour, placeCard, spotlight, type Rect } from "../tour";

const { t } = useI18n();
const root = ref<HTMLElement | null>(null);
const layer = ref<HTMLElement | null>(null);
const card = ref<HTMLElement | null>(null);

/** What the pointer or the focus is on, and what is being explained. `id` null: nothing to say about it. */
type Target = { id: HelpId | null; el: HTMLElement | null; tip: string };
const over = ref<Target | null>(null);
const shown = ref<Target | null>(null);
const frame = ref<Rect | null>(null);
const cardAt = ref<{ x: number; y: number } | null>(null);
/** Where the focus goes back to. */
let from: HTMLElement | null = null;
let clicked: { x: number; y: number } | null = null;
let follow: ReturnType<typeof setInterval> | undefined;

const mine = (n: EventTarget | null) => n instanceof Node && !!root.value?.contains(n) && n !== layer.value;
/** The topmost thing at a point, the help itself left out. */
const under = (x: number, y: number) => document.elementsFromPoint(x, y).find((e) => !root.value?.contains(e)) ?? null;
function targetOf(el: Element | null): Target {
  const found = topicAt(el);
  return found ? { id: found.id, el: found.el, tip: found.tip } : { id: null, el: null, tip: "" };
}

const win = () => ({ w: window.innerWidth, h: window.innerHeight });
/** The frame and the card follow what they are about: lists scroll and panels slide. */
function place() {
  const target = shown.value ?? over.value;
  const box = target?.el?.isConnected ? target.el.getBoundingClientRect() : null;
  frame.value = box && box.width > 0 && box.height > 0 ? spotlight({ x: box.left, y: box.top, w: box.width, h: box.height }, 3, win()) : null;
  if (!shown.value || !card.value) return;
  const size = { w: card.value.offsetWidth, h: card.value.offsetHeight };
  // Beside the thing; beside the click when it is too large for that, or is nothing in particular.
  let at = frame.value ? placeCard(frame.value, size, win(), 10) : null;
  if ((!at || at.side === "centre") && clicked) at = placeCard({ x: clicked.x, y: clicked.y, w: 0, h: 0 }, size, win(), 14);
  cardAt.value = at ? { x: at.x, y: at.y } : { x: (window.innerWidth - size.w) / 2, y: (window.innerHeight - size.h) / 2 };
}

async function explain(el: Element | null, at: { x: number; y: number } | null) {
  shown.value = targetOf(el);
  clicked = at;
  cardAt.value = null;
  await nextTick();
  place();
  await nextTick();
  card.value?.focus({ preventScroll: true });
}

function stop() {
  help.pointing = false;
}

const ACTIONS = ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "auxclick", "contextmenu", "touchstart", "touchend"] as const;
/** Listened for on the window, before anything else hears it. */
function onAction(e: Event) {
  if (mine(e.target)) {
    // A click on the card is the card's own; menus on the page must not take it for a click elsewhere.
    if (e.type !== "click") e.stopImmediatePropagation();
    return;
  }
  e.preventDefault();
  e.stopImmediatePropagation();
  if (e.type === "click" || e.type === "contextmenu") {
    const { clientX: x, clientY: y } = e as MouseEvent;
    void explain(under(x, y), { x, y });
  }
}
function onMove(e: PointerEvent) {
  over.value = mine(e.target) ? null : targetOf(under(e.clientX, e.clientY));
  place();
}
/** The wheel scrolls the list under the pointer, so that what is further down can be asked about. It turns nothing. */
function onWheel(e: WheelEvent) {
  const step = e.deltaMode === 1 ? 16 : 1;
  for (let el = under(e.clientX, e.clientY); el; el = el.parentElement) {
    const { overflowY } = getComputedStyle(el);
    if (el.scrollHeight > el.clientHeight && (overflowY === "auto" || overflowY === "scroll")) {
      el.scrollBy({ top: e.deltaY * step });
      break;
    }
  }
  over.value = targetOf(under(e.clientX, e.clientY));
  place();
}
function onFocus(e: FocusEvent) {
  if (mine(e.target)) return;
  over.value = targetOf(e.target as Element);
  place();
}

function onKey(e: KeyboardEvent) {
  if (e.key === "F1") {
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.type === "keydown" && !e.repeat) help.pointing ? stop() : startPointing();
    return;
  }
  // Tab still walks the window; Alt and Ctrl belong to the system and to the window's own guards.
  if (!help.pointing || e.key === "Tab" || e.altKey || e.ctrlKey || e.metaKey) return;
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.type === "keydown") stop();
    return;
  }
  if (mine(e.target)) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  if (e.type === "keydown" && !e.repeat && (e.key === "Enter" || e.key === " ")) {
    from = e.target as HTMLElement;
    void explain(e.target as Element, null);
  }
}

function listen(on: boolean) {
  const change = on ? "addEventListener" : "removeEventListener";
  for (const a of ACTIONS) window[change](a, onAction, true);
  window[change]("focusin", onFocus as EventListener);
  window[change]("resize", place);
  window[change]("scroll", place, true);
  clearInterval(follow);
  if (on) follow = setInterval(place, 250);
}
watch(() => help.pointing, (on) => {
  if (on) from = document.activeElement as HTMLElement | null;
  over.value = shown.value = frame.value = cardAt.value = null;
  listen(on);
  // Not when the manual was opened from here: that has the focus now.
  if (!on && !help.manual && from?.isConnected) from.focus({ preventScroll: true });
}, { flush: "post" });
// A call, an answer or a link that starts: the operator needs the window back.
watch(() => linkCutsTour(modemState.value, !!session.value), (linked) => { if (linked) stop(); });

onMounted(() => {
  window.addEventListener("keydown", onKey, true);
  window.addEventListener("keyup", onKey, true);
});
onUnmounted(() => {
  window.removeEventListener("keydown", onKey, true);
  window.removeEventListener("keyup", onKey, true);
  listen(false);
});

const frameStyle = computed(() => (frame.value ? { left: `${frame.value.x}px`, top: `${frame.value.y}px`, width: `${frame.value.w}px`, height: `${frame.value.h}px` } : undefined));
const cardStyle = computed(() => (cardAt.value ? { left: `${cardAt.value.x}px`, top: `${cardAt.value.y}px` } : { visibility: "hidden" as const }));
const title = computed(() => t(shown.value?.id ? HELP[shown.value.id].title : "help.name.nothing"));
const text = computed(() => t(shown.value?.id ? helpText(shown.value.id) : "help.text.nothing"));
</script>

<template>
  <Teleport to="body">
    <div v-if="help.pointing" ref="root" class="help-pointer">
      <div ref="layer" class="help-layer" @pointermove="onMove" @wheel.prevent="onWheel"></div>
      <div v-if="frame" :class="['help-frame', { chosen: shown }]" :style="frameStyle" aria-hidden="true"></div>
      <section v-if="shown" ref="card" class="help-card card" role="dialog" aria-labelledby="help-title" aria-describedby="help-text" tabindex="-1" :data-topic="shown.id ?? ''" :style="cardStyle">
        <h2 id="help-title">{{ title }}</h2>
        <p id="help-text">{{ text }}</p>
        <p v-if="shown.tip && shown.tip !== title && shown.tip !== text" class="help-tip small">{{ shown.tip }}</p>
        <div class="row">
          <button type="button" class="primary help-more" @click="openManual(shown.id ? HELP[shown.id].manual : '')">{{ t(shown.id ? "help.more" : "help.openManual") }}</button>
          <button type="button" class="quiet help-done" @click="stop">{{ t("help.done") }}</button>
        </div>
      </section>
      <!-- Gone while something is explained: that box has its own buttons, and what is under the bar can be asked about. -->
      <div v-if="!shown" class="help-bar" role="status">
        <HelpIcon />
        <span>{{ t("help.pointing") }}</span>
        <button type="button" class="quiet small help-manual" @click="openManual()">{{ t("help.openManual") }}</button>
        <button type="button" class="quiet small help-stop" @click="stop">{{ t("help.stop") }}</button>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
/* Above every drawer, menu and box, under the tour. The header is the window's drag region:
   the layer opts out, or the system would take the clicks on it. */
.help-pointer { position: fixed; inset: 0; z-index: 190; app-region: no-drag; }
.help-layer { position: absolute; inset: 0; cursor: help; app-region: no-drag; touch-action: none; }
.help-frame { position: fixed; border-radius: 10px; pointer-events: none; box-shadow: 0 0 0 2px var(--accent); }
.help-frame.chosen { box-shadow: 0 0 0 2px var(--accent), 0 0 0 200vmax color-mix(in srgb, var(--canvas) 45%, transparent); }
.help-card {
  position: fixed; width: min(340px, calc(100vw - 24px)); max-height: calc(100vh - 24px); overflow-y: auto;
  display: grid; gap: var(--space); padding: calc(var(--space) * 2); border-radius: 12px;
  background: var(--raised); box-shadow: 0 12px 32px var(--shadow); animation: mc-fade-in 140ms ease-out;
}
.help-card:focus { outline: none; }
.help-card h2 { font-size: calc(16px * var(--font-scale)); }
.help-tip { padding-left: 10px; border-left: 3px solid var(--border-strong); color: var(--text-2); }
.help-bar {
  position: fixed; left: 50%; bottom: 16px; transform: translateX(-50%); width: max-content; max-width: calc(100vw - 24px);
  display: flex; align-items: center; gap: var(--space); padding: 8px 8px 8px 14px; border-radius: 14px;
  background: var(--raised); border: 1px solid var(--accent); box-shadow: 0 10px 28px var(--shadow);
}
.help-bar :deep(.help-icon) { flex: none; color: var(--accent); }
/* Its words let the click through to what is under them. */
.help-bar { pointer-events: none; }
.help-bar button { flex: none; color: var(--text); pointer-events: auto; }
</style>

<script setup lang="ts">
// The user manual inside the app (roadmap 10): a panel at the right, beside what the operator is
// doing. It is not a modal box: the page next to it still works, and in a chat it leaves the
// header with Disconnect and Abort free. The text comes from manual/manual.html with the app
// itself (manualPlugin.mjs), so it needs no internet and always describes this version.
import { invoke } from "@tauri-apps/api/core";
import { computed, nextTick, onUnmounted, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import { help } from "../helpState";
import { partsOf, plain, search, showLabels, type Chapter } from "../manual";
import { app, canAbort, chat } from "../store";

const { t, locale } = useI18n();
const panel = ref<HTMLElement | null>(null);
const pages = ref<HTMLElement | null>(null);
const box = ref<HTMLInputElement | null>(null);
const source = shallowRef<Chapter[]>([]);
const error = ref("");
const query = ref("");
/** The chapter on show; null for the contents. */
const at = ref<number | null>(null);
const top = ref(0);
let from: HTMLElement | null = null;

const labelled = (s: string) => showLabels(s, (key, args) => t(key, args));
/** The manual with its labels as the app shows them now. */
const chapters = computed<Chapter[]>(() =>
  source.value.map((c) => ({ ...c, title: plain(labelled(c.title)), html: labelled(c.html), sections: c.sections.map((s) => ({ id: s.id, title: plain(labelled(s.title)) })) })),
);
const parts = computed(() => partsOf(chapters.value));
const hits = computed(() => search(parts.value, query.value));
const chapter = computed(() => (at.value === null ? null : chapters.value[at.value] ?? null));
const previous = computed(() => (at.value ? chapters.value[at.value - 1] : undefined));
const next = computed(() => (at.value === null ? undefined : chapters.value[at.value + 1]));

/** Shows the part with this id; the contents for "" and for an id the manual does not have. */
async function go(id: string) {
  const i = id ? source.value.findIndex((c) => c.id === id || c.html.includes(` id="${id}"`)) : -1;
  at.value = i < 0 ? null : i;
  await nextTick();
  if (!pages.value) return;
  const part = i < 0 || source.value[i].id === id ? null : pages.value.querySelector<HTMLElement>(`#${CSS.escape(id)}`);
  if (!part) {
    pages.value.scrollTop = 0;
    return;
  }
  part.scrollIntoView({ block: "start" });
  // The pictures above it push it down when they arrive: go there again, unless the reader has moved on.
  const here = pages.value.scrollTop;
  await Promise.all([...pages.value.querySelectorAll("img")].map((i) => i.decode().catch(() => {})));
  if (part.isConnected && pages.value && Math.abs(pages.value.scrollTop - here) < 2) part.scrollIntoView({ block: "start" });
}
/** From the contents, the results and the buttons: what had the focus goes away with its page. */
async function turn(id: string) {
  await go(id);
  if (!panel.value?.contains(document.activeElement)) (at.value === null ? box : pages).value?.focus({ preventScroll: true });
}

/** The only outside links in the manual, by the shell's names for them. */
const outside = (href: string) => (href.endsWith("/releases") ? "releases" : href.endsWith("/issues") ? "issues" : null);
async function onLink(e: MouseEvent) {
  const href = (e.target as Element).closest("a")?.getAttribute("href");
  if (!href) return;
  e.preventDefault();
  if (href.startsWith("#")) return turn(href.slice(1));
  const link = outside(href);
  if (!link) return;
  error.value = "";
  try {
    await invoke("open_link", { link });
  } catch (x) {
    error.value = t("about.openFailed", { reason: describeError(x) });
  }
}

function close() {
  help.manual = false;
}

/** The panel starts under the window's header, and under a chat's own header while there is one. */
function measure() {
  const under = document.querySelector(".peer-header")?.getBoundingClientRect().bottom ?? document.querySelector(".body")?.getBoundingClientRect().top;
  top.value = Math.max(0, Math.round(under ?? 0));
}
const sizes = new ResizeObserver(measure);
/** What stands above the panel can come and go (a notice, a chat): these are watched anew. */
async function watchAbove() {
  await nextTick();
  sizes.disconnect();
  if (!help.manual) return;
  for (const el of document.querySelectorAll(".body, .peer-header")) sizes.observe(el);
  measure();
}
watch(() => [app.page, chat.open, canAbort.value], watchAbove, { flush: "post" });

watch(() => help.manual, async (on) => {
  if (on) {
    from = document.activeElement as HTMLElement | null;
    query.value = "";
    void watchAbove();
    return;
  }
  sizes.disconnect();
  // Only when the focus went away with the panel: the operator may be typing in the page beside it.
  if (document.activeElement === document.body && from?.isConnected) from.focus({ preventScroll: true });
}, { flush: "post" });

watch(() => help.place, async ({ id }) => {
  error.value = "";
  if (!source.value.length) {
    try {
      source.value = (await import("virtual:manual")).default;
    } catch (e) {
      error.value = t("help.manual.failed", { reason: describeError(e) });
      return;
    }
  }
  await go(id);
  (at.value === null ? box : pages).value?.focus({ preventScroll: true });
}, { flush: "post" });
onUnmounted(() => sizes.disconnect());
</script>

<template>
  <Teleport to="body">
    <Transition name="manual">
      <aside v-if="help.manual" ref="panel" data-help="manual" class="manual-panel" aria-labelledby="manual-title" :style="{ top: `${top}px` }" @keydown.esc.stop.prevent="close">
        <header class="manual-head">
          <h2 id="manual-title">{{ t("nav.manual") }}</h2>
          <button v-if="chapter" type="button" class="quiet small manual-contents" @click="turn('')">{{ t(query.trim() ? "help.manual.back" : "help.manual.contents") }}</button>
          <button type="button" class="quiet manual-close" :aria-label="t('modal.close')" :title="t('modal.close')" @click="close">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>
          </button>
        </header>
        <p v-if="error" class="err small manual-error" role="alert">{{ error }}</p>

        <div ref="pages" class="manual-pages" tabindex="-1">
          <template v-if="!chapter">
            <input ref="box" v-model="query" type="search" class="manual-search" autocomplete="off" spellcheck="false" :placeholder="t('help.manual.search')" :aria-label="t('help.manual.search')" />
            <p v-if="locale !== 'en'" class="muted small">{{ t("help.manual.english") }}</p>
            <template v-if="query.trim()">
              <p class="muted small" role="status">{{ hits.length ? t("help.manual.results", { n: hits.length }, hits.length) : t("help.manual.none") }}</p>
              <ul class="manual-hits" lang="en">
                <li v-for="h in hits" :key="h.id">
                  <button type="button" @click="turn(h.id)">
                    <b>{{ h.title }}</b><span v-if="h.chapter" class="muted small">{{ h.chapter }}</span>
                    <span class="small">{{ h.snippet }}</span>
                  </button>
                </li>
              </ul>
            </template>
            <ol v-else class="manual-list" lang="en">
              <li v-for="c in chapters" :key="c.id">
                <button type="button" class="chapter" @click="turn(c.id)">{{ c.title }}</button>
                <ul v-if="c.sections.length">
                  <li v-for="s in c.sections" :key="s.id"><button type="button" @click="turn(s.id)">{{ s.title }}</button></li>
                </ul>
              </li>
            </ol>
          </template>
          <template v-else>
            <!-- The app's own text, built in (manualPlugin.mjs); its labels are escaped (manual.ts). -->
            <article :key="chapter.id" class="manual-text" lang="en" @click="onLink">
              <h1>{{ chapter.title }}</h1>
              <div v-html="chapter.html"></div>
            </article>
            <nav class="manual-turn">
              <button v-if="previous" type="button" class="quiet manual-previous" @click="turn(previous.id)">{{ t("help.manual.previous", { title: previous.title }) }}</button>
              <button v-if="next" type="button" class="quiet manual-next" @click="turn(next.id)">{{ t("help.manual.next", { title: next.title }) }}</button>
            </nav>
          </template>
        </div>
      </aside>
    </Transition>
  </Teleport>
</template>

<style scoped>
/* Above the modal boxes, whose own question mark can open it; under the question mark's layer. */
.manual-panel {
  position: fixed; right: 0; bottom: 0; z-index: 70; width: min(560px, 100vw);
  display: flex; flex-direction: column; background: var(--surface); border-left: 1px solid var(--border-strong); border-top: 1px solid var(--border);
  box-shadow: -12px 0 32px var(--shadow);
}
.manual-head { display: flex; align-items: center; gap: var(--space); padding: 10px 12px 10px 20px; border-bottom: 1px solid var(--border); }
.manual-head h2 { flex: 1; font-size: calc(16px * var(--font-scale)); }
.manual-close { min-height: 0; padding: 4px; border-radius: 8px; }
.manual-close svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; display: block; }
.manual-error { padding: var(--space) 20px 0; }
.manual-pages { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 16px 20px 24px; }
.manual-pages:focus { outline: none; }
.manual-pages:focus-visible { box-shadow: inset 0 0 0 2px var(--focus); }
.manual-search { width: 100%; box-sizing: border-box; min-height: 36px; }
.manual-search + p, .manual-search + p + p { margin-top: var(--space); }

.manual-list, .manual-list ul, .manual-hits { list-style: none; margin: 0; padding: 0; }
.manual-list, .manual-hits { margin-top: calc(var(--space) * 1.5); }
.manual-list ul { padding-left: 14px; }
.manual-list > li + li { margin-top: var(--space); }
.manual-list button, .manual-hits button {
  width: 100%; min-height: 0; justify-content: flex-start; padding: 4px 8px; border-color: transparent; background: transparent;
  color: var(--text-2); text-align: left; white-space: normal; line-height: 1.35;
}
.manual-list .chapter { color: var(--text); font-weight: 650; }
.manual-list button:hover { background: var(--raised); color: var(--text); }
.manual-hits { display: grid; gap: 6px; }
.manual-hits button { flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 12px; border-color: var(--border); }
.manual-hits b { color: var(--text); }

.manual-turn { display: flex; flex-wrap: wrap; gap: var(--space); margin-top: 28px; padding-top: 16px; border-top: 1px solid var(--border); }
.manual-turn button { height: auto; padding: 6px 12px; white-space: normal; text-align: left; }
.manual-next { margin-left: auto; }

/* The manual's own text, in the theme's colours (its printed look is manual/manual.css). */
.manual-text { line-height: 1.55; overflow-wrap: break-word; }
.manual-text h1 { font-size: calc(21px * var(--font-scale)); line-height: 1.25; margin-bottom: 14px; }
.manual-text :deep(h2) { font-size: calc(16px * var(--font-scale)); line-height: 1.3; margin: 26px 0 8px; }
.manual-text :deep(h3) { font-size: calc(14px * var(--font-scale)); margin: 18px 0 6px; }
.manual-text :deep(p) { margin: 0 0 10px; }
.manual-text :deep(:is(ul, ol)) { margin: 0 0 12px; padding-left: 22px; }
.manual-text :deep(li) { margin-bottom: 4px; }
.manual-text :deep([id]) { scroll-margin-top: 12px; }
.manual-text :deep(a) { color: var(--accent); }
.manual-text :deep(a:focus-visible) { outline: 2px solid var(--focus); outline-offset: 2px; border-radius: 3px; }
.manual-text :deep(.ui) { font-weight: 650; }
.manual-text :deep(:is(code, pre)) { font-family: var(--font-mono); font-size: 0.92em; }
.manual-text :deep(code) { overflow-wrap: anywhere; }
.manual-text :deep(pre) { margin: 0 0 12px; padding: 8px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--raised); white-space: pre-wrap; }
.manual-text :deep(table) { width: 100%; border-collapse: collapse; margin: 4px 0 14px; font-size: 0.94em; line-height: 1.45; }
.manual-text :deep(:is(th, td)) { padding: 6px 8px; border-bottom: 1px solid var(--border); text-align: left; vertical-align: top; }
.manual-text :deep(th) { width: 33%; font-weight: 600; }
.manual-text :deep(th[colspan]) { width: auto; background: var(--raised); }
.manual-text :deep(.note) { margin: 12px 0 14px; padding: 10px 14px; border-left: 3px solid var(--accent); border-radius: 0 8px 8px 0; background: var(--raised); }
.manual-text :deep(.note.warn) { border-color: var(--warning); color: inherit; }
.manual-text :deep(.note > :last-child) { margin-bottom: 0; }
.manual-text :deep(figure) { margin: 12px 0 16px; }
.manual-text :deep(img) { display: block; max-width: 100%; height: auto; border: 1px solid var(--border); border-radius: 8px; }
.manual-text :deep(figcaption) { margin-top: 5px; font-size: 0.88em; color: var(--text-2); }

.manual-enter-active, .manual-leave-active { transition: transform 180ms ease; }
.manual-enter-from, .manual-leave-to { transform: translateX(100%); }
@media (prefers-reduced-motion: reduce) { .manual-enter-active, .manual-leave-active { transition: none; } }
</style>

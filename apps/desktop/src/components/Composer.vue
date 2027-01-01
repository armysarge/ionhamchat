<script setup lang="ts">
// The persistent composer (CHT-01): live UTF-8 byte count, Ctrl+Enter sends,
// Enter is a newline. The draft is kept per peer and never sent by itself.
// The box grows with its text, from one line up to about eight, then scrolls.
// A macro (or the station's email) goes in at the cursor, never sent by itself;
// the note under the box says how many bytes went in and which tags had no value.
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import EmojiPicker from "./EmojiPicker.vue";
import MacroPicker from "./MacroPicker.vue";
import SendViaRelay from "./SendViaRelay.vue";
import SpellMarks from "./SpellMarks.vue";
import { spellcheck } from "../chatPrefs";
import { spell } from "../spellState";
import { draftChanged, messageSent } from "../chatExtrasState";
import { currentLocale } from "../i18n";
import { relayBlock } from "../relay";
import { shows } from "../layoutState";
import { chat, linkPeer, MAX_BYTES, pickFile, saveDraft, send, sendFileBlock, session, snapshot } from "../store";

const { t } = useI18n();
const box = ref<HTMLTextAreaElement | null>(null);
const MAX_LINES = 8;

/** Fit the box to its text: one line up to MAX_LINES, scrolling beyond. */
function fit() {
  const el = box.value;
  if (!el) return;
  const cs = getComputedStyle(el);
  const line = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.25;
  const frame = parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom) + parseFloat(cs.borderTopWidth) + parseFloat(cs.borderBottomWidth);
  const cap = Math.round(line * MAX_LINES + frame);
  el.style.height = "auto";
  const want = el.scrollHeight + parseFloat(cs.borderTopWidth) + parseFloat(cs.borderBottomWidth);
  el.style.height = `${Math.min(want, cap)}px`;
  el.style.overflowY = want > cap ? "auto" : "hidden";
}
onMounted(() => {
  fit();
  window.addEventListener("resize", fit);
});
onUnmounted(() => window.removeEventListener("resize", fit));
const bytes = computed(() => new TextEncoder().encode(chat.draft).length);

/** What the last macro put in: its bytes and the tags it could not fill. */
const inserted = ref<{ bytes: number; missing: string[] } | null>(null);
watch(() => chat.open, () => (inserted.value = null));

/** Put `text` at the cursor (or over the selection) and leave the cursor after it.
 *  The station's email (`asEmail`) fills a macro's literal <EMAIL> tags instead, if any. */
async function insert(text: string, missing: string[], asEmail = false) {
  if (asEmail && chat.draft.includes("<EMAIL>")) {
    chat.draft = chat.draft.replaceAll("<EMAIL>", text);
    inserted.value = { bytes: new TextEncoder().encode(text).length, missing: [] };
    return;
  }
  const el = box.value;
  const at = el ? el.selectionStart : chat.draft.length;
  const to = el ? el.selectionEnd : chat.draft.length;
  chat.draft = chat.draft.slice(0, at) + text + chat.draft.slice(to);
  inserted.value = { bytes: new TextEncoder().encode(text).length, missing };
  await nextTick();
  if (el) {
    el.focus();
    el.setSelectionRange(at + text.length, at + text.length);
  }
}
const sendable = computed(() => !!chat.open && !!chat.draft.trim() && bytes.value <= MAX_BYTES);
/** What is sent now waits while the link's encryption is unknown or held. */
const waiting = computed(() => {
  const s = session.value;
  if (!s || s.peer !== chat.open) return null;
  return s.security === "unknown" || s.security === "heldClear" ? s.security : null;
});

watch(
  () => [chat.draft, chat.open] as const,
  ([text, peer], old) => {
    // Opening another conversation shows its draft: that is not typing.
    if (old && old[1] === peer) draftChanged(old[0], text);
  },
);

watch(
  () => chat.draft,
  (text, old) => {
    if (old !== undefined) saveDraft(text);
    if (!text) inserted.value = null;
    void nextTick(fit);
  },
);

/** Sending through another station (relay/1), and why it is not on offer. */
const viaRelay = ref(false);
const viaBlock = computed(() =>
  relayBlock(chat.open, session.value?.peer ?? linkPeer.value, !!snapshot.value?.encryption?.available && !!snapshot.value.encryption.on),
);

/** A send in flight: a second press (a double click, Ctrl+Enter held down)
 *  must not queue the same message again (audit H5). */
const sending = ref(false);
async function submit(e?: Event) {
  if ((e as KeyboardEvent | undefined)?.repeat || sending.value || !sendable.value) return;
  sending.value = true;
  const text = chat.draft;
  try {
    if (await send(text)) {
      messageSent();
      if (chat.draft === text) chat.draft = "";
    }
  } finally {
    sending.value = false;
  }
}
</script>

<template>
  <form data-help="composer" class="composer-box" @submit.prevent="submit">
    <div class="compose-row">
    <div class="tools">
      <MacroPicker @insert="insert" />
      <EmojiPicker @pick="(e) => insert(e, [])" />
      <button
        type="button"
        data-help="attach" class="attach quiet icon-btn"
        :disabled="!chat.open || !!sendFileBlock"
        :title="sendFileBlock ?? t('composer.attach')"
        :aria-label="t('composer.attach')"
        @click="pickFile"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 12.5 12.6 20a5 5 0 0 1-7.1-7.1l8-8a3.4 3.4 0 0 1 4.8 4.8l-8 8a1.8 1.8 0 0 1-2.5-2.5l7.2-7.2" /></svg>
      </button>
      <button
        v-if="shows('relay-send')"
        type="button"
        v-needs="'sendViaRelay'" data-help="relay-send" class="via-relay-btn quiet icon-btn"
        :disabled="!!viaBlock"
        :title="viaBlock ? t(viaBlock) : t('relay.send.button')"
        :aria-label="t('relay.send.button')"
        @click="viaRelay = true"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 18a2 2 0 1 0 0-4 2 2 0 0 0 0 4Zm14 0a2 2 0 1 0 0-4 2 2 0 0 0 0 4ZM12 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4ZM6.3 14.2l4.4-6.5M13.3 7.7l4.4 6.5" /></svg>
      </button>
    </div>
    <div class="box">
      <textarea
        v-needs="'sendChat'" ref="box"
        v-model="chat.draft"
        class="composer"
        rows="1"
        :spellcheck="spellcheck && !spell.own"
        :data-spell="spellcheck ? 'on' : 'off'"
        :lang="currentLocale()"
        :disabled="!chat.open"
        :placeholder="chat.open ? t('composer.placeholder', { peer: chat.open }) : t('composer.openFirst')"
        :aria-label="chat.open ? t('composer.placeholder', { peer: chat.open }) : t('composer.aria')"
        @keydown.enter.ctrl.prevent="submit"
      ></textarea>
      <SpellMarks v-if="box && spellcheck && spell.own" class="marks" :text="chat.draft" :box="box" />
    </div>
    <button v-needs="'sendChat'" type="submit" class="primary send" :disabled="!sendable || sending">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 12 20 4l-4 16-4.5-6.5L4 12Zm7.5 1.5L20 4" /></svg>
      {{ t("composer.send") }}
    </button>
    </div>
    <p v-if="waiting" class="warn small holding" role="status">{{ t(`encryption.composer.${waiting}`) }}</p>
    <div class="row below">
      <span :class="['mono', 'small', bytes > MAX_BYTES ? 'err' : 'muted']" aria-live="off">{{ t("composer.bytes", { used: bytes, max: MAX_BYTES }) }}</span>
      <span class="muted small hint">{{ t("composer.hint") }}</span>
    </div>
    <p v-if="inserted" :class="['macro-note', 'small', inserted.missing.length ? 'warn' : 'muted']" role="status">
      {{ t("macros.insertedBytes", inserted.bytes) }}
      <template v-if="inserted.missing.length">{{ t("macros.missing", { tags: inserted.missing.join(", ") }) }}</template>
    </p>
    <p v-if="bytes > MAX_BYTES" class="field-error">{{ t("composer.tooLong", { max: MAX_BYTES }) }}</p>
  </form>
  <SendViaRelay :open="viaRelay && !viaBlock" @close="viaRelay = false" @sent="messageSent" />
</template>

<style scoped>
.row { flex-wrap: wrap; }
.composer-box {
  margin: 0 calc(var(--space) * 1.5) calc(var(--space) * 2); padding: var(--space) calc(var(--space) * 1.5);
  border: 1px solid var(--border-strong); border-radius: 18px; background: var(--surface); display: grid; gap: 6px;
}
.composer-box:focus-within { border-color: color-mix(in srgb, var(--accent) 60%, var(--border-strong)); }
.box { flex: 1; min-width: 0; position: relative; display: grid; }
.composer { min-width: 0; border: 0; background: transparent; resize: none; overflow-y: hidden; }
/* The spelling marks lie on the text: the same font, padding and lines. */
.composer, .marks { padding: 8px 4px; line-height: 1.4; }
.compose-row { display: flex; align-items: flex-end; gap: 8px; }
.tools { display: flex; align-items: center; gap: 2px; padding-bottom: 2px; }
.icon-btn { min-height: 0; padding: 8px; border-color: transparent; }
.icon-btn svg, .send svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
.send { display: inline-flex; align-items: center; gap: 6px; border-radius: 12px; }
.below { gap: 12px; padding-left: 4px; }
@media (max-height: 560px) {
  .hint { display: none; }
}
</style>

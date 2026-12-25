<script setup lang="ts">
// Above the message box of a chat whose station is not on the link: what is
// sent now is queued. With it, the switch to call the station by itself when
// it is next heard, for a modem that hears stations outside a link. It is off
// until the operator turns it on, for this run of the app only.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import Switch from "./Switch.vue";
import { autoState, queuedCount, queueNote } from "../queueNote";
import { chat, linkPeer, modemCapabilities, modemState, session, setAutoConnect, snapshot } from "../store";

const { t } = useI18n();
const peer = computed(() => chat.open);
const note = computed(() => queueNote(peer.value, modemState.value, session.value?.peer ?? null, linkPeer.value));
const queued = computed(() => queuedCount(chat.messages));
const auto = computed(() => autoState(snapshot.value?.autoConnect, peer.value));
const hears = computed(() => modemCapabilities.value?.broadcast === true);
/** The core takes it only with the modem attached. */
const ready = computed(() => !["unavailable", "attaching", "recovering", "faulted"].includes(modemState.value));
const calls = computed(() => snapshot.value?.autoConnect.find((s) => s.peer === peer.value)?.maxCalls ?? 0);

async function toggle(e: Event) {
  const box = e.target as HTMLInputElement;
  await setAutoConnect(peer.value, box.checked);
  // Refused: the box shows what the core has, not the click.
  box.checked = autoState(snapshot.value?.autoConnect, peer.value) === "on";
}
</script>

<template>
  <div data-help="auto-connect" v-if="note" class="queue-notice small" :data-note="note">
    <p class="line" role="status">
      <span class="icon" aria-hidden="true">◷</span>
      <span>
        <b>{{ t(note === "waiting" ? "queueNotice.waiting" : "queueNotice.connecting", { peer }) }}</b>
        <span v-if="queued" class="count">{{ " " }}{{ t("queueNotice.count", queued) }}</span>
      </span>
    </p>
    <template v-if="note === 'waiting'">
      <label v-if="hears" class="auto">
        <Switch input-class="auto-connect" :checked="auto === 'on'" :disabled="!ready" @change="toggle" />
        <span>{{ t("queueNotice.auto", { peer }) }}</span>
      </label>
      <p v-if="hears && auto === 'on'" class="muted hint">{{ snapshot?.receiveOnly ? t("queueNotice.receiveOnly") : t("queueNotice.autoOn", { peer }) }}</p>
      <p v-else-if="hears && auto === 'gaveUp'" class="warn hint">{{ t("queueNotice.gaveUp", { peer, n: calls }) }}</p>
      <p v-else-if="modemCapabilities && !hears" class="muted hint">{{ t("queueNotice.cannotHear", { peer }) }}</p>
    </template>
  </div>
</template>

<style scoped>
.queue-notice {
  display: grid; gap: 6px; margin: 0 calc(var(--space) * 1.5) var(--space); padding: var(--space) calc(var(--space) * 1.5);
  border: 1px dashed var(--border-strong); border-radius: var(--radius); background: var(--surface);
}
.queue-notice p { margin: 0; }
.line { display: flex; gap: 8px; }
.icon { color: var(--accent); }
.auto { display: flex; align-items: center; gap: 8px; cursor: pointer; }
.hint { padding-left: 2px; }
</style>

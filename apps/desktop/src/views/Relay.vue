<script setup lang="ts">
// Messages I'm carrying (relay/1): what this station holds for others and what
// became of it. The operator reads each one, passes it on or refuses it, and
// may call the next station. Nothing here calls by itself.
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { shortUtc } from "../broadcastList";
import type { RelayItem } from "../bindings/RelayItem";
import { isHeld, relayOrder } from "../relay";
import { settingsTabRequest } from "../builtin";
import { app, callStation, canCall, decideRelay, linkPeer, relay, reloadRelay } from "../store";

const { t, te, locale } = useI18n();
onMounted(reloadRelay);

const items = computed(() => relayOrder(relay.items));
const held = computed(() => items.value.filter(isHeld).length);
const when = (iso: string) => shortUtc(iso, locale.value);
const key = (i: RelayItem) => `${i.origin}/${i.id}`;
/** The one whose answer is on its way: its buttons wait. */
const busy = ref("");
async function decide(i: RelayItem, pass: boolean) {
  busy.value = key(i);
  try {
    await decideRelay(i, pass);
  } finally {
    busy.value = "";
  }
}
const tone = (i: RelayItem) => (i.state === "delivered" ? "ok" : i.state === "review" ? "warn" : i.state === "refused" || i.state === "expired" ? "err" : "muted");
/** Why it ended, when that says more than the state does. */
const why = (i: RelayItem) => {
  const k = `relay.detail.${i.detail}`;
  return i.detail && !["accepted", "review", "expired"].includes(i.detail) && te(k) ? t(k) : "";
};
function openSettings() {
  settingsTabRequest.value = "relay";
  app.page = "settings";
}
</script>

<template>
  <div data-help="relay" class="relay-view">
    <div class="top">
      <div class="title">
        <h1>{{ t("relay.page.title") }}</h1>
        <span v-if="held" class="muted small count">{{ t("relay.page.held", held) }}</span>
      </div>
      <span class="grow"></span>
      <button type="button" class="quiet relay-open-settings" @click="openSettings">{{ t("relay.page.settings") }}</button>
    </div>
    <p class="muted small intro">{{ t("relay.page.body") }}</p>
    <p v-if="relay.settings && !relay.settings.on" class="warn small off" role="status">{{ t("relay.page.off") }}</p>
    <p v-if="relay.error" class="err small" role="alert">{{ relay.error }}</p>

    <p v-if="!items.length" class="empty muted">{{ t("relay.page.empty") }}</p>
    <ul v-else class="carried">
      <li v-for="i in items" :key="key(i)" class="card stack item" :data-relay="i.id" :data-state="i.state">
        <div class="head">
          <span class="mono route">{{ t("relay.page.route", { origin: i.origin, destination: i.destination }) }}</span>
          <span :class="['small', 'state', tone(i)]">{{ t(`relay.state.${i.state}`) }}</span>
        </div>
        <p v-if="i.text !== null" class="text">{{ i.text }}</p>
        <p v-else class="muted small gone">{{ t("relay.page.textGone") }}</p>
        <p v-if="i.signature" :class="['small', 'signed', i.signature]">{{ t(`relay.signed.${i.signature}`, { peer: i.origin }) }}</p>
        <p v-if="why(i)" class="small muted">{{ why(i) }}</p>
        <p class="small muted facts">
          <span>{{ t("relay.page.written", { time: when(i.writtenUtc) }) }}</span>
          <span v-if="i.from && i.from !== i.origin">{{ t("relay.page.from", { peer: i.from }) }}</span>
          <span v-if="i.next && i.next !== i.destination">{{ t("relay.page.next", { peer: i.next }) }}</span>
          <span v-if="isHeld(i)">{{ t("relay.page.until", { time: when(i.expiresUtc) }) }}</span>
        </p>
        <div v-if="isHeld(i)" class="actions">
          <button v-if="i.state === 'review'" v-needs="'decideRelay'" type="button" class="primary pass" :disabled="busy === key(i)" @click="decide(i, true)">{{ t("relay.page.pass") }}</button>
          <button v-if="i.state === 'waiting'" v-needs="'call'" type="button" class="call-next" :disabled="!canCall || linkPeer === i.next || !relay.settings?.on" @click="callStation(i.next)">{{ t("relay.page.call", { peer: i.next }) }}</button>
          <button v-needs="'decideRelay'" type="button" class="quiet refuse" :disabled="busy === key(i)" @click="decide(i, false)">{{ t("relay.page.refuse") }}</button>
        </div>
      </li>
    </ul>
  </div>
</template>

<style scoped>
.relay-view { padding: calc(var(--space) * 3); overflow-y: auto; height: 100%; display: grid; gap: calc(var(--space) * 1.5); align-content: start; }
.relay-view p { margin: 0; }
.top { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space) calc(var(--space) * 1.5); }
.title { display: flex; align-items: baseline; gap: var(--space); }
.title h1 { margin: 0; }
.grow { flex: 1; }
.intro { max-width: 80ch; }
.empty { text-align: center; margin-top: calc(var(--space) * 4); }
.carried { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--space); max-width: 860px; }
.head { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px 12px; }
.route { font-weight: 650; }
.state { font-weight: 600; }
.text { white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.6; }
.signed { color: var(--text-2); font-weight: 600; }
.signed.verified { color: var(--success); }
.signed.mismatch { color: var(--warning); }
.facts { display: flex; flex-wrap: wrap; gap: 2px 14px; }
.actions { display: flex; flex-wrap: wrap; gap: 8px; }
</style>

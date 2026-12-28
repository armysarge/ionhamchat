<script setup lang="ts">
// The net this station runs, takes part in or hears: the numbered list, what
// was said, and the operator's next step. The person who runs it decides every
// step; the app writes the messages.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import type { NetStation } from "../bindings/NetStation";
import type { NetTraffic } from "../bindings/NetTraffic";
import { isCallsign } from "../callsignLimit";
import { exportNet } from "../exports";
import { describeTuning } from "../extras";
import { NET_REPORT_MAX, NET_TRAFFIC, bytesOf, hm, netSays, netStand, nextInLine, toConfirm } from "../nets";
import { planModemNames } from "../plans";
import { activeProfile, discovery, discoveryError, gapLeftFor, gapTitle, modemState, netDo, nets, sendBroadcastMessage, txWait } from "../store";
import { describeError } from "../api";
import GapTime from "./GapTime.vue";
import Switch from "./Switch.vue";

const { t } = useI18n();
const { busy, run } = useBusy();
const n = computed(() => nets.current!);
const me = computed(() => activeProfile.value?.callsign.toUpperCase() ?? "");
const running = computed(() => !n.value.closedUtc);
const mine = computed(() => n.value.mine);
const ended = computed(() => n.value.ended ?? "closed");
const joined = computed(() => ["waiting", "sent", "in"].includes(n.value.me));
const myTurn = computed(() => n.value.turn === me.value);
const myNo = computed(() => n.value.stations.find((s) => s.call === me.value)?.no ?? null);
const idle = computed(() => modemState.value === "ready" || modemState.value === "listening");
/** As every broadcast message: one at a time, one a minute, and only while idle. */
const canSend = computed(() => idle.value && !busy.value && !discovery.onAir && !txWait.value && !gapLeftFor("message"));
const why = computed(() => gapTitle("message") || (idle.value ? "" : t("strip.idleOnly")));

const next = computed(() => nextInLine(n.value));
const fresh = computed(() => toConfirm(n.value));
/** The latest at the bottom, as in a chat. */
const lines = computed(() => n.value.lines.slice(-50).map((l) => ({ ...l, says: netSays(l) })));
const stationTitle = computed(() => n.value.name || t("nets.unnamed", { call: n.value.netCall }));

const adding = ref(false);
const addCall = ref("");
const addTraffic = ref<NetTraffic>("none");
const traffic = ref<NetTraffic>("none");
const closing = ref(false);
const text = ref("");
watch(() => n.value.id + n.value.netCall + n.value.openedUtc, () => {
  text.value = n.value.report;
  traffic.value = n.value.traffic;
  adding.value = closing.value = false;
}, { immediate: true });
const over = computed(() => bytesOf(text.value) > NET_REPORT_MAX);

const add = () =>
  run(async () => {
    if (await netDo({ do: "add", call: addCall.value.trim(), traffic: addTraffic.value })) return;
    addCall.value = "";
    addTraffic.value = "none";
    adding.value = false;
  });
const close = (silently: boolean) =>
  run(async () => {
    if (!(await netDo({ do: "close", silently }))) closing.value = false;
  });
const say = () =>
  run(async () => {
    await sendBroadcastMessage(text.value);
    if (!discoveryError.message) text.value = "";
  });
const onTurn = (e: Event) => {
  const on = (e.target as HTMLInputElement).checked;
  return run(() => netDo({ do: "report", text: text.value, onTurn: on }));
};
// The report went out by itself: the box is free again.
watch(() => n.value.reportOnTurn, (on, was) => {
  const last = n.value.lines[n.value.lines.length - 1];
  if (was && !on && last?.call === me.value && last.text === text.value.trim()) text.value = "";
});
const saved = ref<number | null>(null);
const save = () =>
  run(async () => {
    try {
      saved.value = await exportNet(n.value);
    } catch (e) {
      nets.error = describeError(e);
    }
  });
const tone = (s: NetStation) => ({ now: "now", done: "ok", new: "warn", again: "warn", silent: "warn", left: "muted", next: "", waiting: "muted" })[netStand(n.value, s)];
</script>

<template>
  <section data-help="net" class="net" :aria-label="stationTitle" :data-net="n.netCall" :data-running="running">
    <header>
      <div>
        <h2>{{ stationTitle }}</h2>
        <p class="small muted facts">
          <span>{{ t(mine ? "nets.byYou" : "nets.by", { call: n.netCall }) }}</span>
          <span v-if="n.freqHz" class="mono">{{ describeTuning({ freqHz: n.freqHz, mode: "" }) }}</span>
          <span v-if="n.modem">{{ planModemNames[n.modem] ?? n.modem }}</span>
          <span>{{ t("nets.since", { time: hm(n.openedUtc) }) }}</span>
          <span v-if="n.closedUtc" class="net-ended">{{ t(`nets.ended.${ended}`, { time: hm(n.closedUtc) }) }}</span>
        </p>
      </div>
      <div class="head-actions">
        <template v-if="!running">
          <button v-if="n.id" type="button" v-needs="'exportNet'" class="net-export" :disabled="busy" @click="save">{{ t("nets.csv") }}</button>
          <button type="button" v-needs="'netDo'" class="primary net-dismiss" :disabled="busy" @click="run(() => netDo({ do: 'dismiss', id: n.id }))">{{ t("nets.putAside") }}</button>
        </template>
        <template v-else-if="mine">
          <button v-if="!closing" type="button" v-needs="'netDo'" class="net-close" @click="closing = true">{{ t("nets.close") }}</button>
          <template v-else>
            <button type="button" class="danger net-close-yes" :disabled="!canSend" :title="why || undefined" @click="close(false)">{{ t("nets.closeTell") }}<GapTime kind="message" /></button>
            <button type="button" class="net-close-silent" :disabled="busy" @click="close(true)">{{ t("nets.closeSilent") }}</button>
            <button type="button" class="quiet" @click="closing = false">{{ t("nets.goOn") }}</button>
          </template>
        </template>
        <button v-else-if="!joined" type="button" v-needs="'netDo'" class="quiet net-dismiss" :disabled="busy" @click="run(() => netDo({ do: 'dismiss', id: n.id }))">{{ t("nets.notInterested") }}</button>
        <button v-else type="button" v-needs="'netDo'" class="net-leave" :disabled="n.me === 'waiting' ? busy : !canSend" :title="n.me === 'waiting' ? undefined : why || undefined" @click="run(() => netDo({ do: 'leave' }))">
          {{ t(n.me === "waiting" ? "nets.takeBack" : "nets.leave") }}<GapTime v-if="n.me !== 'waiting'" kind="message" />
        </button>
      </div>
    </header>
    <p v-if="nets.error" class="err small" role="alert">{{ nets.error }}</p>
    <p v-if="saved !== null" class="small muted" role="status">{{ t("nets.saved") }}</p>

    <!-- What a station in somebody else's net does. -->
    <div v-if="running && !mine" class="card part">
      <template v-if="!joined">
        <p>{{ t(n.me === "left" ? "nets.youLeft" : "nets.invite", { call: n.netCall }) }}</p>
        <div class="row">
          <label class="inline"><span>{{ t("nets.traffic.label") }}</span>
            <select v-model="traffic" class="net-traffic"><option v-for="x in NET_TRAFFIC" :key="x" :value="x">{{ t(`nets.traffic.${x}`) }}</option></select>
          </label>
          <button type="button" v-needs="'netDo'" class="primary net-check-in" :disabled="busy || !idle" @click="run(() => netDo({ do: 'checkIn', traffic }))">{{ t("nets.checkIn") }}</button>
        </div>
        <p class="small muted">{{ t("nets.checkInHint") }}</p>
      </template>
      <template v-else>
        <p class="stand" role="status">
          <b v-if="n.me === 'waiting'">{{ t("nets.me.waiting") }}</b>
          <b v-else-if="n.me === 'sent'">{{ t("nets.me.sent", { call: n.netCall }) }}</b>
          <b v-else-if="myTurn" class="mine-now">{{ t("nets.me.turn") }}</b>
          <b v-else-if="n.then === me">{{ t("nets.me.next", { n: myNo }) }}</b>
          <b v-else>{{ t("nets.me.in", { n: myNo }) }}</b>
        </p>
        <button v-if="n.me === 'sent'" type="button" v-needs="'netDo'" class="net-check-in" :disabled="busy || !idle" @click="run(() => netDo({ do: 'checkIn', traffic: n.traffic }))">{{ t("nets.checkInAgain") }}</button>
      </template>
    </div>

    <div class="cols">
      <div class="card stations">
        <h3 class="label">{{ t("nets.stations", { n: n.stations.filter((s) => !s.leftUtc).length }) }}</h3>
        <p v-if="!n.stations.length" class="muted small">{{ t(mine ? "nets.nobodyMine" : "nets.nobody") }}</p>
        <ul v-else class="list">
          <li v-for="s in n.stations" :key="s.call" :class="{ current: netStand(n, s) === 'now' }" :data-station="s.call" :data-stand="netStand(n, s)">
            <span class="mono no">{{ s.no ?? "" }}</span>
            <b class="mono call">{{ s.call }}</b>
            <span class="marks">
              <span v-if="s.traffic !== 'none'" :class="['chip', s.traffic]">{{ t(`nets.traffic.${s.traffic}`) }}</span>
              <span v-if="s.byHand" class="small muted">{{ t("nets.byHand") }}</span>
            </span>
            <span :class="['small', 'where', tone(s)]">{{ t(`nets.stand.${netStand(n, s)}`) }}</span>
            <span v-if="mine && running && !s.leftUtc" class="row-actions">
              <button v-if="s.no !== null && s.call !== next && netStand(n, s) !== 'now'" type="button" v-needs="'netDo'" class="quiet small net-give" :disabled="!canSend" :title="why || undefined" @click="run(() => netDo({ do: 'next', call: s.call }))">{{ t("nets.give") }}</button>
              <button type="button" v-needs="'netDo'" class="quiet small net-remove" :disabled="busy" :aria-label="t('nets.removeCall', { call: s.call })" @click="run(() => netDo({ do: 'remove', call: s.call }))">{{ t("nets.remove") }}</button>
            </span>
          </li>
        </ul>
        <template v-if="mine && running">
          <div class="row">
            <button type="button" v-needs="'netDo'" class="primary net-next" :disabled="!canSend || !next" :title="why || undefined" @click="run(() => netDo({ do: 'next', call: null }))">{{ next ? t("nets.next", { call: next }) : t("nets.nextNone") }}<GapTime v-if="next" kind="message" /></button>
            <button type="button" v-needs="'netDo'" class="net-confirm" :disabled="!canSend || !fresh" :title="why || undefined" @click="run(() => netDo({ do: 'confirm' }))">{{ t("nets.confirm", { n: fresh }, fresh) }}</button>
            <button v-if="!adding" type="button" v-needs="'netDo'" class="net-add" @click="adding = true">{{ t("nets.add") }}</button>
            <button type="button" v-needs="'netDo'" class="quiet net-again" :disabled="!canSend || !n.name" :title="why || undefined" @click="run(() => netDo({ do: 'open', name: n.name }))">{{ t("nets.openAgain") }}</button>
          </div>
          <form v-if="adding" class="row add" @submit.prevent="add">
            <label class="inline"><span>{{ t("plans.form.peer") }}</span><input v-model="addCall" class="mono net-add-call" maxlength="15" autocomplete="off" spellcheck="false" /></label>
            <label class="inline"><span>{{ t("nets.traffic.label") }}</span>
              <select v-model="addTraffic"><option v-for="x in NET_TRAFFIC" :key="x" :value="x">{{ t(`nets.traffic.${x}`) }}</option></select>
            </label>
            <button type="submit" class="primary net-add-yes" :disabled="busy || !isCallsign(addCall.trim().toUpperCase())">{{ t("nets.addYes") }}</button>
            <button type="button" class="quiet" @click="adding = false">{{ t("settings.cancel") }}</button>
          </form>
          <p class="small muted">{{ t("nets.pace") }}</p>
        </template>
      </div>

      <div class="side">
        <div v-if="running && (mine || n.me === 'in')" class="card report">
          <label><span class="label">{{ t(mine ? "nets.sayMine" : "nets.say") }}</span>
            <input v-model="text" class="net-text" maxlength="80" autocomplete="off" :disabled="n.reportOnTurn" />
          </label>
          <p :class="['small', over ? 'err' : 'muted']">{{ t("broadcast.bytes", { n: bytesOf(text), max: NET_REPORT_MAX }) }}</p>
          <label v-if="!mine" class="inline">
            <Switch v-needs="'netDo'" input-class="net-on-turn" :checked="n.reportOnTurn" :disabled="busy || (!n.reportOnTurn && (!bytesOf(text) || over))" @change="onTurn" />
            <span>{{ t("nets.onTurn") }}</span>
          </label>
          <div class="row">
            <button type="button" v-needs="'sendBroadcastMessage'" :class="['net-say', { primary: myTurn }]" :disabled="!canSend || !bytesOf(text) || over || n.reportOnTurn" :title="why || undefined" @click="say">{{ t("nets.sendNow") }}<GapTime kind="message" /></button>
          </div>
          <p v-if="discoveryError.message" class="err small" role="alert">{{ discoveryError.message }}</p>
        </div>
        <div class="card heard-in-net">
          <h3 class="label">{{ t("nets.heard") }}</h3>
          <p v-if="!lines.length" class="muted small">{{ t("nets.nothing") }}</p>
          <ol v-else class="list">
            <li v-for="(l, i) in lines" :key="l.atUtc + i"><span class="mono small muted">{{ hm(l.atUtc) }}</span> <b class="mono">{{ l.call }}</b> <span class="text">{{ l.says ? t(`nets.says.${l.says.key}`, l.says.params) : l.text }}</span></li>
          </ol>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.net { display: grid; gap: calc(var(--space) * 1.5); max-width: 1100px; }
.net p, .net h2, .net h3 { margin: 0; }
header { display: flex; flex-wrap: wrap; justify-content: space-between; gap: var(--space); align-items: start; }
.facts { display: flex; flex-wrap: wrap; gap: 2px 14px; }
.head-actions, .row { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.cols { display: grid; grid-template-columns: minmax(0, 3fr) minmax(0, 2fr); gap: calc(var(--space) * 1.5); align-items: start; }
.side, .card { display: grid; gap: var(--space); align-content: start; }
.side { gap: calc(var(--space) * 1.5); }
.list { list-style: none; margin: 0; padding: 0; }
.stations li { display: grid; grid-template-columns: 2.5ch auto auto minmax(0, 1fr); gap: 2px 12px; align-items: center; padding: 8px; border-top: 1px solid var(--border); }
.stations li.current { background: var(--raised); box-shadow: inset 3px 0 0 var(--accent); }
.marks { min-width: 9ch; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
.chip { border: 1px solid currentColor; border-radius: 999px; padding: 0 8px; font-size: calc(12px * var(--font-scale)); font-weight: 600; color: var(--warning); }
.where { text-align: end; }
.where.now, .mine-now { color: var(--accent); font-weight: 700; }
.row-actions { grid-column: 2 / -1; display: flex; gap: 6px; justify-content: flex-end; }
.inline { display: flex; flex-direction: row; align-items: center; gap: 8px; }
.add { padding-top: var(--space); border-top: 1px solid var(--border); }
.report label:not(.inline) { display: grid; gap: 4px; }
.report input.net-text { width: 100%; min-width: 0; }
.heard-in-net .list { display: grid; gap: 6px; max-height: 340px; overflow-y: auto; }
.text { overflow-wrap: anywhere; }
@media (max-width: 860px) { .cols { grid-template-columns: minmax(0, 1fr); } }
</style>

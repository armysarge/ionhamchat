<script setup lang="ts">
// A planned contact whose time has come, over every page, and one that passed
// while the app was closed. It says where to be and offers the next step; the
// operator makes the call.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import type { PlanView } from "../bindings/PlanView";
import { describeTuning } from "../extras";
import { planModem, planModemNames, planStrip, planUtc } from "../plans";
import { rigFreq, rigUp } from "../rig";
import { app, activeProfile, callStation, canCall, linkPeer, netDo, nets, planDo, plans, session, snapshot, stationSwitchBlocked, switchModem } from "../store";
import { describeError } from "../api";
import { openChat } from "../stationMenu";

const { t, locale } = useI18n();
const { busy, run } = useBusy();
const shown = computed(() => planStrip(plans.items));
const when = (iso: string) => {
  const u = planUtc(iso, locale.value);
  return `${u.day} ${u.time}`;
};
const linked = (p: PlanView) => (session.value?.peer ?? linkPeer.value) === p.peer;
const receiveOnly = computed(() => !!snapshot.value?.receiveOnly);
/** The radio is not known to be there: the operator tunes it. */
const tuneTo = (p: PlanView) => !linked(p) && p.moved !== "yes" && rigFreq.value !== p.freqHz;

/** The app still moves it, once the station is idle. */
const moving = (p: PlanView) => p.moveRadio && p.moved === "no" && rigUp.value;

/** The agreed modem is another one than this station uses now. */
const otherModem = (p: PlanView) => {
  const mine = planModem(activeProfile.value?.modem);
  return !!p.modem && !!mine && p.modem !== mine && !linked(p);
};
const target = (p: PlanView) => snapshot.value?.stationModems.slice(1).find((m) => planModem(m) === p.modem);
const change = (p: PlanView) =>
  run(async () => {
    const m = target(p);
    if (!m) return;
    try {
      await switchModem(m);
    } catch (e) {
      plans.error = describeError(e);
    }
  });
async function callNow(p: PlanView) {
  await openChat(p.peer);
  await callStation(p.peer);
}
/** A net of ours that has not been opened yet. */
const toOpen = (p: PlanView) => p.kind === "net" && p.iCall && !(nets.current?.mine && !nets.current.closedUtc);
const openNet = (p: PlanView) =>
  run(async () => {
    app.page = "planned";
    await netDo({ do: "open", name: p.note });
  });
const finish = (p: PlanView, goBack: boolean) => run(() => planDo({ type: "finishPlan", peer: p.peer, id: p.id, goBack }));
const dismiss = (p: PlanView) => run(() => planDo({ type: "dismissPlan", peer: p.peer, id: p.id }));
</script>

<template>
  <template v-for="p in shown" :key="p.peer + p.id">
    <div v-if="p.active" data-help="plan-now" class="banner info plan-now" role="status" :data-plan="p.id">
      <span class="what">
        <b v-if="p.kind === 'net'">{{ t("nets.now.title", { name: p.note || p.peer }) }}</b>
        <i18n-t v-else keypath="plans.now.title" tag="b" scope="global"><template #peer><span class="mono">{{ p.peer }}</span></template></i18n-t>
        <span class="mono">{{ planUtc(p.startUtc, locale).time }} UTC · {{ describeTuning(p) }}</span>
      </span>
      <span v-if="p.kind === 'net'">{{ t(p.iCall ? "nets.now.youOpen" : "nets.now.theyOpen", { call: p.peer }) }}</span>
      <span v-else-if="!linked(p)">{{ t(p.iCall ? "plans.now.youCall" : "plans.now.theyCall", { peer: p.peer }) }}</span>
      <span v-if="tuneTo(p)" class="warn plan-tune">{{ t(moving(p) ? "plans.now.moving" : "plans.now.tune", { freq: describeTuning(p) }) }}</span>
      <span v-if="p.kind !== 'net' && !p.iCall && receiveOnly && !linked(p)" class="warn plan-deaf">{{ t("plans.now.receiveOnly", { peer: p.peer }) }}</span>
      <template v-if="otherModem(p)">
        <span class="warn">{{ t(target(p) ? "plans.now.modem" : "plans.now.noModem", { modem: planModemNames[p.modem] ?? p.modem }) }}</span>
        <button v-if="target(p)" v-needs="'switchModem'" class="plan-modem-switch" :disabled="busy || stationSwitchBlocked" @click="change(p)">{{ t("plans.now.switch", { modem: planModemNames[p.modem] ?? p.modem }) }}</button>
      </template>
      <button v-if="p.kind !== 'net' && p.iCall && !linked(p)" v-needs="'call'" class="primary plan-call" :disabled="!canCall" @click="callNow(p)">{{ t("stationMenu.call", { callsign: p.peer }) }}</button>
      <button v-if="toOpen(p)" v-needs="'netDo'" class="primary plan-open-net" :disabled="busy" @click="openNet(p)">{{ t("nets.open") }}</button>
      <button v-if="p.moved === 'yes' && p.fromHz" v-needs="'finishPlan'" class="plan-back" :disabled="busy" @click="finish(p, true)">{{ t("plans.now.back", { freq: describeTuning({ freqHz: p.fromHz, mode: "" }) }) }}</button>
      <button v-needs="'finishPlan'" class="quiet plan-finish" :disabled="busy" @click="finish(p, false)">{{ t("plans.now.finish") }}</button>
      <span v-if="plans.error" class="err small" role="alert">{{ plans.error }}</span>
    </div>
    <p v-else data-help="plan-now" class="banner warn plan-missed" role="status" :data-plan="p.id">
      {{ p.kind === "net" ? t("nets.now.missed", { name: p.note || p.peer, time: when(p.missedUtc!) }) : t("plans.now.missed", { peer: p.peer, time: when(p.missedUtc!) }) }}
      <button v-needs="'dismissPlan'" class="quiet" :disabled="busy" @click="dismiss(p)">{{ t("banner.dismiss") }}</button>
    </p>
  </template>
</template>

<style scoped>
/* As App.vue's banners. */
.banner {
  flex: none; margin: 0; padding: 6px calc(var(--space) * 2); border-bottom: 1px solid var(--border);
  background: var(--raised); display: flex; gap: var(--space) calc(var(--space) * 1.5); align-items: center; flex-wrap: wrap;
}
.info { border-left: 3px solid var(--accent); }
.plan-missed { border-left: 3px solid var(--warning); }
.what { display: inline-flex; flex-wrap: wrap; gap: 2px var(--space); align-items: baseline; }
</style>

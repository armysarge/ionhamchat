<script setup lang="ts">
// Planned contacts (plan/1): what other stations propose, what is agreed, what
// waits for an answer, and the past. Times are in UTC with this computer's
// time beside them.
import { computed, onMounted, reactive, ref } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import type { PlanView } from "../bindings/PlanView";
import Switch from "../components/Switch.vue";
import { describeTuning } from "../extras";
import NetPanel from "../components/NetPanel.vue";
import GapTime from "../components/GapTime.vue";
import type { NetView } from "../bindings/NetView";
import { describeError } from "../api";
import { exportNet } from "../exports";
import { NET_NAME_MAX, bytesOf, hm } from "../nets";
import { planAnother, planNet, planWith } from "../planForm";
import { planDetail, planGroups, planLocal, planModemNames, planUtc } from "../plans";
import { rigUp } from "../rig";
import { discovery, gapLeftFor, gapTitle, modemState, netDo, nets, planDo, plans, reloadNets, reloadPlans, txWait } from "../store";

const { t, locale } = useI18n();
const { busy, run } = useBusy();
onMounted(() => {
  void reloadPlans();
  void reloadNets();
});

const groups = computed(() => planGroups(plans.items));
const lists = computed(() =>
  [
    { id: "offers", title: t("plans.group.offers"), items: groups.value.offers },
    { id: "coming", title: t("plans.group.coming"), items: groups.value.coming },
    { id: "waiting", title: t("plans.group.waiting"), items: groups.value.waiting },
    { id: "past", title: t("plans.group.past"), items: groups.value.past },
  ].filter((g) => g.items.length),
);
const key = (p: PlanView) => `${p.peer}/${p.id}`;
/** An offer's "move my radio", as set before Accept. */
const move = reactive<Record<string, boolean>>({});
const moves = (p: PlanView) => (p.state === "offered" ? (move[key(p)] ?? rigUp.value) : p.moveRadio);
function setMove(p: PlanView, e: Event) {
  const on = (e.target as HTMLInputElement).checked;
  if (p.state === "offered") move[key(p)] = on;
  else void run(() => planDo({ type: "setPlanRadio", peer: p.peer, id: p.id, on }));
}
/** The one that is about to be called off: asked once more. */
const asking = ref("");
const stands = (p: PlanView) => p.state === "agreed" || p.state === "own";
const answer = (p: PlanView, accept: boolean) => run(() => planDo({ type: "answerPlan", peer: p.peer, id: p.id, accept, moveRadio: accept && moves(p) }));
const cancel = (p: PlanView) => {
  asking.value = "";
  return run(() => planDo({ type: "cancelPlan", peer: p.peer, id: p.id }));
};
const keep = (p: PlanView) => run(() => planDo({ type: "keepPlan", peer: p.peer, id: p.id }));
const remove = (p: PlanView) => run(() => planDo({ type: "dismissPlan", peer: p.peer, id: p.id }));
const tone = (p: PlanView) => (p.state === "agreed" ? "ok" : p.state === "offered" ? "warn" : p.state === "missed" ? "err" : "muted");
const isNet = (p: PlanView) => p.kind === "net";
const state = (p: PlanView) => (isNet(p) && (p.state === "own" || p.state === "offered") ? `nets.state.${p.state}` : `plans.state.${p.state}`);

// A net now. It is on the page once its first message has gone out.
const opening = ref(false);
const name = ref("");
const running = computed(() => !!nets.current && !nets.current.closedUtc && (nets.current.mine || ["waiting", "sent", "in"].includes(nets.current.me)));
const idle = computed(() => modemState.value === "ready" || modemState.value === "listening");
const canSend = computed(() => idle.value && !busy.value && !discovery.onAir && !txWait.value && !gapLeftFor("message"));
const why = computed(() => gapTitle("message") || (idle.value ? undefined : t("strip.idleOnly")));
function startOpening() {
  name.value ||= nets.past.find((n) => n.mine)?.name ?? "";
  opening.value = true;
}
const open = () =>
  run(async () => {
    if (!(await netDo({ do: "open", name: name.value }))) opening.value = false;
  });
const announced = ref("");
const announce = (p: PlanView) =>
  run(async () => {
    announced.value = "";
    const failed = await netDo({ do: "announce", peer: p.peer, id: p.id });
    if (failed) plans.error = failed;
    else announced.value = p.id;
  });
const save = (n: NetView) => run(async () => void (await exportNet(n).catch((e) => (nets.error = describeError(e)))));
const minutes = (s: number) => Math.round(Math.abs(s) / 60);
</script>

<template>
  <div data-help="planned" class="planned-view">
    <div class="top">
      <h1>{{ t("nav.planned") }}</h1>
      <span class="grow"></span>
      <button v-if="!running && !opening" type="button" v-needs="'netDo'" class="net-open-now" @click="startOpening">{{ t("nets.openNow") }}</button>
      <button type="button" v-needs="'proposePlan'" class="net-plan" @click="planNet()">{{ t("nets.plan") }}</button>
      <button type="button" v-needs="'proposePlan'" class="primary plan-new" @click="planWith('')">{{ t("plans.form.title") }}</button>
    </div>
    <p class="muted small intro">{{ t("plans.intro") }}</p>
    <p v-if="plans.error" class="err small" role="alert">{{ plans.error }}</p>
    <form v-if="opening && !running" class="card opening" @submit.prevent="open">
      <label><span>{{ t("nets.name") }}</span><input v-model="name" class="net-name" maxlength="24" autocomplete="off" /></label>
      <button type="submit" class="primary net-open" :disabled="!canSend || !bytesOf(name) || bytesOf(name) > NET_NAME_MAX" :title="why">{{ t("nets.open") }}<GapTime kind="message" /></button>
      <button type="button" class="quiet" @click="opening = false">{{ t("settings.cancel") }}</button>
      <p v-if="bytesOf(name) > NET_NAME_MAX" class="field-error">{{ t("nets.nameBytes", { used: bytesOf(name), max: NET_NAME_MAX }) }}</p>
      <p class="muted small">{{ t("nets.openHint") }}</p>
    </form>
    <p v-if="nets.error && !nets.current" class="err small" role="alert">{{ nets.error }}</p>
    <NetPanel v-if="nets.current" />
    <p v-if="!lists.length && !nets.current && !nets.past.length" class="empty muted">{{ t("plans.empty") }}</p>

    <section v-for="g in lists" :key="g.id" class="group" :data-group="g.id" :aria-label="g.title">
      <h2>{{ g.title }}</h2>
      <ul>
        <li v-for="p in g.items" :key="key(p)" class="card plan" :data-plan="p.id" :data-state="p.state">
          <div class="when">
            <b class="mono">{{ planUtc(p.startUtc, locale).time }} <small>UTC</small></b>
            <span class="small">{{ planUtc(p.startUtc, locale).day }}</span>
            <span class="small muted">{{ t("plans.local", { time: planLocal(p.startUtc, locale) }) }}</span>
          </div>
          <div class="what">
            <p class="head"><b v-if="isNet(p)" class="net-title">{{ p.note || t("nets.unnamed", { call: p.peer }) }}</b><b v-else class="mono peer">{{ p.peer }}</b><span :class="['small', 'state', tone(p)]">{{ t(state(p)) }}</span></p>
            <p class="facts small">
              <span class="mono">{{ describeTuning(p) }}</span>
              <span v-if="p.modem">{{ planModemNames[p.modem] ?? p.modem }}</span>
              <span v-if="isNet(p)">{{ t(p.iCall ? "nets.byYou" : "nets.by", { call: p.peer }) }}</span>
              <span v-else>{{ t(p.iCall ? "plans.youCall" : "plans.theyCall", { peer: p.peer }) }}</span>
              <span v-if="p.repeat !== 'never'">{{ t(`plans.repeat.${p.repeat}`) }}</span>
            </p>
            <p v-if="p.note && !isNet(p)" class="note">{{ p.note }}</p>
            <p v-if="planDetail(p)" class="small muted detail">{{ t(planDetail(p)!, { peer: p.peer }) }}</p>
            <p v-if="p.clockOffS && g.id !== 'past'" class="small warn clock">{{ t("plans.clock", { peer: p.peer, n: minutes(p.clockOffS) }, minutes(p.clockOffS)) }}</p>
            <label v-if="g.id !== 'past'" class="radio small">
              <Switch v-needs="'setPlanRadio'" input-class="plan-radio" :checked="moves(p)" :disabled="busy" @change="setMove(p, $event)" />
              <span>{{ t("plans.moveRadio") }}</span>
            </label>
          </div>
          <div class="actions">
            <template v-if="p.state === 'offered'">
              <button type="button" v-needs="'answerPlan'" class="primary plan-accept" :disabled="busy" @click="answer(p, true)">{{ t(isNet(p) ? "nets.addPlan" : "plans.accept") }}</button>
              <button v-if="!isNet(p)" type="button" v-needs="'proposePlan'" class="plan-another" :disabled="busy" @click="planAnother(p)">{{ t("plans.another") }}</button>
              <button type="button" v-needs="'answerPlan'" class="quiet plan-decline" :disabled="busy" @click="answer(p, false)">{{ t(isNet(p) ? "nets.notInterested" : "plans.decline") }}</button>
            </template>
            <template v-else-if="g.id !== 'past'">
              <template v-if="isNet(p) && p.iCall">
                <span v-if="announced === p.id" class="small muted" role="status">{{ t("nets.announced") }}</span>
                <button type="button" v-needs="'netDo'" class="net-announce" :disabled="!canSend" :title="why || t('nets.announceHint')" @click="announce(p)">{{ t("nets.announce") }}<GapTime kind="message" /></button>
              </template>
              <button v-if="p.state === 'proposed'" type="button" v-needs="'keepPlan'" class="plan-keep" :disabled="busy" @click="keep(p)">{{ t("plans.onlyMe") }}</button>
              <button v-if="asking !== key(p)" type="button" v-needs="'cancelPlan'" class="quiet plan-cancel" :disabled="busy" @click="stands(p) ? (asking = key(p)) : cancel(p)">{{ t("plans.cancel") }}</button>
              <template v-else>
                <span class="small">{{ t(p.state === "agreed" ? "plans.sureThem" : "plans.sure", { peer: p.peer }) }}</span>
                <button type="button" class="danger plan-cancel-yes" :disabled="busy" @click="cancel(p)">{{ t("plans.cancel") }}</button>
                <button type="button" class="quiet" @click="asking = ''">{{ t("plans.keep") }}</button>
              </template>
            </template>
            <button v-else-if="!p.untold" type="button" v-needs="'dismissPlan'" class="quiet plan-remove" :disabled="busy" @click="remove(p)">{{ t("plans.remove") }}</button>
          </div>
        </li>
      </ul>
    </section>

    <section v-if="nets.past.length" class="group past-nets" :aria-label="t('nets.past')">
      <h2>{{ t("nets.past") }}</h2>
      <ul>
        <li v-for="n in nets.past" :key="n.id" class="card past-net" :data-net="n.id">
          <span class="what"><b>{{ n.name || t("nets.unnamed", { call: n.netCall }) }}</b>
            <span class="small muted">{{ planUtc(n.openedUtc, locale).day }} {{ hm(n.openedUtc) }} UTC · {{ t(n.mine ? "nets.byYou" : "nets.by", { call: n.netCall }) }} · {{ t("nets.count", { n: n.stations.length }, n.stations.length) }}</span>
          </span>
          <button type="button" v-needs="'exportNet'" class="net-export" :disabled="busy" @click="save(n)">{{ t("nets.csv") }}</button>
          <button type="button" v-needs="'netDo'" class="quiet net-delete" :disabled="busy" @click="run(() => netDo({ do: 'dismiss', id: n.id }))">{{ t("plans.remove") }}</button>
        </li>
      </ul>
    </section>
  </div>
</template>

<style scoped>
.planned-view { padding: calc(var(--space) * 3); overflow-y: auto; height: 100%; display: grid; gap: calc(var(--space) * 1.5); align-content: start; }
.planned-view p { margin: 0; }
.top { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); max-width: 860px; }
.top h1 { margin: 0; }
.grow { flex: 1; }
.intro { max-width: 80ch; }
.opening { display: flex; flex-wrap: wrap; align-items: end; gap: 8px; max-width: 860px; }
.opening label { display: grid; gap: 4px; }
.opening p { flex-basis: 100%; }
.past-net { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.past-net .what { flex: 1; display: grid; gap: 2px; min-width: 200px; }
.empty { text-align: center; margin-top: calc(var(--space) * 4); }
.group { display: grid; gap: var(--space); max-width: 860px; }
.group ul { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--space); }
.plan { display: grid; grid-template-columns: 150px minmax(0, 1fr); gap: var(--space) calc(var(--space) * 2); }
.when { display: grid; align-content: start; gap: 2px; }
.when b { font-size: calc(18px * var(--font-scale)); }
.when small { font-weight: 400; color: var(--text-2); }
.plan > .what { display: grid; gap: 6px; align-content: start; }
.head { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 2px 12px; }
.state { font-weight: 600; }
.facts { display: flex; flex-wrap: wrap; gap: 2px 14px; color: var(--text-2); }
.note { overflow-wrap: anywhere; }
.radio { display: flex; flex-direction: row; align-items: center; gap: 8px; }
.actions { grid-column: 1 / -1; display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 8px; }
@media (max-width: 620px) { .plan { grid-template-columns: minmax(0, 1fr); } }
</style>

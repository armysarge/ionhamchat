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
import { planAnother, planWith } from "../planForm";
import { planDetail, planGroups, planLocal, planModemNames, planUtc } from "../plans";
import { rigUp } from "../rig";
import { planDo, plans, reloadPlans } from "../store";

const { t, locale } = useI18n();
const { busy, run } = useBusy();
onMounted(reloadPlans);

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
const minutes = (s: number) => Math.round(Math.abs(s) / 60);
</script>

<template>
  <div data-help="planned" class="planned-view">
    <div class="top">
      <h1>{{ t("nav.planned") }}</h1>
      <span class="grow"></span>
      <button type="button" v-needs="'proposePlan'" class="primary plan-new" @click="planWith('')">{{ t("plans.form.title") }}</button>
    </div>
    <p class="muted small intro">{{ t("plans.intro") }}</p>
    <p v-if="plans.error" class="err small" role="alert">{{ plans.error }}</p>
    <p v-if="!lists.length" class="empty muted">{{ t("plans.empty") }}</p>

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
            <p class="head"><b class="mono peer">{{ p.peer }}</b><span :class="['small', 'state', tone(p)]">{{ t(`plans.state.${p.state}`) }}</span></p>
            <p class="facts small">
              <span class="mono">{{ describeTuning(p) }}</span>
              <span v-if="p.modem">{{ planModemNames[p.modem] ?? p.modem }}</span>
              <span>{{ t(p.iCall ? "plans.youCall" : "plans.theyCall", { peer: p.peer }) }}</span>
              <span v-if="p.repeat !== 'never'">{{ t(`plans.repeat.${p.repeat}`) }}</span>
            </p>
            <p v-if="p.note" class="note">{{ p.note }}</p>
            <p v-if="planDetail(p)" class="small muted detail">{{ t(planDetail(p)!, { peer: p.peer }) }}</p>
            <p v-if="p.clockOffS && g.id !== 'past'" class="small warn clock">{{ t("plans.clock", { peer: p.peer, n: minutes(p.clockOffS) }, minutes(p.clockOffS)) }}</p>
            <label v-if="g.id !== 'past'" class="radio small">
              <Switch v-needs="'setPlanRadio'" input-class="plan-radio" :checked="moves(p)" :disabled="busy" @change="setMove(p, $event)" />
              <span>{{ t("plans.moveRadio") }}</span>
            </label>
          </div>
          <div class="actions">
            <template v-if="p.state === 'offered'">
              <button type="button" v-needs="'answerPlan'" class="primary plan-accept" :disabled="busy" @click="answer(p, true)">{{ t("plans.accept") }}</button>
              <button type="button" v-needs="'proposePlan'" class="plan-another" :disabled="busy" @click="planAnother(p)">{{ t("plans.another") }}</button>
              <button type="button" v-needs="'answerPlan'" class="quiet plan-decline" :disabled="busy" @click="answer(p, false)">{{ t("plans.decline") }}</button>
            </template>
            <template v-else-if="g.id !== 'past'">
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
  </div>
</template>

<style scoped>
.planned-view { padding: calc(var(--space) * 3); overflow-y: auto; height: 100%; display: grid; gap: calc(var(--space) * 1.5); align-content: start; }
.planned-view p { margin: 0; }
.top { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); max-width: 860px; }
.top h1 { margin: 0; }
.grow { flex: 1; }
.intro { max-width: 80ch; }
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

<script setup lang="ts">
// Plan a contact (plan/1): with whom, when, where and who calls. "Propose"
// sends it to the other station, now or on the next link; "Only for me" keeps
// it here. Nothing transmits by itself when the time comes.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import { isCallsign } from "../callsignLimit";
import { describeTuning } from "../extras";
import { closePlanForm, planForm } from "../planForm";
import {
  PLAN_MODEMS, PLAN_MODES, PLAN_NOTE_MAX, PLAN_REPEATS, firstGuess, noteBytes, planLocal, planModem, planModemNames, timeProblem, utcFields, utcOf,
} from "../plans";
import { loadFrequencies, rigFreq, rigUi, rigUp, shownMode } from "../rig";
import { NET_NAME_MAX } from "../nets";
import { activeProfile, chat, discovery, planDo } from "../store";
import { formatDigits, parseFreqInput } from "./freqStep";
import Modal from "./Modal.vue";
import Switch from "./Switch.vue";

const { t, locale } = useI18n();
const { busy, run } = useBusy();

const peer = ref("");
const date = ref("");
const time = ref("");
/** An entry of the frequency list, or "" for a typed one. */
const entry = ref("");
const typed = ref("");
const mode = ref("");
/** Filled in with the modem in use, so it only has to be touched to plan with another. */
const modem = ref("");
const iCall = ref(true);
const repeat = ref("never");
const note = ref("");
const moveRadio = ref(true);
const error = ref("");
const opened = ref(0);

const known = (m: string | null) => ((PLAN_MODES as readonly string[]).includes(m ?? "") ? (m ?? "") : "");
const typeIn = (hz: number) => {
  entry.value = rigUi.entries.find((e) => e.freqHz === hz && known(e.mode) === mode.value)?.id ?? "";
  typed.value = entry.value ? "" : formatDigits(hz);
};

watch(
  () => planForm.open,
  async (on) => {
    if (!on) return;
    const old = planForm.replaces;
    opened.value = Date.now();
    error.value = "";
    peer.value = planForm.peer;
    const start = old && Date.parse(old.startUtc) > opened.value ? new Date(old.startUtc) : firstGuess(opened.value);
    ({ date: date.value, time: time.value } = utcFields(start));
    modem.value = old?.modem || planModem(activeProfile.value?.modem);
    iCall.value = old?.iCall ?? true;
    repeat.value = old?.repeat ?? "never";
    note.value = old?.note ?? "";
    moveRadio.value = rigUp.value;
    mode.value = old ? old.mode : known(shownMode.value);
    const hz = old?.freqHz ?? rigFreq.value;
    entry.value = typed.value = "";
    if (hz) typeIn(hz);
    await loadFrequencies();
    // The list may only be here now; what was chosen meanwhile stays.
    if (hz && !entry.value && typed.value === formatDigits(hz)) typeIn(hz);
  },
);
// Another station: the form was about the last one.
watch(() => activeProfile.value?.id, closePlanForm);
watch(entry, (id) => {
  const e = rigUi.entries.find((x) => x.id === id);
  if (e) mode.value = known(e.mode);
});

const call = computed(() => peer.value.trim().toUpperCase());
const self = computed(() => call.value === activeProfile.value?.callsign.toUpperCase());
const names = computed(() => [...new Set([...chat.conversations.map((c) => c.peer), ...discovery.heard.map((h) => h.callsign)])]);
const start = computed(() => utcOf(date.value, time.value));
const problem = computed(() => timeProblem(start.value, opened.value));
const hz = computed(() => rigUi.entries.find((e) => e.id === entry.value)?.freqHz ?? parseFreqInput(typed.value));
const bytes = computed(() => noteBytes(note.value));
const max = computed(() => (planForm.net ? NET_NAME_MAX : PLAN_NOTE_MAX));
const ready = computed(() => (planForm.net ? bytes.value > 0 : isCallsign(call.value) && !self.value) && !problem.value && !!hz.value && bytes.value <= max.value);

const submit = (share: boolean) =>
  run(async () => {
    if (!ready.value) return;
    error.value = await planDo({
      type: "proposePlan",
      plan: {
        kind: planForm.net ? "net" : "contact", peer: planForm.net ? "" : call.value, startUtc: start.value!, freqHz: hz.value!, mode: mode.value, modem: modem.value, iCall: iCall.value,
        repeat: repeat.value, note: note.value.trim(), moveRadio: moveRadio.value, share, replaces: planForm.replaces?.id ?? null,
      },
    });
    if (!error.value) closePlanForm();
  });
</script>

<template>
  <Modal help="plan-form" :open="planForm.open" :title="t(planForm.net ? 'nets.plan' : planForm.replaces ? 'plans.form.another' : 'plans.form.title')" @close="closePlanForm">
    <form class="plan-form" @submit.prevent="submit(!planForm.net)">
      <label v-if="planForm.net" class="wide">
        <span>{{ t("nets.name") }}</span>
        <input v-model="note" class="net-name" maxlength="24" autocomplete="off" />
      </label>
      <label v-else class="wide">
        <span>{{ t("plans.form.peer") }}</span>
        <input v-model="peer" class="plan-peer mono" list="plan-stations" maxlength="15" autocomplete="off" spellcheck="false" :disabled="!!planForm.replaces" />
        <datalist id="plan-stations"><option v-for="c in names" :key="c" :value="c" /></datalist>
      </label>
      <p v-if="self && !planForm.net" class="field-error wide">{{ t("plans.form.self") }}</p>
      <label><span>{{ t("plans.form.date") }}</span><input v-model="date" class="plan-date" type="date" /></label>
      <label><span>{{ t("plans.form.time") }}</span><input v-model="time" class="plan-time" type="time" step="60" /></label>
      <p v-if="problem" class="field-error wide">{{ t(`plans.time.${problem}`) }}</p>
      <p v-else class="small muted wide plan-local">{{ t("plans.local", { time: planLocal(start!, locale) }) }}</p>
      <label>
        <span>{{ t("plans.form.freq") }}</span>
        <select v-model="entry" class="plan-entry">
          <option value="">{{ t("plans.form.otherFreq") }}</option>
          <option v-for="e in rigUi.entries" :key="e.id" :value="e.id">{{ e.name }} · {{ describeTuning(e) }}</option>
        </select>
      </label>
      <label v-if="!entry">
        <span>{{ t("plans.form.typedFreq") }}</span>
        <input v-model="typed" class="plan-freq mono" inputmode="decimal" placeholder="14.105" autocomplete="off" />
      </label>
      <label>
        <span>{{ t("plans.form.mode") }}</span>
        <select v-model="mode" class="plan-mode">
          <option v-for="m in PLAN_MODES" :key="m" :value="m">{{ m || t("plans.form.modeAny") }}</option>
        </select>
      </label>
      <label>
        <span>{{ t("plans.form.modem") }}</span>
        <select v-model="modem" class="plan-modem">
          <option value="">{{ t("plans.form.modemAny") }}</option>
          <option v-for="m in PLAN_MODEMS" :key="m" :value="m">{{ planModemNames[m] }}</option>
        </select>
      </label>
      <label v-if="!planForm.net">
        <span>{{ t("plans.form.who") }}</span>
        <select v-model="iCall" class="plan-who">
          <option :value="true">{{ t("plans.form.iCall") }}</option>
          <option :value="false">{{ t("plans.form.theyCall") }}</option>
        </select>
      </label>
      <label>
        <span>{{ t("plans.form.repeat") }}</span>
        <select v-model="repeat" class="plan-repeat">
          <option v-for="r in PLAN_REPEATS" :key="r" :value="r">{{ t(`plans.repeat.${r}`) }}</option>
        </select>
      </label>
      <label v-if="!planForm.net" class="wide">
        <span>{{ t("plans.form.note") }}</span>
        <input v-model="note" class="plan-note" maxlength="64" autocomplete="off" />
      </label>
      <p v-if="bytes > max" class="field-error wide">{{ t(planForm.net ? "nets.nameBytes" : "plans.form.bytes", { used: bytes, max }) }}</p>
      <label class="wide">
        <Switch input-class="plan-move" :checked="moveRadio" @change="moveRadio = ($event.target as HTMLInputElement).checked" />
        <span>{{ t("plans.moveRadio") }}</span>
      </label>
      <p class="muted small wide">{{ t("plans.form.moveHint") }}</p>
      <p class="muted small wide">{{ t(planForm.net ? "nets.planHint" : "plans.form.sharing") }}</p>
      <p v-if="error" class="err small wide" role="alert">{{ error }}</p>
      <div class="actions wide">
        <button type="submit" v-needs="'proposePlan'" class="primary plan-send" :disabled="!ready || busy">{{ t(planForm.net ? "nets.planSave" : "plans.form.send") }}</button>
        <button v-if="!planForm.net" type="button" v-needs="'proposePlan'" class="plan-mine" :disabled="!ready || busy" @click="submit(false)">{{ t("plans.onlyMe") }}</button>
        <button type="button" class="quiet" @click="closePlanForm">{{ t("settings.cancel") }}</button>
      </div>
    </form>
  </Modal>
</template>

<style scoped>
.plan-form { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: calc(var(--space) * 1.25); align-items: end; }
.plan-form p { margin: 0; }
.wide { grid-column: 1 / -1; }
.plan-form input:not([type="checkbox"]), .plan-form select { width: 100%; min-width: 0; }
.actions { display: flex; flex-wrap: wrap; gap: 8px; justify-content: flex-end; }
@media (max-width: 460px) { .plan-form { grid-template-columns: minmax(0, 1fr); } }
</style>

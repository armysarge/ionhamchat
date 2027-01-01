<script setup lang="ts">
import { isPairedModem, pairedModemNames } from "../modems";
import { modemCapabilities } from "../store";
import ModemFeatures from "../components/ModemFeatures.vue";
import ModemPicker from "../components/ModemPicker.vue";
import ModemLaunchSettings from "../components/ModemLaunchSettings.vue";
import { info } from "../diag";
// Settings (docs/04 §4), in tabs (owner request, 18 Nov): Station (its
// information, macros and the Logbook preference), Profiles (and new ones from
// the same forms as first use), Rig (M3b), Notifications, This computer (A1), Appearance and
// About. The tab chosen is remembered in this window's storage. Areas not
// built yet (email, AI, GPS, EmComm) get their own tabs when they exist.
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { call, describeError } from "../api";
import { changeSwitch } from "../switchChange";
import type { StationProfile } from "../bindings/StationProfile";
import About from "../components/About.vue";
import DiagnosticsFile from "../components/DiagnosticsFile.vue";
import Licences from "../components/Licences.vue";
import GpsSettings from "../components/GpsSettings.vue";
import LoggingSettings from "../components/LoggingSettings.vue";
import MacroEditor from "../components/MacroEditor.vue";
import EncryptionSettings from "../components/EncryptionSettings.vue";
import NotificationSettings from "../components/NotificationSettings.vue";
import SoundSettings from "../components/SoundSettings.vue";
import ThisComputer from "../components/ThisComputer.vue";
import ChatSettings from "../components/ChatSettings.vue";
import Updates from "../components/Updates.vue";
import ProfileForms from "../components/ProfileForms.vue";
import AudioSettings from "../components/AudioSettings.vue";
import BusyTuning from "../components/BusyTuning.vue";
import BeaconSettings from "../components/BeaconSettings.vue";
import PskSettings from "../components/PskSettings.vue";
import FileSettings from "../components/FileSettings.vue";
import RelaySettings from "../components/RelaySettings.vue";
import RemoteAccess from "../components/RemoteAccess.vue";
import RigSettings from "../components/RigSettings.vue";
import StationInfo from "../components/StationInfo.vue";
import ThemePicker from "../components/ThemePicker.vue";
import LanguagePicker from "../components/LanguagePicker.vue";
import { activeProfile, flushDrafts, stationSwitchBlocked, setBusyDetect, snapshot } from "../store";
import Switch from "../components/Switch.vue";
import { builtin, settingsTabRequest } from "../builtin";
import type { WizardStep } from "../bindings/WizardStep";
import { restartWizard, wizard } from "../wizardState";
import { askToSwitch } from "../switchConfirmState";
import { SETTINGS_HELP } from "../help";
import { can, otherStation } from "../viewerState";
import LayoutPicker from "../components/LayoutPicker.vue";
import { hasSetting } from "../layout";
import { layout } from "../layoutState";

const { t } = useI18n();

const TABS = ["station", "profiles", "modem", "rig", "audio", "beacon", "chat", "files", "logging", "gps", "relay", "remote", "notifications", "encryption", "computer", "updates", "appearance", "about"] as const;
type Tab = (typeof TABS)[number];
/** About this computer, whichever station is on the screen. */
const OWN_TABS: readonly Tab[] = ["remote", "notifications", "computer", "updates", "appearance", "about"];
const TAB_KEY = "mc.settingsTab";
const tab = ref<Tab>(
  (() => {
    const asked = settingsTabRequest.value;
    settingsTabRequest.value = null;
    if ((TABS as readonly string[]).includes(asked ?? "")) return asked as Tab;
    try {
      const v = localStorage.getItem(TAB_KEY);
      return (TABS as readonly string[]).includes(v ?? "") ? (v as Tab) : "station";
    } catch {
      return "station";
    }
  })(),
);
// Asked for while Settings is already open (the strip's "Add a frequency…").
watch(settingsTabRequest, (asked) => {
  if (asked && (TABS as readonly string[]).includes(asked)) tab.value = asked as Tab;
  if (asked) settingsTabRequest.value = null;
});
watch(tab, (v) => {
  try {
    localStorage.setItem(TAB_KEY, v);
  } catch {
    // Storage may be unavailable: the tab then lasts for this run only.
  }
});
/** The pages of this layout, and always the one that is open: a button elsewhere may have led to it. */
const tabs = computed(() => TABS.filter((name) => hasSetting(layout.value, name, name === tab.value)));
const tabList = ref<HTMLElement | null>(null);
/** Arrow keys, Home and End move between tabs (and choose them). */
async function onTabKey(e: KeyboardEvent) {
  const all = tabs.value;
  const i = all.indexOf(tab.value);
  const moves: Record<string, number> = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: all.length - 1 };
  const next = moves[e.key];
  if (next === undefined) return;
  e.preventDefault();
  tab.value = all[(next + all.length) % all.length];
  await nextTick();
  tabList.value?.querySelector<HTMLElement>(`[aria-selected="true"]`)?.focus();
}

const error = ref("");
/** Listen before transmit: a failed change puts the switch back and says why (audit 2 M16). */
const lbtError = ref("");
async function changeBusyDetect(e: Event) {
  lbtError.value = "";
  const err = await changeSwitch(e, setBusyDetect);
  if (err) lbtError.value = describeError(err);
}
const working = ref(false);

async function act(step: () => Promise<unknown>) {
  working.value = true;
  error.value = "";
  try {
    await step();
  } catch (e) {
    error.value = describeError(e);
  } finally {
    working.value = false;
  }
}
const select = async (id: string | null) => {
  // Unsaved Station information or rig edits: asked first (audit 2 L39).
  if (!(await askToSwitch(id, activeProfile.value?.id))) return;
  flushDrafts(); // typed for this station: saved before it changes (audit 2 L22)
  return act(() => call({ type: "selectProfile", id }));
};
/** The profile whose Delete is waiting for a yes (docs/04 §5: destructive
 *  actions are explicit). */
const confirming = ref<string | null>(null);
const remove = (id: string) => {
  confirming.value = null;
  return act(() => call({ type: "deleteProfile", id }));
};
const where = (p: StationProfile) =>
  p.modem.kind === "simulator"
    ? info.value?.simulator === false
      ? t("profile.simulatorUnavailable")
      : t("settings.simulator")
    : p.modem.kind === "builtIn"
      ? t("settings.builtIn")
      : `${isPairedModem(p.modem) ? pairedModemNames[p.modem.kind] + " · " : ""}${p.modem.host}:${p.modem.controlPort}`;

/** Where a skipped wizard step is done instead (M5 §6). */
const STEP_TAB: Partial<Record<WizardStep, Tab>> = { station: "station", audio: "audio", rig: "rig", computer: "computer" };
const skippedSteps = computed(() => wizard.value?.skipped ?? []);
const setupError = ref("");
async function runSetup() {
  setupError.value = "";
  try {
    await restartWizard();
  } catch (e) {
    setupError.value = describeError(e);
  }
}
</script>

<template>
  <div data-help="settings" class="settings">
    <h1>{{ t("settings.title") }}</h1>
    <div ref="tabList" class="tabs" role="tablist" :aria-label="t('settings.tabs.aria')" @keydown="onTabKey">
      <button
        v-for="name in tabs"
        :id="`tab-${name}`"
        :key="name"
        role="tab"
        :data-help="SETTINGS_HELP[name]" :class="['tab', `tab-${name}`]"
        :aria-selected="tab === name"
        :aria-controls="`panel-${name}`"
        :tabindex="tab === name ? 0 : -1"
        @click="tab = name"
      >{{ t(`settings.tabs.${name}`) }}</button>
    </div>
    <p v-if="layout !== 'full'" class="muted small fewer">{{ t("layout.fewerSettings") }} <button type="button" data-help="layout" class="quiet small all-settings" @click="layout = 'full'">{{ t("layout.toFullTitle") }}</button></p>
    <!-- Whose settings these are, while the window shows another station. -->
    <p v-if="otherStation && !OWN_TABS.includes(tab)" class="small whose" role="status">
      {{ t("viewer.settingsOf", { name: otherStation.name }) }} <template v-if="otherStation.role !== 'settings'">{{ t("viewer.levelNeeded") }}</template>
    </p>
    <div v-show="tab === 'appearance'" :data-help="SETTINGS_HELP.appearance" id="panel-appearance" class="panel" role="tabpanel" aria-labelledby="tab-appearance">
    <section data-help="language" class="card stack" aria-labelledby="h-appearance">
      <h2 id="h-appearance">{{ t("appearance.title") }}</h2>
      <LanguagePicker />
      <p class="muted small">{{ t("appearance.hint") }}</p>
    </section>
    <LayoutPicker />
    <ThemePicker />
    </div>
    <div v-show="tab === 'station'" :data-help="SETTINGS_HELP.station" id="panel-station" class="panel" role="tabpanel" aria-labelledby="tab-station">
    <StationInfo />
    <PskSettings v-needs="'setPskReporter'" />
    <MacroEditor v-needs="'saveMacro'" class="span-all" />
    </div>
    <div v-show="tab === 'profiles'" :data-help="SETTINGS_HELP.profiles" id="panel-profiles" class="panel" role="tabpanel" aria-labelledby="tab-profiles">
    <section data-help="profiles" class="card stack span-all" aria-labelledby="h-profiles">
      <h2 id="h-profiles">{{ t("settings.stationProfiles") }}</h2>
      <p v-if="stationSwitchBlocked" class="warn small" role="status">{{ t("switching.busy") }}</p>
      <ul v-if="snapshot?.profiles.length" class="profiles">
        <li v-for="p in snapshot.profiles" :key="p.id" :class="{ active: p.id === snapshot.activeProfileId }">
          <span class="mono call">{{ p.callsign }}</span>
          <span class="muted small">{{ where(p) }}</span>
          <span v-if="p.id === snapshot.activeProfileId" class="ok small">{{ t("settings.inUse") }}</span>
          <span class="grow"></span>
          <template v-if="confirming === p.id">
            <p class="confirm small" role="alert">
              {{ t("settings.deleteQuestion", { callsign: p.callsign }) }}
              <template v-if="p.id === snapshot.activeProfileId">{{ t("settings.deleteInUse") }} </template>
              {{ t("settings.deleteKeeps") }}
              <template v-if="p.modem.kind !== 'existing'">{{ " " }}{{ t("settings.deleteKey") }}</template>
            </p>
            <button class="danger" :disabled="working || (stationSwitchBlocked && p.id === snapshot.activeProfileId)" @click="remove(p.id)">{{ t("settings.deleteConfirm", { callsign: p.callsign }) }}</button>
            <button :disabled="working" @click="confirming = null">{{ t("settings.cancel") }}</button>
          </template>
          <template v-else>
            <!-- Not mid-link, as the station strip's switch (audit 2 H1). -->
            <button v-if="p.id === snapshot.activeProfileId" v-needs="'selectProfile'" :disabled="working || stationSwitchBlocked" @click="select(null)">{{ t("settings.stopUsing") }}</button>
            <button v-else v-needs="'selectProfile'" :disabled="working || stationSwitchBlocked" @click="select(p.id)">{{ t("settings.use") }}</button>
            <button v-needs="'deleteProfile'" class="quiet" :disabled="working || (stationSwitchBlocked && p.id === snapshot.activeProfileId)" :aria-label="t('settings.deleteAria', { callsign: p.callsign })" @click="confirming = p.id">{{ t("settings.delete") }}</button>
          </template>
        </li>
      </ul>
      <p v-else class="muted">{{ t("settings.noProfile") }}</p>
      <p v-if="error" class="err" role="alert">{{ error }}</p>
    </section>
    <section data-help="setup-guide" v-needs="'setWizard'" class="card stack span-all setup" aria-labelledby="h-setup">
      <h2 id="h-setup">{{ t("settings.setup.title") }}</h2>
      <p class="muted small">{{ t("settings.setup.body") }}</p>
      <div v-if="skippedSteps.length" class="skipped-steps">
        <span class="small">{{ t("settings.setup.skipped") }}</span>
        <template v-for="s in skippedSteps" :key="s">
          <button v-if="STEP_TAB[s]" class="quiet small" :data-step="s" @click="tab = STEP_TAB[s]!">{{ t(`wizard.steps.${s}`) }}</button>
          <span v-else class="small" :data-step="s">{{ t(`wizard.steps.${s}`) }}</span>
        </template>
      </div>
      <div><button class="run-setup" @click="runSetup">{{ t("settings.setup.run") }}</button></div>
      <p v-if="setupError" class="err" role="alert">{{ setupError }}</p>
    </section>
    <h2 data-help="add-station" class="span-all">{{ t("settings.addStation") }}</h2>
    <ProfileForms v-needs="'saveProfile'" class="span-all" />
    </div>
    <div v-show="tab === 'modem'" :data-help="SETTINGS_HELP.modem" id="panel-modem" class="panel" role="tabpanel" aria-labelledby="tab-modem">
      <section data-help="modem-menu" v-if="modemCapabilities && activeProfile" class="card stack modem-features">
        <h2>{{ t("features.title") }} · {{ activeProfile.callsign }}</h2>
        <div><ModemPicker /></div>
        <p class="small muted">{{ t("features.hint") }}</p>
        <ModemFeatures />
      </section>
      <ModemLaunchSettings v-if="tab === 'modem' && can('setModemLaunch')" />
      <section data-help="modem-info" class="card stack modem-info" aria-labelledby="h-modem">
        <h2 id="h-modem">{{ t("modem.title") }}</h2>
        <template v-if="builtin?.available">
          <p class="mercury-version">{{ t("modem.mercury", { version: builtin.mercury || "?" }) }}</p>
          <p class="hamlib-version">{{ t("modem.hamlib", { version: builtin.hamlib || "?" }) }}</p>
          <p :class="['integrity', 'small', builtin.integrity ? 'err' : 'ok']" :role="builtin.integrity ? 'alert' : undefined">
            {{ builtin.integrity ?? t("modem.integrityOk") }}
          </p>
          <p class="muted small">{{ t("modem.note") }}</p>
        </template>
        <p v-else class="muted">{{ t("modem.none") }}</p>
      </section>
      <section data-help="listen-first" v-if="modemCapabilities?.busyControl !== false" class="card stack listen-before-tx" aria-labelledby="h-lbt">
        <h2 id="h-lbt">{{ t("modem.lbtTitle") }}</h2>
        <label class="switch-row">
          <span>{{ t("modem.lbt") }}<span class="hint">{{ t("modem.lbtHint") }}</span></span>
          <Switch v-needs="'setBusyDetect'" input-class="busy-detect" :checked="snapshot?.busyDetect ?? true" :disabled="!activeProfile" @change="changeBusyDetect" />
        </label>
        <p v-if="lbtError" class="err small" role="alert">{{ lbtError }}</p>
      </section>
      <BusyTuning v-needs="'setBusySettings'" v-if="activeProfile && modemCapabilities?.busyControl" />
    </div>
    <div v-show="tab === 'rig'" :data-help="SETTINGS_HELP.rig" id="panel-rig" class="panel" role="tabpanel" aria-labelledby="tab-rig">
      <RigSettings />
    </div>
    <div v-show="tab === 'audio'" :data-help="SETTINGS_HELP.audio" id="panel-audio" class="panel" role="tabpanel" aria-labelledby="tab-audio">
      <!-- Mounted only while shown: it asks the core for Mercury's devices every 2 s. -->
      <AudioSettings v-needs="'setAudio'" v-if="tab === 'audio'" />
    </div>
    <div v-show="tab === 'beacon'" :data-help="SETTINGS_HELP.beacon" id="panel-beacon" class="panel" role="tabpanel" aria-labelledby="tab-beacon">
      <p v-if="modemCapabilities?.broadcast === false" class="muted">{{ t("features.unsupported") }}</p>
      <BeaconSettings v-needs="'setBeaconFields'" v-else-if="tab === 'beacon'" />
    </div>
    <!-- Writing messages, asking before calling, and away: no longer under Appearance (owner, 9 Dec 2026). -->
    <div v-show="tab === 'chat'" :data-help="SETTINGS_HELP.chat" id="panel-chat" class="panel" role="tabpanel" aria-labelledby="tab-chat">
      <ChatSettings />
    </div>
    <div v-show="tab === 'files'" :data-help="SETTINGS_HELP.files" id="panel-files" class="panel" role="tabpanel" aria-labelledby="tab-files">
      <p v-if="modemCapabilities?.files === false" class="muted">{{ t("features.unsupported") }}</p>
      <FileSettings v-needs="'setFileSettings'" v-else />
    </div>
    <!-- Every modem: a finished contact is the same whichever made it. -->
    <div v-show="tab === 'logging'" :data-help="SETTINGS_HELP.logging" id="panel-logging" class="panel" role="tabpanel" aria-labelledby="tab-logging">
      <LoggingSettings v-if="tab === 'logging'" />
    </div>
    <!-- Every modem: the locator is the station's. -->
    <div v-show="tab === 'gps'" :data-help="SETTINGS_HELP.gps" id="panel-gps" class="panel" role="tabpanel" aria-labelledby="tab-gps">
      <GpsSettings v-if="tab === 'gps'" />
    </div>
    <!-- Every modem: relaying only uses the link. -->
    <div v-show="tab === 'relay'" :data-help="SETTINGS_HELP.relay" id="panel-relay" class="panel" role="tabpanel" aria-labelledby="tab-relay">
      <RelaySettings v-needs="'setRelaySettings'" v-if="tab === 'relay'" />
    </div>
    <div v-show="tab === 'remote'" :data-help="SETTINGS_HELP.remote" id="panel-remote" class="panel" role="tabpanel" aria-labelledby="tab-remote">
      <RemoteAccess v-if="tab === 'remote'" />
    </div>
    <div v-show="tab === 'notifications'" :data-help="SETTINGS_HELP.notifications" id="panel-notifications" class="panel" role="tabpanel" aria-labelledby="tab-notifications">
      <NotificationSettings />
      <SoundSettings v-if="tab === 'notifications'" />
    </div>
    <div v-show="tab === 'encryption'" :data-help="SETTINGS_HELP.encryption" id="panel-encryption" class="panel" role="tabpanel" aria-labelledby="tab-encryption">
      <p v-if="modemCapabilities?.encryption === false" class="muted">{{ t("features.unsupported") }}</p>
      <EncryptionSettings v-needs="'setSigningOn'" v-else />
    </div>
    <div v-show="tab === 'computer'" :data-help="SETTINGS_HELP.computer" id="panel-computer" class="panel" role="tabpanel" aria-labelledby="tab-computer">
      <ThisComputer v-if="tab === 'computer'" />
    </div>
    <div v-show="tab === 'updates'" :data-help="SETTINGS_HELP.updates" id="panel-updates" class="panel" role="tabpanel" aria-labelledby="tab-updates">
      <Updates />
    </div>
    <div v-show="tab === 'about'" :data-help="SETTINGS_HELP.about" id="panel-about" class="panel" role="tabpanel" aria-labelledby="tab-about">
      <About />
      <Licences />
      <DiagnosticsFile v-if="can('saveDiagnostics')" />
    </div>
  </div>
</template>

<style scoped>
.skipped-steps { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
.settings { padding: calc(var(--space) * 3); display: grid; gap: calc(var(--space) * 2); overflow-y: auto; overflow-x: hidden; height: 100%; align-content: start; min-width: 0; }
.tabs { display: flex; flex-wrap: wrap; gap: 2px; border-bottom: 1px solid var(--border); }
.tab { border: 1px solid transparent; border-bottom: 0; border-radius: var(--radius) var(--radius) 0 0; background: transparent; padding: 4px 12px; color: var(--text-2); }
.tab[aria-selected="true"] { border-color: var(--border); background: var(--surface); color: var(--text); font-weight: 600; margin-bottom: -1px; }
/* Sections sit side by side where they fit (owner, 20 Nov), packed like
   masonry (owner, 1 Dec): each column fills down, so a short card leaves no
   gap under it beside a tall one. Lists and multi-part forms, and a tab's
   only card, take the whole width. */
.panel { columns: min(100%, 440px) auto; column-gap: calc(var(--space) * 1.5); min-width: 0; }
.panel > :deep(*) { break-inside: avoid; margin: 0 0 calc(var(--space) * 1.5); box-sizing: border-box; max-width: 100%; }
/* Notifications and Sound sit side by side, and wrap under each other on a narrow window. */
#panel-notifications { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr)); gap: calc(var(--space) * 1.5); align-items: start; }
#panel-notifications > :deep(*) { margin: 0; }
.panel > :deep(.span-all), .panel > :deep(:only-child) { column-span: all; }
h1 { font-size: calc(20px * var(--font-scale)); }
.profiles { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
.profiles li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space); padding: 6px 8px; border-radius: 8px; background: var(--raised); }
.profiles li.active { outline: 1px solid var(--success); }
.call { font-weight: 650; }
.settings :deep(.lang select) { max-width: 24em; }
.confirm { flex-basis: 100%; color: var(--warning); }
</style>

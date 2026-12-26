<script setup lang="ts">
// First use (docs/04 §3): callsign and modem. Nothing transmits from here, but
// once a station is attached it answers incoming calls by itself, which means
// transmitting (D18): setup says so and offers to start in Receive only.
import { ref } from "vue";
import { useI18n } from "vue-i18n";
import ProfileForms from "../components/ProfileForms.vue";
import { app } from "../store";
import Switch from "../components/Switch.vue";
import ConnectStation from "../components/ConnectStation.vue";
import { otherStation } from "../viewerState";

const { t } = useI18n();
const startReceiveOnly = ref(false);
const connecting = ref(false);
</script>

<template>
  <div data-help="add-station" class="welcome">
    <div class="intro stack">
      <h1>{{ t("welcome.title") }}</h1>
      <p class="muted">{{ t("welcome.intro") }}</p>
      <p class="muted">{{ t("welcome.answersAuto") }}</p>
      <label data-help="answer-choice" class="switch-row start-rx">
        <span>{{ t("welcome.startReceiveOnly") }}</span>
        <Switch input-class="start-receive-only" warn :checked="startReceiveOnly" @change="startReceiveOnly = ($event.target as HTMLInputElement).checked" />
      </label>
      <p class="muted small">{{ t("welcome.startReceiveOnlyNote") }}</p>
      <div v-if="!otherStation" class="stack or-connect">
        <button type="button" class="quiet open-connect" :aria-expanded="connecting" @click="connecting = !connecting">{{ t("viewer.first") }}</button>
        <ConnectStation v-if="connecting" brief />
      </div>
    </div>
    <ProfileForms :receive-only="startReceiveOnly" @done="app.page = 'operate'" />
  </div>
</template>

<style scoped>
.welcome { padding: calc(var(--space) * 4); display: grid; gap: calc(var(--space) * 3); max-width: 960px; overflow-y: auto; height: 100%; align-content: start; }
h1 { font-size: calc(22px * var(--font-scale)); }
</style>

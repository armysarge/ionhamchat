<script setup lang="ts">
// 360x180, frameless, centred: the logo, an indeterminate bar and one status
// line while the station data opens and the modem starts. A start-up failure
// shows its message here with a Close button instead of a blank window.
// splash.html holds the same first picture, shown until this is mounted; the
// styles of both are in splash.css.
import { invoke } from "@tauri-apps/api/core";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import AppLogo from "../components/AppLogo.vue";

type Status = { stage: "opening" } | { stage: "modem" } | { stage: "timedOut" } | { stage: "failed"; message: string };

const { t } = useI18n();
const status = ref<Status>({ stage: "opening" });
let timer: ReturnType<typeof setInterval> | undefined;

async function poll() {
  try {
    status.value = await invoke<Status>("splash_status");
  } catch {
    // The shell is not answering yet: keep the last line.
  }
}
onMounted(() => {
  void poll();
  timer = setInterval(poll, 200);
});
onUnmounted(() => clearInterval(timer));
const quit = () => invoke("quit_app");
const stuck = computed(() => status.value.stage === "failed" || status.value.stage === "timedOut");
</script>

<template>
  <main class="splash">
    <AppLogo v-if="!stuck" class="mark" :size="56" />
    <b v-if="!stuck" class="name">IonHamChat</b>
    <template v-if="stuck">
      <section class="failure" role="alert">
        <p class="err title">{{ t("app.startFailed") }}</p>
        <p class="message small">{{ status.stage === "failed" ? status.message : t("splash.timedOut") }}</p>
      </section>
      <button class="primary" @click="quit">{{ t("splash.close") }}</button>
    </template>
    <template v-else>
      <p class="status small muted" role="status">{{ t(status.stage === "opening" ? "splash.opening" : "splash.modem") }}</p>
      <div class="bar" role="progressbar" :aria-label="t('splash.progressAria')"><i></i></div>
    </template>
  </main>
</template>

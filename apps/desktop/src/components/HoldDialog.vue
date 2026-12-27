<script setup lang="ts">
// A link came up unencrypted while the switch is on: nothing of the
// operator's goes until they say so. A banner, so it is seen from any page.
import { ref } from "vue";
import { useI18n } from "vue-i18n";
import { describeError } from "../api";
import { disconnect, sendUnencrypted, session } from "../store";
import { useBusy } from "../busy";

const { t } = useI18n();
const error = ref("");
// Released once on a double click (audit 2 L41).
const { busy, run } = useBusy();
const release = () =>
  run(async () => {
    error.value = "";
    try {
      if (session.value) await sendUnencrypted(session.value.sessionId);
    } catch (e) {
      error.value = describeError(e);
    }
  });
</script>

<template>
  <div data-help="held" v-if="session?.security === 'heldClear'" class="banner warn hold" role="alert">
    <span>
      {{ t("encryption.hold.text", { peer: session.peer }) }}
      <template v-if="session.holdReason">{{ t(`encryption.hold.reason.${session.holdReason}`, { peer: session.peer }) }}</template>
    </span>
    <button v-needs="'sendUnencrypted'" type="button" class="send-unencrypted" :disabled="busy" @click="release">{{ t("encryption.hold.send") }}</button>
    <button v-needs="'disconnect'" type="button" class="hold-disconnect" @click="disconnect">{{ t("operate.disconnect") }}</button>
    <span v-if="error" class="err small">{{ error }}</span>
  </div>
</template>

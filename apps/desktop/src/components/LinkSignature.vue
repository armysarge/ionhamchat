<script setup lang="ts">
// The live link's signature, in the conversation header (signed messages):
// verified (the fingerprint on request), signed without a key held, or a
// mismatch, which is never hidden. Unsigned shows nothing.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { settingsTabRequest } from "../builtin";
import { linkSignatureKey } from "../signing";
import { app, session } from "../store";
import { groupFingerprint } from "../trustedForm";

const { t } = useI18n();
const sig = computed(() => session.value?.signature ?? null);
const key = computed(() => linkSignatureKey(sig.value));
const peer = computed(() => session.value?.peer ?? "");
const open = ref(false);
watch(() => session.value?.sessionId, () => (open.value = false));
function trusted() {
  settingsTabRequest.value = "encryption";
  app.page = "settings";
}
</script>

<template>
  <div v-if="key" :class="['link-signature', 'small', key]" role="status">
    <template v-if="sig?.result === 'verified'">
      <button type="button" class="quiet verified" :aria-expanded="open" @click="open = !open">
        {{ t("signing.link.verified", { peer }) }}
      </button>
      <span v-if="open" class="mono">{{ groupFingerprint(sig.fingerprint) }}</span>
    </template>
    <template v-else-if="key === 'noKey'">
      <span>{{ t("signing.link.noKey", { peer }) }}</span>
      <button type="button" class="quiet linkish" @click="trusted">{{ t("signing.link.importKey") }}</button>
    </template>
    <strong v-else>{{ t("signing.link.mismatch", { peer }) }}</strong>
  </div>
</template>

<style scoped>
.link-signature { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 4px; }
.link-signature.mismatch { color: var(--warning); }
.link-signature .verified { min-height: 0; padding: 2px 8px; color: var(--success); font-weight: 600; }
.link-signature .linkish { min-height: 0; padding: 2px 8px; }
</style>

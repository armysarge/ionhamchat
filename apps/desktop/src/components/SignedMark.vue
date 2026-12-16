<script setup lang="ts">
// A heard broadcast's signature, beside its callsign (signed messages).
// Unsigned shows nothing; a mismatch is always shown. A good signature reads
// "Signed by X": it says who wrote the words, not when (owner, audit 2 D2).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { SignatureCheck } from "../bindings/SignatureCheck";
import { signedMarkKey } from "../signing";

const props = defineProps<{ signature: SignatureCheck | null; callsign: string }>();
const { t } = useI18n();
const key = computed(() => signedMarkKey(props.signature));
</script>

<template>
  <span v-if="key" :class="['signed-mark', 'small', key]">{{ t(`signing.broadcast.${key}`, { callsign }) }}</span>
</template>

<style scoped>
.signed-mark { font-weight: 600; }
.signed-mark.verified { color: var(--success); }
.signed-mark.noKey { color: var(--text-2); }
.signed-mark.mismatch { color: var(--warning); }
</style>

<script setup lang="ts">
// The running net over the other pages: that one was heard, that it is this
// station's turn, or that stations wait for the operator who runs it.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useBusy } from "../busy";
import { netAsk, toConfirm } from "../nets";
import { activeProfile, app, netDo, nets } from "../store";

const { t } = useI18n();
const { busy, run } = useBusy();
const n = computed(() => nets.current);
const ask = computed(() => (app.page === "planned" ? null : netAsk(n.value, activeProfile.value?.callsign.toUpperCase() ?? "")));
const name = computed(() => n.value?.name || t("nets.unnamed", { call: n.value?.netCall ?? "" }));
const show = () => (app.page = "planned");
</script>

<template>
  <div v-if="n && ask" data-help="net-now" :class="['banner', 'net-now', { turn: ask === 'turn' }]" role="status" :data-ask="ask">
    <b>{{ name }}</b>
    <span>{{ t(`nets.now.${ask}`, { call: n.netCall, n: toConfirm(n) }, toConfirm(n)) }}</span>
    <button type="button" class="primary net-show" @click="show">{{ t(ask === "checkIn" ? "nets.now.look" : "nets.now.show") }}</button>
    <button v-if="ask === 'checkIn'" type="button" v-needs="'netDo'" class="quiet net-aside" :disabled="busy" @click="run(() => netDo({ do: 'dismiss', id: n!.id }))">{{ t("nets.notInterested") }}</button>
  </div>
</template>

<style scoped>
/* As App.vue's banners. */
.banner {
  flex: none; margin: 0; padding: 6px calc(var(--space) * 2); border-bottom: 1px solid var(--border); border-left: 3px solid var(--accent);
  background: var(--raised); display: flex; gap: var(--space) calc(var(--space) * 1.5); align-items: center; flex-wrap: wrap;
}
.turn { border-left-color: var(--warning); }
</style>

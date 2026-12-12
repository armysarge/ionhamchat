<script setup lang="ts">
import { t } from "../i18n";
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from "vue";
import { call, describeError } from "../api";
import { activeProfile, chat, discovery, gameMessages, PAGE, session, snapshot } from "../store";
import type { StationProfile } from "../bindings/StationProfile";
import {
  randomFleet,
  validFleet,
  GameLog,
  isGameRow,
  report,
  square,
  titles,
  wire,
  type Kind,
  type Match,
  type Row,
} from "./rules";
import FrequencyBoard from "./FrequencyBoard.vue";
import ExpeditionBoard from "./ExpeditionBoard.vue";
import Board from "./Board.vue";

const hitCode = "H";
const props = defineProps<{ station: StationProfile }>();
const stationId = props.station.id;
const current = () => activeProfile.value?.id === stationId;
const peer = ref(session.value?.peer || chat.open);
const kind = ref<Kind>("T");
const error = ref("");
const loading = ref(true);
const sending = ref(false);
const rows = new Map<number, Row>();
const games = shallowRef<Match[]>([]);
const key = (g: Match) => g.peer + ":" + g.id;
const selection = ref("");
const visibleCount = ref(40);
const game = computed(() => games.value.find((g) => key(g) === selection.value) ?? games.value[0]);
const receiveOnly = computed(
  () => snapshot.value?.receiveOnlyPending || (snapshot.value?.receiveOnly ?? props.station.receiveOnly),
);
const locked = computed(() => sending.value || loading.value || receiveOnly.value);
// A Battleships report and the following shot share one sender. Wait for
// the receipt so a failed report cannot be overtaken by the next shot.
const waitingReceipt = (g: Match) => g.mine && g.last.direction === "out" && g.last.state !== "delivered";
const candidates = computed(() => [
  ...new Set([...chat.conversations.map((c) => c.peer), ...discovery.heard.map((h) => h.callsign)]),
]);
const fleetKey = (p: string, id: string) => JSON.stringify(["MCG1", stationId, p, id]);
function fleet(p: string, id: string): number[] {
  try {
    const f = JSON.parse(localStorage.getItem(fleetKey(p, id)) || "[]");
    if (validFleet(f)) return f;
  } catch {
    /* Never regenerate a lost fleet in an active game. */
  }
  return [];
}
let log = new GameLog(fleet);
function update() {
  games.value = log.list();
  if (game.value) selection.value = key(game.value);
}
function receive(row: Row) {
  if (closed || !current() || !isGameRow(row)) return;
  if (loading.value) rows.set(row.seq, row);
  else if (log.apply(row)) update();
}
let closed = false;
onUnmounted(() => {
  closed = true;
  gameMessages.delete(receive);
});
async function restore() {
  rows.clear();
  loading.value = true;
  error.value = "";
  try {
    const list = await call({ type: "conversations" });
    if (list.type !== "conversations") throw Error("Cannot read conversations");
    for (const c of list.conversations) {
      let beforeSeq: number | null = null;
      while (!closed && current() && c.messages) {
        const page = await call({ type: "history", peer: c.peer, beforeSeq, limit: PAGE });
        if (page.type !== "history") throw Error("Cannot read game history");
        for (const row of page.messages) if (isGameRow(row) && !rows.has(row.seq)) rows.set(row.seq, row);
        if (page.messages.length < PAGE) break;
        if (beforeSeq !== null && page.messages[0].seq >= beforeSeq) throw Error("History cursor did not advance");
        beforeSeq = page.messages[0].seq;
      }
    }
    if (closed || !current()) return;
    log = new GameLog(fleet);
    const ordered = [...rows.values()].sort((a, b) => a.seq - b.seq);
    rows.clear();
    for (const row of ordered) log.apply(row);
    update();
    loading.value = false;
  } catch (e) {
    error.value = describeError(e);
  }
}
onMounted(() => {
  gameMessages.add(receive);
  void restore();
});
function status(g: Match) {
  if (g.result) return t(`games.${g.result}`) + (g.chess?.isCheckmate() ? " · " + t("games.mate") : "");
  if (waitingReceipt(g)) return t(`transcript.status.${g.last.state}`);
  if (g.next === 1) return g.mine ? t("games.incoming") : t("games.waiting");
  if (g.pending !== null) return g.mine ? t("games.report", { cell: square(g.pending) }) : t("games.pending");
  return g.mine ? t("games.mine") : t("games.theirs");
}
async function transmit(action: string, g?: Match) {
  if (closed || locked.value || !current() || (g && (g !== game.value || !g.mine || g.result || waitingReceipt(g))))
    return;
  const raw = g?.peer ?? peer.value.trim();
  const to = raw.toUpperCase();
  if (!/^[A-Za-z0-9/-]{1,15}$/.test(raw) || !/[A-Z0-9]/.test(to) || to === props.station.callsign.toUpperCase()) {
    error.value = t("games.invalid");
    return;
  }
  const id =
    g?.id ?? Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("");
  sending.value = true;
  error.value = "";
  try {
    if ((action === "IB" || (action === "A" && g?.kind === "B")) && !fleet(to, id).length)
      localStorage.setItem(fleetKey(to, id), JSON.stringify(randomFleet()));
    const reply = await call({ type: "sendChat", peer: to, text: wire(id, g?.next ?? 0, action) });
    if (reply.type === "message" && !closed && current()) {
      selection.value = reply.peer + ":" + id;
      if (!games.value.some((m) => key(m) === selection.value && m.last.seq >= reply.seq)) receive(reply);
    }
  } catch (e) {
    error.value = describeError(e);
  } finally {
    sending.value = false;
  }
}
const resign = ref(false);
watch(game, () => (resign.value = false));
async function retry(g: Match) {
  if (closed || !current() || locked.value || g !== game.value) return;
  sending.value = true;
  error.value = "";
  try {
    const reply = await call({ type: "retryChat", peer: g.peer, id: g.last.id });
    if (reply.type === "message" && game.value === g) receive(reply);
  } catch (e) {
    error.value = describeError(e);
  } finally {
    sending.value = false;
  }
}
</script>
<template>
  <section class="games">
    <h2>{{ t("nav.games") }}</h2>
    <form @submit.prevent="transmit('I' + kind)">
      <input v-model="peer" :placeholder="t('games.call')" :aria-label="t('games.opponent')" list="players" required />
      <datalist id="players"><option v-for="p in candidates" :key="p" :value="p" /></datalist>
      <select v-model="kind" :aria-label="t('games.game')">
        <option v-for="(title, k) in titles" :key="k" :value="k">{{ t(`games.${k}`) }}</option>
      </select>
      <button :disabled="locked">{{ t("games.invite") }}</button>
    </form>
    <p class="muted">{{ receiveOnly ? t("games.rx") : t("games.hint") }}</p>
    <p v-if="error" role="alert">
      {{ error }} <button v-if="loading" @click="restore">{{ t("games.retry") }}</button>
    </p>
    <p v-if="loading && !error">{{ t("games.loading") }}</p>
    <p v-else-if="!loading && !game">{{ t("games.empty") }}</p>
    <div v-else-if="!loading && game" class="layout">
      <aside>
        <button
          v-for="g in games.slice(0, visibleCount)"
          :key="key(g)"
          :aria-pressed="g === game"
          @click="selection = key(g)"
        >
          <b>{{ g.peer }}</b> · {{ t(`games.${g.kind}`) }} <small>#{{ g.id.slice(-5) }}</small>
          <span>{{ status(g) }}</span>
        </button>
        <button v-if="visibleCount < games.length" @click="visibleCount += 40">{{ t("games.older") }}</button>
      </aside>
      <article>
        <h3>{{ t(`games.${game.kind}`) }} · {{ game.peer }}</h3>
        <strong role="status">{{ status(game) }}</strong>
        <span v-if="game.last.direction === 'out'">
          <span v-if="!waitingReceipt(game) || game.result">· {{ t(`transcript.status.${game.last.state}`) }}</span>
          <button v-if="['failed', 'uncertain'].includes(game.last.state)" :disabled="locked" @click="retry(game)">
            {{ t("games.retry") }}
          </button>
        </span>
        <p v-if="game.next === 1 && game.mine">
          <button :disabled="locked" @click="transmit('A', game)">{{ t("games.accept") }}</button>
          <button :disabled="locked" @click="transmit('D', game)">{{ t("games.decline") }}</button>
        </p>
        <template v-if="game.next > 1 && game.result !== 'declined'">
          <p v-if="game.kind === 'B' && !game.fleet.length" role="alert">{{ t("games.lostFleet") }}</p>
          <template v-else>
            <p v-if="game.mine && game.pending !== null && !game.result">
              <button :disabled="locked" @click="transmit(report(game), game)">
                {{ report(game) === hitCode ? t("games.hit") : t("games.miss") }}
              </button>
            </p>
            <component
              :is="game.network ? FrequencyBoard : game.kind === 'F' || game.island ? ExpeditionBoard : Board"
              :key="key(game)"
              :game="game"
              :locked="locked || !game.mine || !!game.result || waitingReceipt(game)"
              @play="transmit($event, game)"
            />
          </template>
          <p>{{ game.moves.slice(-8).join(" · ") }}</p>
          <template v-if="game.mine && !game.result && !waitingReceipt(game)">
            <button v-if="!resign" @click="resign = true">{{ t("games.resign") }}</button>
            <template v-else
              ><button :disabled="locked" @click="transmit('R', game)">{{ t("games.confirm") }}</button>
              <button @click="resign = false">{{ t("games.cancel") }}</button></template
            >
          </template>
        </template>
      </article>
    </div>
  </section>
</template>
<style scoped>
.games {
  height: 100%;
  overflow: auto;
  padding: var(--space);
  container-type: inline-size;
}
form {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
input {
  max-width: min(12em, 100%);
  text-transform: uppercase;
}
.layout {
  display: grid;
  grid-template-columns: minmax(155px, 28%) 1fr;
  gap: 16px;
}
aside {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 65vh;
  overflow: auto;
}
aside button {
  flex: none;
  display: block;
  padding: 6px;
  text-align: left;
  white-space: normal;
  overflow-wrap: anywhere;
}
aside span {
  display: block;
  color: var(--text-2);
}
[aria-pressed="true"] {
  border-color: var(--accent);
  background: var(--raised);
}
article {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 12px;
  min-width: 0;
  overflow-wrap: anywhere;
}
article > p,
.games > p,
form {
  margin-block: 8px;
}
.games :deep(button),
.games select {
  max-width: 100%;
  white-space: normal;
  overflow-wrap: anywhere;
}
h3 {
  margin: 0 0 8px;
}
strong {
  color: var(--accent);
}
@container (max-width:550px) {
  .layout {
    grid-template-columns: 1fr;
  }
  aside {
    max-height: 145px;
  }
}
</style>

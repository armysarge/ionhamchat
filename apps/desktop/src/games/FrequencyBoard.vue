<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { t } from "../i18n";
import type { Match } from "./rules";
import { terrain, actions, coverage, conditions, coord, costs, round } from "./frequency";
const props = defineProps<{ game: Match; locked: boolean }>();
const emit = defineEmits<{ play: [action: string] }>();
const net = computed(() => props.game.network!);
const own = props.game.host ? 0 : 1;
const selected = ref(own === 0 ? 22 : 26);
const area = computed(() => coverage(net.value));
const options = computed(() => (props.game.mine ? actions(net.value, selected.value, area.value) : []));
const labels = computed(() => ({ L: t("games.relay"), S: t("games.station"), U: t("games.upgrade") }));
const ground = computed<Record<string, string>>(() => ({
  H: t("games.hill"),
  F: t("games.forest"),
  ".": t("games.plain"),
}));
const sign = (player: number) => (player === 0 ? "X" : "O");
const names = computed(() => [
  props.game.host ? t("transcript.you") : props.game.peer,
  props.game.host ? props.game.peer : t("transcript.you"),
]);
const cells = computed(() =>
  net.value.sites.map((site, i) => ({
    mark: site ? sign(site.owner) + site.level : "",
    light: site?.owner === 0,
    radio: { owner: area.value.owners[i], level: site?.level ?? 0, terrain: terrain[i] },
  })),
);
function info(i: number) {
  return [
    coord(i),
    ground.value[terrain[i]],
    cells.value[i].mark,
    t("games.strength"),
    "X " + area.value.signals[0][i],
    "O " + area.value.signals[1][i],
  ]
    .filter(Boolean)
    .join(" · ");
}
const canvas = ref<HTMLCanvasElement>();
const flat = ref(true);
const available = ref(false);
let dispose: (() => void) | undefined;
onUnmounted(() => dispose?.());
onMounted(async () => {
  try {
    const { drawBoard } = await import("./scene");
    if (!canvas.value) return;
    const scene = drawBoard(canvas.value, 7);
    const stop = watch(cells, (v) => scene.paint(v), { immediate: true });
    dispose = () => {
      stop();
      scene.close();
    };
    flat.value = false;
    available.value = true;
  } catch {
    flat.value = true;
  }
});
</script>
<template>
  <div class="row">
    <b>{{ t("games.round") }} {{ round(net) + 1 }} / {{ conditions.length }}</b>
    <span>{{ t("games.propagation") }} {{ conditions[round(net)] }}</span>
    <button v-if="available" @click="flat = !flat">{{ flat ? "3D" : "2D" }}</button>
  </div>
  <div class="scores">
    <div v-for="(name, p) in names" :key="p" :class="sign(p)">
      <b>{{ sign(p) }} · {{ name }} · {{ net.points[p] }} {{ t("games.points") }}</b>
      <div>{{ t("games.coverage") }} {{ area.totals[p] }} · {{ t("games.power") }} {{ net.power[p] }}</div>
    </div>
  </div>
  <details>
    <summary>{{ t("games.how") }}</summary>
    <p>{{ t("games.radioHelp") }}</p>
  </details>
  <div class="stage" :class="{ flat }">
    <canvas v-show="!flat" ref="canvas" aria-hidden="true"></canvas>
    <div class="grid">
      <button
        v-for="(c, i) in cells"
        :key="i"
        :aria-label="info(i)"
        :title="info(i)"
        :aria-pressed="selected === i"
        :class="{ X: c.radio.owner === 0, O: c.radio.owner === 1, legal: !locked && actions(net, i, area).length > 0 }"
        @click="selected = i"
      >
        <small>{{ coord(i) }}</small>
        <b v-if="c.mark">{{ c.mark }}</b>
        <span v-else-if="flat">{{ terrain[i] }}</span>
        <i v-if="c.radio.owner >= 0">{{ sign(c.radio.owner) }}</i>
      </button>
    </div>
  </div>
  <p aria-live="polite">{{ info(selected) }}</p>
  <div v-if="!locked" class="row">
    <button v-for="op in options" :key="op" @click="emit('play', op + String(selected).padStart(2, '0'))">
      {{ labels[op] }} · −{{ costs[op] }}
    </button>
    <span v-if="!options.length">{{ t("games.choose") }}</span>
    <button @click="emit('play', 'P')">{{ t("games.charge") }} +2</button>
  </div>
</template>
<style scoped>
.row,
.scores {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin: 9px 0;
}
.row {
  justify-content: space-between;
}
.scores > div {
  flex: 1;
  padding: 8px;
  border-radius: 6px;
  color: white;
  white-space: nowrap;
}
.X {
  background: #815024;
}
.O {
  background: #146778;
}
summary {
  cursor: pointer;
  color: var(--accent);
}
.stage {
  position: relative;
  max-width: 490px;
  margin: auto;
  aspect-ratio: 1;
}
canvas {
  width: 100%;
  height: 100%;
}
.grid {
  position: absolute;
  inset: 12.5% 4%;
  display: grid;
  grid-template: repeat(7, 1fr) / repeat(7, 1fr);
  gap: 2px;
}
.grid button {
  position: relative;
  padding: 0;
  min-width: 0;
  min-height: 0;
  border: 0;
  border-radius: 3px;
  color: white;
  background: transparent;
  text-shadow: 0 1px 3px black;
}
.grid button.legal {
  box-shadow: inset 0 0 0 1px #f4efc4;
}
.grid button:is(:hover, [aria-pressed="true"]) {
  box-shadow: inset 0 0 0 3px #ffe084;
}
.grid small,
.grid i,
.grid b {
  position: absolute;
  font-size: 10px;
  line-height: 1;
}
.grid small {
  top: 2px;
  left: 2px;
}
.grid i {
  top: 2px;
  right: 2px;
}
.grid b {
  bottom: 2px;
  left: 50%;
  transform: translateX(-50%);
  background: #102439cc;
  padding: 1px 3px;
}
.flat .grid {
  inset: 4%;
}
.flat button {
  background: #405361;
}
.flat button.X {
  background: #815024;
}
.flat button.O {
  background: #146778;
}
.flat .grid b {
  bottom: 30%;
  font-size: 14px;
}
</style>

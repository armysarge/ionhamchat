<script setup lang="ts">
import { computed } from "vue";
import { useBoardScene } from "./useBoardScene";
import { t } from "../i18n";
import { canBuild, reachable, type Match } from "./rules";
const props = defineProps<{ game: Match; locked: boolean }>();
const emit = defineEmits<{ play: [action: string] }>();
const island = computed(() => props.game.island);
const player = computed(() => (props.game.host ? 0 : 1));
const side = computed(() => (player.value === 0 ? "X" : "O"));
const size = island.value ? 5 : 7;
const names = computed<Record<string, string>>(() => ({
  W: t("games.wood"),
  M: t("games.metal"),
  F: t("games.food"),
  C: t("games.camp"),
  ".": t("games.land"),
  "~": t("games.water"),
}));
const glyphs: Record<string, string> = { W: "🌲", M: "◆", F: "🍎", C: "⛺", "~": "≈", ".": "" };
const cells = computed(() => {
  const s = island.value;
  if (!s) return ["", "", "", "", "", "", "", ...props.game.marks].map((mark) => ({ mark, light: false }));
  return s.tiles.map((tile, i) => ({
    mark: s.positions[0] === i ? "X" : s.positions[1] === i ? "O" : tile,
    light: false,
  }));
});
const coord = (i: number) => String.fromCharCode(65 + (i % 5)) + (1 + Math.floor(i / 5));
const { canvas, flat, available } = useBoardScene(cells, size);
</script>
<template>
  <div class="bar">
    <b :class="side">{{ t("games.playing", { side }) }}</b>
    <button v-if="available" @click="flat = !flat">{{ flat ? "3D" : "2D" }}</button>
  </div>
  <p>{{ island ? t("games.mission") : t("games.drop") }}</p>
  <div v-if="island" class="bar">
    <span>{{ t("games.wood") }} {{ island.wood }}/5</span>
    <span>{{ t("games.metal") }} {{ island.metal }}/3</span>
    <span>{{ t("games.food") }} {{ island.food }}</span>
    <span>{{ t("games.turns") }} {{ island.remaining }}</span>
  </div>
  <div class="stage" :class="{ flat }" :style="{ '--n': size }">
    <canvas ref="canvas" v-show="!flat" aria-hidden="true"></canvas>
    <div class="grid">
      <template v-if="island">
        <button
          v-for="(c, i) in cells"
          :key="i"
          :class="[c.mark, { camp: i === 12 }]"
          :title="coord(i) + ' ' + names[island.tiles[i]]"
          :aria-label="coord(i) + ' ' + names[island.tiles[i]] + ' ' + (island.positions.includes(i) ? c.mark : '')"
          :disabled="locked || !reachable(island, player, i)"
          @click="emit('play', 'M' + String(i).padStart(2, '0'))"
        >
          <small>{{ coord(i) }}</small>{{ flat ? (glyphs[c.mark] ?? c.mark) : "" }}
        </button>
      </template>
      <template v-else>
        <button
          v-for="n in 7"
          :key="n"
          class="column"
          :disabled="locked || !!game.marks[n - 1]"
          :aria-label="t('games.column', { n }) + ' ' + game.marks.filter((_, i) => i % 7 === n - 1).join(' ')"
          @click="emit('play', String(n))"
        >
          <span>{{ n }}</span>
          <span
            v-for="r in 6"
            :key="r"
            :class="[game.marks[(r - 1) * 7 + n - 1], { win: game.winning?.includes((r - 1) * 7 + n - 1) }]"
            >{{ flat ? game.marks[(r - 1) * 7 + n - 1] : "" }}</span
          >
        </button>
      </template>
    </div>
  </div>
  <template v-if="island">
    <div class="bar">
      <span v-for="k in ['W', 'M', 'F', 'C']" :key="k">{{ glyphs[k] }} {{ names[k] }}</span>
    </div>
    <button :disabled="locked || !canBuild(island, player)" @click="emit('play', 'B')">{{ t("games.build") }}</button>
  </template>
</template>
<style scoped>
.bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 6px;
  margin: 10px 0;
}
.stage {
  position: relative;
  width: min(100%, 480px);
  aspect-ratio: 1;
  margin: auto;
  container-type: inline-size;
}
canvas {
  width: 100%;
  height: 100%;
}
.grid {
  position: absolute;
  inset: 12.5% 4%;
  display: grid;
  grid-template-columns: repeat(var(--n), 1fr);
  grid-auto-rows: minmax(0, 1fr);
}
.grid button {
  position: relative;
  padding: 0;
  min-height: 0;
  min-width: 0;
  border: none;
  opacity: 1;
  background: transparent;
  color: var(--game-mark);
  font: bold calc(49cqw / var(--n))/1 sans-serif;
}
.grid small {
  position: absolute;
  top: 2px;
  left: 2px;
  font: 10px sans-serif;
  text-shadow: 0 1px 2px var(--game-board);
}
.column {
  display: grid;
  grid-template-columns: 100%;
  align-items: stretch;
  gap: 0;
  grid-template-rows: repeat(7, minmax(0, 1fr));
}
.column span {
  display: grid;
  place-items: center;
  color: var(--game-mark);
}
.column span:first-child {
  font-size: 4cqw;
}
.flat .grid {
  inset: 4%;
  background: var(--game-board);
  gap: 2px;
}
.flat .grid button:not(.column) {
  background: var(--game-square);
}
.flat .grid button.camp {
  background: color-mix(in srgb, var(--warning) 40%, var(--game-square));
}
.flat .column span:not(:first-child) {
  margin: 5%;
  background: var(--game-square);
  border-radius: 50%;
}
.bar .X,
.flat .grid .X {
  color: var(--game-p1);
}
.bar .O,
.flat .grid .O {
  color: var(--game-p2);
}
.grid button:not(.column):enabled,
.grid .win {
  box-shadow: inset 0 0 0 3px var(--focus);
}
.grid button:enabled:hover,
.grid button:focus-visible {
  background-color: color-mix(in srgb, var(--game-mark) 15%, transparent);
  outline: 2px solid var(--focus);
}
</style>

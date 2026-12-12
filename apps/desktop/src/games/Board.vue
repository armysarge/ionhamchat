<script setup lang="ts">
import { t } from "../i18n";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import type { Square } from "chess.js";
import type { Match } from "./rules";
import { square } from "./rules";

const props = defineProps<{ game: Match; locked: boolean }>();
const emit = defineEmits<{ play: [action: string] }>();
const markSide = computed(() => (props.game.host ? "X" : "O"));
const from = ref<Square>();
const promotion = ref("q");
const flat = ref(false);
const unavailable = ref(false);
const canvas = ref<HTMLCanvasElement>();
const symbols: Record<string, string> = { k: "♚", q: "♛", r: "♜", b: "♝", n: "♞", p: "♟" };
const hits = computed(() => [...props.game.shots[1].values()].filter((v) => v === "H").length);
const size = computed(() => ({ T: 3, C: 8, B: 10, F: 7, I: 5, W: 7 })[props.game.kind]);
const legal = computed(() => (from.value ? props.game.chess?.moves({ square: from.value, verbose: true }) : []));
watch(
  () => props.game.next,
  () => (from.value = undefined),
);
const cells = computed(() => {
  const g = props.game;
  const chess = g.chess;
  return Array.from({ length: size.value ** 2 }, (_, i) => {
    const n = chess && !g.host ? 63 - i : i;
    const coord = ("abcdefgh"[n % 8] + (8 - Math.floor(n / 8))) as Square;
    const piece = chess?.get(coord);
    const target = legal.value?.find((m) => m.to === coord && (!m.promotion || m.promotion === promotion.value));
    const shot = g.shots[0].get(i);
    const mark = chess
      ? piece
        ? symbols[piece.type]
        : ""
      : g.kind === "T"
        ? g.marks[i]
        : shot === "H"
          ? "×"
          : shot
            ? "•"
            : g.mine === false && g.pending === i
              ? "?"
              : "";
    const label = chess ? coord : g.kind === "T" ? String(i + 1) : square(i);
    const enabled = chess ? !!target || piece?.color === chess.turn() : !mark && g.pending === null;
    return {
      label,
      mark,
      piece: piece?.type,
      light: chess ? piece?.color === "w" : mark === "X",
      selected: from.value === coord,
      target: !!target,
      enabled,
      coord,
      action: chess ? target?.lan : g.kind === "T" ? String(i) : "F" + String(i).padStart(2, "0"),
    };
  });
});
function choose(cell: (typeof cells.value)[number]) {
  if (cell.action) emit("play", cell.action);
  else from.value = cell.selected ? undefined : cell.coord;
}

let dispose: (() => void) | undefined;
onUnmounted(() => dispose?.());
onMounted(async () => {
  try {
    const { drawBoard } = await import("./scene");
    if (!canvas.value) return;
    const scene = drawBoard(canvas.value, size.value);
    const stop = watch(cells, (v) => scene.paint(v), { immediate: true });
    dispose = () => {
      stop();
      scene.close();
    };
  } catch {
    unavailable.value = true;
    flat.value = true;
  }
});
</script>
<template>
  <div class="tools">
    <span v-if="game.chess"
      >{{ t("games.playing", { side: game.host ? t("games.white") : t("games.black") }) }}
      <b v-if="game.chess.inCheck()">{{ t("games.check") }}</b></span
    >
    <span v-else-if="game.kind === 'T'">{{ t("games.playing", { side: markSide }) }}</span>
    <span v-else>{{ t("games.target") }}</span>
    <label v-if="game.chess"
      >{{ t("games.promote") }}
      <select v-model="promotion">
        <option value="q">{{ t("games.queen") }}</option>
        <option value="r">{{ t("games.rook") }}</option>
        <option value="b">{{ t("games.bishop") }}</option>
        <option value="n">{{ t("games.knight") }}</option>
      </select>
    </label>
    <button v-if="!unavailable" @click="flat = !flat">{{ flat ? "3D" : "2D" }}</button>
  </div>
  <div class="board" :class="{ flat }" :style="{ '--n': size }">
    <canvas v-show="!flat" ref="canvas" aria-hidden="true"></canvas>
    <div class="squares">
      <button
        v-for="(c, i) in cells"
        :key="i"
        :aria-label="c.label + ' ' + (c.piece || c.mark)"
        :disabled="locked || !c.enabled"
        :title="c.label"
        :class="{ selected: c.selected, target: c.target, light: c.light, dark: (i + Math.floor(i / size)) % 2 }"
        @click="choose(c)"
      >
        <small v-if="size > 3">{{ c.label }}</small>{{ flat || size === 10 ? c.mark : "" }}
      </button>
    </div>
  </div>
  <template v-if="game.kind === 'B'">
    <p>{{ t("games.fleet", { count: hits }) }}</p>
    <div class="fleet">
      <span
        v-for="i in 100"
        :key="i"
        :title="square(i - 1)"
        :class="{
          ship: game.fleet.includes(i - 1),
          hit: game.shots[1].get(i - 1) === 'H',
          incoming: game.mine && game.pending === i - 1,
        }"
        >{{ game.shots[1].has(i - 1) ? "•" : "" }}</span
      >
    </div>
  </template>
</template>
<style scoped>
.tools {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  flex-wrap: wrap;
}
.board {
  position: relative;
  width: min(100%, 500px);
  aspect-ratio: 1;
  margin: auto;
  container-type: inline-size;
}
canvas,
.squares {
  position: absolute;
  width: 100%;
  height: 100%;
  inset: 0;
}
.squares,
.fleet {
  display: grid;
  grid-template-columns: repeat(var(--n), 1fr);
  grid-template-rows: repeat(var(--n), 1fr);
}
.squares {
  inset: 12.5% 4%;
  width: 92%;
  height: 75%;
}
.flat .squares {
  inset: 4%;
  height: 92%;
}
.squares button {
  position: relative;
  background: transparent;
  border: 0;
  border-radius: 2px;
  padding: 0;
  min-width: 0;
  min-height: 0;
  font:
    bold calc(66cqw / var(--n))/1 "Segoe UI Symbol",
    sans-serif;
  color: #ff865c;
  opacity: 1;
}
.flat button {
  background: #648895;
  color: #102136;
  border: 1px solid #234050;
}
.flat .dark {
  background: #426170;
}
.flat .light {
  color: #fff6ce;
}
.squares button:hover:enabled,
.squares .selected,
.squares .target {
  box-shadow: inset 0 0 0 3px #ffcb64;
  background-color: #ffcb6433;
}
.flat button:hover:enabled,
.flat .selected,
.flat .target {
  background-color: #a48b55;
}
small {
  position: absolute;
  top: 1px;
  left: 1px;
  font: 9px sans-serif;
  color: white;
  text-shadow: 0 1px 2px black;
}
.fleet {
  --n: 10;
  width: min(100%, 220px);
  aspect-ratio: 1;
  gap: 2px;
}
.fleet span {
  background: #244257;
  text-align: center;
  line-height: 1;
}
.fleet .ship {
  background: #8fbbc4;
}
.fleet .hit {
  background: #d95635;
}
.fleet .incoming {
  outline: 2px solid orange;
}
</style>

<script setup lang="ts">
import { t } from "../i18n";
import { computed, ref, watch } from "vue";
import { useBoardScene } from "./useBoardScene";
import type { Square } from "chess.js";
import type { Match } from "./rules";
import { square } from "./rules";

const props = defineProps<{ game: Match; locked: boolean }>();
const emit = defineEmits<{ play: [action: string] }>();
const markSide = computed(() => (props.game.host ? "X" : "O"));
const from = ref<Square>();
const promotion = ref("q");
// White takes the outline symbols and Black the filled ones, so the sides differ by shape as well
// as by the theme's two player colours (which are close in Night Red and Amber Terminal).
const symbols: Record<string, string> = { k: "♚", q: "♛", r: "♜", b: "♝", n: "♞", p: "♟" };
const whiteSymbols: Record<string, string> = { k: "♔", q: "♕", r: "♖", b: "♗", n: "♘", p: "♙" };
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
        ? (piece.color === "w" ? whiteSymbols : symbols)[piece.type]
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

const { canvas, flat, available, quads } = useBoardScene(cells, size.value);
/** In the perspective view each square takes the outline the camera draws for it (scene.ts cellQuads). */
const tilted = computed(() => !flat.value && !!quads.value);
function shape(i: number) {
  const q = quads.value?.[i];
  if (!tilted.value || !q) return undefined;
  const xs = q.map((p) => p[0]), ys = q.map((p) => p[1]);
  const [x0, y0] = [Math.min(...xs), Math.min(...ys)];
  const [w, h] = [Math.max(...xs) - x0, Math.max(...ys) - y0];
  const at = ([x, y]: [number, number]) => `${((x - x0) / w) * 100}% ${((y - y0) / h) * 100}%`;
  // The coordinate sits a little in from the corner nearest the top left of the screen.
  const c: [number, number] = [xs.reduce((a, b) => a + b) / 4, ys.reduce((a, b) => a + b) / 4];
  const corner = q.reduce((a, b) => (b[0] + b[1] < a[0] + a[1] ? b : a));
  const label: [number, number] = [corner[0] * 0.62 + c[0] * 0.38, corner[1] * 0.62 + c[1] * 0.38];
  return {
    left: `${x0 * 100}%`, top: `${y0 * 100}%`, width: `${w * 100}%`, height: `${h * 100}%`,
    clipPath: `polygon(${q.map(at).join(", ")})`,
    "--label-x": `${((label[0] - x0) / w) * 100}%`, "--label-y": `${((label[1] - y0) / h) * 100}%`,
  };
}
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
    <button v-if="available" @click="flat = !flat">{{ flat ? "3D" : "2D" }}</button>
  </div>
  <div class="board" :class="{ flat, wide: tilted }" :style="{ '--n': size }">
    <canvas v-show="!flat" ref="canvas" aria-hidden="true"></canvas>
    <div class="squares" :class="{ tilted }">
      <button
        v-for="(c, i) in cells"
        :key="i"
        :aria-label="c.label + ' ' + (c.piece || c.mark)"
        :disabled="locked || !c.enabled"
        :title="c.label"
        :class="{ selected: c.selected, target: c.target, light: c.light, dark: (i + Math.floor(i / size)) % 2 }"
        :style="shape(i)"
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
/* The perspective chess view is drawn 4:3 (scene.ts CHESS_VIEW). */
.board.wide {
  width: min(100%, 640px);
  aspect-ratio: 4 / 3;
}
.squares.tilted {
  display: block;
  inset: 0;
  width: 100%;
  height: 100%;
}
.squares.tilted button {
  position: absolute;
}
.squares.tilted button:hover:enabled,
.squares.tilted .selected,
.squares.tilted .target {
  box-shadow: none;
  background-color: color-mix(in srgb, var(--focus) 40%, transparent);
}
.squares.tilted small {
  left: var(--label-x);
  top: var(--label-y);
  transform: translate(-50%, -50%);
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
  color: var(--game-mark);
  opacity: 1;
}
.flat button {
  background: var(--game-square);
  color: var(--game-p2);
  border: 1px solid var(--game-board);
}
.flat .dark {
  background: var(--game-board);
  border-color: var(--game-square);
}
.flat .light {
  color: var(--game-p1);
}
.squares button:hover:enabled,
.squares .selected,
.squares .target {
  box-shadow: inset 0 0 0 3px var(--focus);
  background-color: color-mix(in srgb, var(--focus) 20%, transparent);
}
.flat button:hover:enabled,
.flat .selected,
.flat .target {
  background-color: color-mix(in srgb, var(--focus) 30%, var(--game-square));
}
small {
  position: absolute;
  top: 1px;
  left: 1px;
  font: 9px sans-serif;
  color: var(--game-mark);
  text-shadow: 0 1px 2px var(--game-board);
}
.fleet {
  --n: 10;
  width: min(100%, 220px);
  aspect-ratio: 1;
  gap: 2px;
  color: var(--game-mark);
}
.fleet span {
  background: var(--game-board);
  text-align: center;
  line-height: 1;
}
.fleet .ship {
  background: var(--game-p2);
  color: var(--game-board);
}
.fleet .hit {
  background: var(--danger);
  color: var(--game-board);
}
.fleet .incoming {
  outline: 2px solid var(--focus);
}
</style>

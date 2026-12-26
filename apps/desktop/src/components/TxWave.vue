<script setup lang="ts">
// The radio is transmitting (Shaun, 26 Dec 2026): waves leave the logo's aerial and
// run along the header, behind its controls, for as long as something is keyed. The
// first key-up of an over also sends one wide ring over the page. It is a picture
// only: no click lands on it, nothing moves to make room for it, and the notices say
// the same in words. With reduced motion the header lights up and nothing moves.
import { onMounted, onUnmounted, ref, watch } from "vue";
import { carrier, fade, FPS, nextLevel, opensOver, waveRadii } from "../txWave";

const props = defineProps<{ on: boolean }>();

const canvas = ref<HTMLCanvasElement | null>(null);
/** The aerial's tip, in the header: where the waves start. */
const from = ref({ x: 30, y: 14 });
/** Counts the wide rings: each is an element of its own, gone when it has faded. */
const ring = ref(0);
const ringShown = ref(false);

const calm = window.matchMedia("(prefers-reduced-motion: reduce)");
let level = 0;
let started = 0;
let last = 0;
let frame = 0;
let lastKeyed: number | null = null;
let colour = "";
let bright = "";

function measure() {
  const c = canvas.value;
  if (!c) return;
  const mark = c.parentElement?.querySelector(".mark")?.getBoundingClientRect();
  const own = c.getBoundingClientRect();
  // The logo is not there in a very narrow window: the waves then start at the edge.
  from.value = mark?.width ? { x: mark.x - own.x + mark.width / 2, y: mark.y - own.y + mark.height * 0.2 } : { x: 0, y: own.height / 2 };
  const scale = Math.min(2, devicePixelRatio);
  const [w, h] = [Math.max(1, Math.round(c.clientWidth * scale)), Math.max(1, Math.round(c.clientHeight * scale))];
  if (c.width !== w || c.height !== h) Object.assign(c, { width: w, height: h });
  const style = getComputedStyle(c);
  colour = style.getPropertyValue("--danger").trim();
  bright = style.getPropertyValue("--badge-beacon").trim();
}

function draw(ms: number) {
  const c = canvas.value;
  const ctx = c?.getContext("2d");
  if (!c || !ctx) return;
  const scale = c.width / Math.max(1, c.clientWidth);
  const [w, h] = [c.clientWidth, c.clientHeight];
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  ctx.clearRect(0, 0, w, h);
  if (level <= 0) return;
  const { x, y } = from.value;
  const reach = Math.max(w - x, 1);

  // The carrier: fine bars on the header's lower edge, over a glow and a bright line.
  const glow = ctx.createLinearGradient(0, h - 26, 0, h);
  glow.addColorStop(0, "transparent");
  glow.addColorStop(1, colour);
  ctx.fillStyle = glow;
  ctx.globalAlpha = 0.3 * level;
  ctx.fillRect(0, h - 26, w, 26);
  const bar = ctx.createLinearGradient(0, h - 20, 0, h);
  bar.addColorStop(0, bright);
  bar.addColorStop(1, colour);
  ctx.fillStyle = bar;
  ctx.globalAlpha = 0.9 * level;
  ctx.beginPath();
  for (let at = 1; at < w; at += 5) {
    const d = Math.abs(at - x);
    const tall = 17 * level * carrier(d, ms) * (0.3 + 0.7 * fade(d, reach * 1.2));
    ctx.rect(at, h - 2 - tall, 2, tall);
  }
  ctx.fill();
  ctx.globalAlpha = level;
  ctx.fillStyle = colour;
  ctx.fillRect(0, h - 2, w, 2);

  // The waves from the aerial: a soft wide line under a thin bright one.
  if (calm.matches) return;
  for (const r of waveRadii(ms, reach)) {
    const a = fade(r, reach) * level;
    ctx.beginPath();
    ctx.arc(x, y, r, 0, 2 * Math.PI);
    ctx.strokeStyle = colour;
    ctx.globalAlpha = 0.22 * a;
    ctx.lineWidth = 9;
    ctx.stroke();
    ctx.strokeStyle = bright;
    ctx.globalAlpha = 0.75 * a;
    ctx.lineWidth = 1.6;
    ctx.stroke();
  }
}

function step(now: number) {
  frame = 0;
  // A little early counts: a screen refresh never falls exactly on the period.
  if (now - last >= 1000 / FPS - 4) {
    level = nextLevel(level, props.on, Math.min(100, now - last));
    last = now;
    draw(now - started);
  }
  if (props.on || level > 0) frame = requestAnimationFrame(step);
}

function still() {
  cancelAnimationFrame(frame);
  frame = 0;
  level = props.on ? 1 : 0;
  measure();
  draw(0);
}

function change(on: boolean) {
  const at = Date.now();
  if (calm.matches) still();
  else {
    if (on) {
      measure();
      if (level <= 0) started = performance.now();
      if (opensOver(lastKeyed, at)) {
        ring.value++;
        ringShown.value = true;
      }
    }
    if (!frame) {
      last = performance.now();
      frame = requestAnimationFrame(step);
    }
  }
  lastKeyed = at;
}

/** Another size or theme while it shows. */
function refit() {
  if (!props.on) return;
  if (calm.matches) still();
  else measure();
}
const size = new ResizeObserver(refit);
const theme = new MutationObserver(refit);

watch(() => props.on, change);
const onCalm = () => {
  ringShown.value = false;
  if (calm.matches) still();
  else if (props.on) change(true);
};
onMounted(() => {
  calm.addEventListener("change", onCalm);
  if (canvas.value) size.observe(canvas.value);
  theme.observe(document.documentElement, { attributes: true });
  if (props.on) change(true);
});
onUnmounted(() => {
  cancelAnimationFrame(frame);
  calm.removeEventListener("change", onCalm);
  size.disconnect();
  theme.disconnect();
});
</script>

<template>
  <canvas ref="canvas" class="tx-wave" :data-on="on" aria-hidden="true"></canvas>
  <Teleport to="body">
    <span v-if="ringShown" :key="ring" class="tx-ring" aria-hidden="true" :style="{ left: `${from.x}px`, top: `${from.y}px` }" @animationend="ringShown = false"></span>
  </Teleport>
</template>

<style scoped>
/* The header's first child: its controls are drawn over it (App.vue). */
.tx-wave { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; }
/* A small picture that is only scaled and faded: the page under it is not drawn again. */
.tx-ring {
  position: fixed; z-index: 15; width: 200px; height: 200px; margin: -100px 0 0 -100px; border-radius: 50%; pointer-events: none;
  background: radial-gradient(closest-side, transparent 84%, color-mix(in srgb, var(--danger) 55%, transparent) 94%, var(--badge-beacon) 96.5%, transparent 98.5%);
  animation: tx-ring 1100ms cubic-bezier(0.2, 0.6, 0.4, 1) forwards;
}
@keyframes tx-ring {
  from { transform: scale(0.1); opacity: 0.8; }
  to { transform: scale(16); opacity: 0; }
}
</style>

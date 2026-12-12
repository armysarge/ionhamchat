import { onMounted, onUnmounted, ref, watch, type ComputedRef } from "vue";
import type { Cell } from "./scene";

// Keep the HTML board usable while Three.js loads and after GPU context loss.
export function useBoardScene(cells: ComputedRef<Cell[]>, size: number) {
  const canvas = ref<HTMLCanvasElement>();
  const flat = ref(true);
  const available = ref(false);
  let close: (() => void) | undefined;
  let stopped = false;
  function fallback() {
    flat.value = true;
    available.value = false;
    close?.();
    close = undefined;
  }
  onMounted(async () => {
    try {
      const { drawBoard } = await import("./scene");
      const element = canvas.value;
      if (stopped || !element) return;
      const scene = drawBoard(element, size);
      const draw = () => {
        if (flat.value) return;
        try {
          scene.paint(cells.value);
        } catch {
          fallback();
        }
      };
      const stop = watch([cells, flat], draw);
      // A theme change sets the root's colour tokens: repaint in the new colours.
      const themed = new MutationObserver(draw);
      themed.observe(document.documentElement, { attributes: true, attributeFilter: ["style"] });
      close = () => {
        stop();
        themed.disconnect();
        element.removeEventListener("webglcontextlost", fallback);
        scene.close();
      };
      element.addEventListener("webglcontextlost", fallback);
      available.value = true;
      flat.value = false;
    } catch {
      fallback();
    }
  });
  onUnmounted(() => {
    stopped = true;
    fallback();
  });
  return { canvas, flat, available };
}

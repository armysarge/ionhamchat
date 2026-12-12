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
      const stop = watch([cells, flat], ([next, hidden]) => {
        if (!hidden) {
          try {
            scene.paint(next);
          } catch {
            fallback();
          }
        }
      });
      close = () => {
        stop();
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

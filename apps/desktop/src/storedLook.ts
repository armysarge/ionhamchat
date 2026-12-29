// The waterfall's look as this computer keeps it: one for every waterfall in the window.
import { ref, watch, type Ref } from "vue";
import { type Look, readLook } from "./waterfallLook";

const KEY = "mc.waterfallLook";

export function storedLook(): Ref<Look> {
  const look = ref<Look>((() => {
    try {
      return readLook(localStorage.getItem(KEY));
    } catch {
      return readLook(null);
    }
  })());
  watch(look, (v) => {
    try {
      localStorage.setItem(KEY, JSON.stringify(v));
    } catch {
      // Storage may be unavailable: the choice then lasts for this run only.
    }
  }, { deep: true });
  return look;
}

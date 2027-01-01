// The layout chosen on this computer (layout.ts), whichever station is on the screen: kept between
// runs like the station panel's state (stripState.ts).
import { ref, watch } from "vue";
import { hasPart, LAYOUT_KEY, readLayout, type Layout, type Part } from "./layout.ts";

export const layout = ref<Layout>(
  (() => {
    try {
      return readLayout(localStorage.getItem(LAYOUT_KEY));
    } catch {
      return "full";
    }
  })(),
);
watch(layout, (v) => {
  try {
    localStorage.setItem(LAYOUT_KEY, v);
  } catch {
    // Storage may be unavailable: the choice then lasts for this run only.
  }
});

export const shows = (part: Part, inUse = false): boolean => hasPart(layout.value, part, inUse);

// Whether the question mark is waiting for a click, and whether the manual is open and where
// (help.ts, HelpPointer.vue, ManualPanel.vue).
import { reactive } from "vue";
import { tour } from "./tourState.ts";

export const help = reactive({
  pointing: false,
  manual: false,
  /** The part of the manual to show: a chapter's or section's id, or "" for its contents. A new object each time, so asking again goes there again. */
  place: { id: "" },
});

/** The next click explains what it lands on. */
export function startPointing(): void {
  // The tour has the window to itself, and nothing can lie over the browser's own modal boxes.
  if (tour.open || document.querySelector("dialog[open]")) return;
  help.pointing = true;
}

export function openManual(id = ""): void {
  help.pointing = false;
  help.manual = true;
  help.place = { id };
}

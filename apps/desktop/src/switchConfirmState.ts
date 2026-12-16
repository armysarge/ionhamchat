// Ask before a station switch discards unsaved edits (audit 2 L39, owner
// 16 Dec). SwitchConfirm.vue shows the question; every switch waits on it.
import { reactive } from "vue";
import { mustAsk } from "./unsavedForms";

export const switchAsk = reactive({ open: false, forms: [] as string[] });
let answer: ((go: boolean) => void) | null = null;

/** Switch and discard (true), or keep editing (false; also Escape and a click outside). */
export function answerSwitch(go: boolean) {
  const reply = answer;
  answer = null;
  switchAsk.open = false;
  reply?.(go);
}

/** Whether the switch from `activeId` to `toId` may go: at once when nothing would be lost. */
export function askToSwitch(toId: string | null, activeId: string | null | undefined): Promise<boolean> {
  const forms = mustAsk(toId, activeId);
  if (forms.length === 0) return Promise.resolve(true);
  // A question still open is answered "keep editing" by a newer one.
  answerSwitch(false);
  Object.assign(switchAsk, { open: true, forms });
  return new Promise((resolve) => (answer = resolve));
}

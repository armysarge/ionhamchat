// Forms of the station in use with edits not yet saved (audit 2 L39, owner
// 16 Dec): a station switch replaces them, so it asks first. Each form
// reports itself by the translation key of its title.
import { reactive } from "vue";

const unsaved = reactive(new Set<string>());

export function markUnsaved(titleKey: string, on: boolean) {
  if (on) unsaved.add(titleKey);
  else unsaved.delete(titleKey);
}

/** The forms a switch from `activeId` to `toId` would discard (none when it is no switch). */
export function mustAsk(toId: string | null, activeId: string | null | undefined): string[] {
  if (toId === (activeId ?? null)) return [];
  return [...unsaved];
}

// What the shell can spell check in the window's language, and its answers.
import { invoke } from "@tauri-apps/api/core";
import { reactive } from "vue";
import { currentLocale } from "./i18n";
import { radioWord, wordAt, type Misspelled, type Word } from "./spelling";

export const spell = reactive({
  /** The app draws the red lines itself (Windows); else the web view does. */
  own: false,
  /** A dictionary for the window's language is installed. */
  available: true,
});

/** Follow the window's language. */
export async function setSpellLanguage(locale: string) {
  try {
    const support = await invoke<{ own: boolean; available: boolean }>("spell_language", { locale });
    if (locale === currentLocale()) Object.assign(spell, support);
  } catch (e) {
    console.warn("spell check:", e);
  }
}

export const findMisspelled = (text: string) => invoke<Misspelled[]>("spell_check", { text, locale: currentLocale() });

type Field = HTMLInputElement | HTMLTextAreaElement;
/** Whether `el` is spell checked, by the web view or by the app (Composer marks its box). */
export const isChecked = (el: HTMLElement | null): el is Field =>
  (el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && el.type === "text")) && (el.spellcheck || el.dataset.spell === "on");

/** The misspelled word under the pointer (or at the cursor), with its corrections; null when there is none. */
export async function correctionsAt(el: Field, x: number, y: number): Promise<{ word: Word; suggestions: string[] } | null> {
  const doc = document as Document & { caretPositionFromPoint?: (x: number, y: number) => { offsetNode: Node; offset: number } | null };
  const hit = doc.caretPositionFromPoint?.(x, y);
  const word = wordAt(el.value, hit?.offsetNode === el ? hit.offset : (el.selectionStart ?? 0));
  if (!word || radioWord(word.text)) return null;
  const suggestions = await invoke<string[] | null>("spell_suggest", { word: word.text, locale: currentLocale() }).catch(() => null);
  return suggestions && { word, suggestions };
}

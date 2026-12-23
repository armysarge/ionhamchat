// Spell check in the page: which word was clicked, and which words get the red
// line where the app draws it (Windows; on Linux the web view does). The words
// are looked up by the shell (src-tauri/src/spelling.rs), on this computer.
// No Vue here: the rules are tested on their own.

/** A misspelled word: UTF-16 offsets, as in a string. */
export interface Misspelled {
  start: number;
  length: number;
}
export interface Word {
  start: number;
  end: number;
  text: string;
}

const WORD = /[\p{L}\p{M}\p{N}]+(?:['’-][\p{L}\p{M}\p{N}]+)*/gu;

/** The word at `offset` in `text` (inside it or at either edge), or null. */
export function wordAt(text: string, offset: number): Word | null {
  for (const m of text.matchAll(WORD)) {
    if (m.index > offset) break;
    const end = m.index + m[0].length;
    if (offset <= end) return { start: m.index, end, text: m[0] };
  }
  return null;
}

/** Callsigns, Q codes and the like: a digit, or all capitals. Never misspelled. */
export const radioWord = (word: string) => /\p{N}/u.test(word) || (word.length > 1 && word === word.toUpperCase() && word !== word.toLowerCase());

export interface Piece {
  text: string;
  bad: boolean;
}

/** `text` cut into plain and misspelled pieces. The word still being typed
 *  (its end is at `typing`) is left alone until it is finished. */
export function pieces(text: string, errors: Misspelled[], typing: number | null): Piece[] {
  const out: Piece[] = [];
  let at = 0;
  for (const { start, length } of [...errors].sort((a, b) => a.start - b.start)) {
    const end = start + length;
    if (start < at || length <= 0 || end > text.length || end === typing || radioWord(text.slice(start, end))) continue;
    if (start > at) out.push({ text: text.slice(at, start), bad: false });
    out.push({ text: text.slice(start, end), bad: true });
    at = end;
  }
  if (at < text.length) out.push({ text: text.slice(at), bad: false });
  return out;
}

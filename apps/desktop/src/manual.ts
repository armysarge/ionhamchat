// The user manual inside the app: finding words in it, and its labels in the app's language.
// The text itself is manual/manual.html, put in when the app is built (manualPlugin.mjs).

export interface Section { id: string; title: string }
/** Labels in `title` and `html` are still {{key}} (showLabels). */
export interface Chapter { id: string; title: string; html: string; sections: Section[] }

const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** Each {{key|name=value}} as the app shows it now. */
export const showLabels = (html: string, label: (key: string, args: Record<string, string>) => string): string =>
  html.replace(/\{\{([^{}|]+)(?:\|([^{}]*))?\}\}/g, (_, key: string, given?: string) =>
    `<b class="ui">${escape(label(key, Object.fromEntries((given ?? "").split("|").filter(Boolean).map((a) => a.split("=") as [string, string]))))}</b>`);

const ENTITIES: Record<string, string> = { "&lt;": "<", "&gt;": ">", "&quot;": '"', "&nbsp;": " ", "&amp;": "&" };
/** The words of a piece of the manual, without its markup. */
export const plain = (html: string): string =>
  html.replace(/<\/(?:p|li|td|th|tr|h\d|figcaption|div|pre)>/g, " ").replace(/<[^>]+>/g, "").replace(/&\w+;/g, (e) => ENTITIES[e] ?? e).replace(/\s+/g, " ").trim();

/** For comparing: capitals and accents do not count. The length stays the same, so places in it are places in the text. */
export const fold = (s: string): string => [...s].map((c) => {
  const f = c.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
  return f.length === c.length ? f : c;
}).join("");

export const wordsOf = (query: string): string[] => [...new Set(fold(query).split(/\s+/).filter(Boolean))];

/** A piece of the manual to search: a section, or what a chapter says before its first one. */
export interface Part { id: string; chapter: string; title: string; text: string; folded: string }
export interface Hit { id: string; chapter: string; title: string; snippet: string }

export function partsOf(chapters: Chapter[]): Part[] {
  return chapters.flatMap((c) => {
    const chapter = plain(c.title);
    const pieces = c.html.split(/(?=<h2 )/);
    // A chapter can start with its first section at once.
    const [intro, ...rest] = pieces.length > c.sections.length ? pieces : ["", ...pieces];
    const part = (id: string, title: string, html: string): Part => {
      const text = plain(html);
      return { id, chapter: title === chapter ? "" : chapter, title, text, folded: fold(text) };
    };
    return [
      part(c.id, chapter, intro),
      ...rest.map((html, i) => part(c.sections[i].id, plain(c.sections[i].title), html.replace(/^<h2 [\s\S]*?<\/h2>/, ""))),
    ];
  });
}

const AROUND = 60;
/** The text around the first of the words, cut at spaces. */
function snippet(p: Part, words: string[]): string {
  const at = Math.min(...words.map((w) => p.folded.indexOf(w)).filter((i) => i >= 0));
  if (!Number.isFinite(at)) return p.text.slice(0, 2 * AROUND).replace(/\s\S*$/, "") + (p.text.length > 2 * AROUND ? "…" : "");
  const from = at <= AROUND ? 0 : p.text.indexOf(" ", at - AROUND) + 1;
  const end = at + 2 * AROUND >= p.text.length ? p.text.length : p.text.lastIndexOf(" ", at + 2 * AROUND);
  return (from ? "…" : "") + p.text.slice(Math.min(from, at), Math.max(end, at)) + (end < p.text.length ? "…" : "");
}

/** The parts that have every word, those with all of them in the title first. */
export function search(parts: Part[], query: string): Hit[] {
  const words = wordsOf(query);
  if (!words.length) return [];
  const titled = (p: Part) => words.every((w) => fold(p.title).includes(w));
  return parts
    .filter((p) => words.every((w) => p.folded.includes(w) || fold(p.title).includes(w)))
    .sort((a, b) => Number(titled(b)) - Number(titled(a)))
    .map((p) => ({ id: p.id, chapter: p.chapter, title: p.title, snippet: snippet(p, words) }));
}

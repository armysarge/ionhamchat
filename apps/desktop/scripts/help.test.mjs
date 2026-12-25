// Help inside the app: every topic of the question mark has words in all four languages, a place in
// the manual and something on the screen, and the manual's own window finds and shows its text.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { chapters, flatten } from "../../../manual/render.mjs";
import { allShots } from "../../../manual/shots.mjs";
import { manualParts, sourceFiles } from "../../../manual/source.mjs";
import { HELP, SETTINGS_HELP, helpText } from "../src/help.ts";
import { fold, partsOf, plain, search, showLabels, wordsOf } from "../src/manual.ts";

const src = new URL("../src/", import.meta.url);
const read = (p) => readFileSync(new URL(p, src), "utf8");
const vue = readdirSync(src, { recursive: true }).filter((f) => f.endsWith(".vue")).map((f) => [f, read(f.replaceAll("\\", "/"))]);
const locales = Object.fromEntries(["en", "es", "fr", "pt-BR"].map((l) => [l, flatten(JSON.parse(read(`i18n/locales/${l}.json`)))]));
const book = chapters({ ...manualParts(), image: (name) => `${name}.webp` });

/** The topics the components name, also inside `:data-help="a ? 'x' : 'y'"`. */
const named = vue.flatMap(([file, text]) => [
  ...[...text.matchAll(/(?<![:\w-])(?:data-help|help)="([^"]+)"/g)].map((m) => [file, m[1]]),
  ...[...text.matchAll(/:(?:data-help|help)="([^"]+)"/g)].flatMap((m) => [...m[1].matchAll(/'([\w-]+)'/g)].map((q) => [file, q[1]])),
]);

test("everything marked for the question mark has a topic", () => {
  assert.ok(named.length > 80, `${named.length} marks found`);
  for (const [file, id] of named) assert.ok(id in HELP, `${file}: no topic "${id}" in help.ts`);
  // The buttons on the left and the settings pages take their topic from their own id.
  for (const [, id] of read("App.vue").matchAll(/\{ id: "(\w+)", page:/g)) assert.ok(id in HELP, `rail ${id}`);
  const tabs = [.../const TABS = \[([^\]]*)\]/.exec(read("views/Settings.vue"))[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(Object.keys(SETTINGS_HELP).sort(), [...tabs].sort());
});

test("every topic is on the screen somewhere", () => {
  const rail = [...read("App.vue").matchAll(/\{ id: "(\w+)", page:/g)].map((m) => m[1]);
  const used = new Set([...named.map(([, id]) => id), ...rail, ...Object.values(SETTINGS_HELP)]);
  assert.deepEqual(Object.keys(HELP).filter((id) => !used.has(id)), []);
});

test("every topic has a name and words in every language", () => {
  for (const [l, words] of Object.entries(locales)) {
    for (const id of Object.keys(HELP)) {
      assert.ok(words[HELP[id].title], `${l}: ${HELP[id].title}, the title of ${id}`);
      assert.ok(words[helpText(id)], `${l}: ${helpText(id)}, the text of ${id}`);
      assert.doesNotMatch(words[helpText(id)] + words[HELP[id].title], /\{/, `${l}: ${id} needs a value the help does not have`);
    }
  }
});

test("every topic leads to a place in the manual", () => {
  for (const [id, topic] of Object.entries(HELP)) {
    assert.ok(book.some((c) => c.id === topic.manual || c.html.includes(` id="${topic.manual}"`)), `${id}: the manual has no "${topic.manual}"`);
  }
});

test("the manual in the app is the whole manual, with nothing left unread", () => {
  const source = readFileSync(sourceFiles[0], "utf8").replace(/<!--[\s\S]*?-->/g, "");
  assert.equal(book.length, source.match(/<h1/g).length);
  assert.equal(book.flatMap((c) => c.sections).length, source.match(/<h2/g).length);
  const ids = new Set();
  for (const c of book) {
    const html = showLabels(c.html, (key, args) => {
      assert.ok(locales.en[key], key);
      return locales.en[key].replace(/\{(\w+)\}/g, (_, n) => args[n]);
    });
    assert.doesNotMatch(html, /\{\{|<shot|undefined/, c.title);
    // Nothing in it can run, or leave the app except by the links the shell knows.
    assert.doesNotMatch(html, /<script|<style|\son\w+=/i);
    for (const [, href] of html.matchAll(/href="([^"]*)"/g)) assert.match(href, /^#|\/(releases|issues)$/, href);
    for (const id of [c.id, ...[...html.matchAll(/ id="([^"]+)"/g)].map((m) => m[1])]) {
      assert.ok(!ids.has(id), `the id "${id}" is there twice`);
      ids.add(id);
    }
  }
  for (const c of book) for (const [, id] of c.html.matchAll(/href="#([^"]+)"/g)) assert.ok(ids.has(id), id);
});

test("a picture that is not taken yet is left out, and none is kept that no longer exists", () => {
  const html = chapters({ ...manualParts(), image: () => null }).map((c) => c.html).join("");
  assert.doesNotMatch(html, /<img|<figure/);
  const kept = readdirSync(new URL("../../../manual/pictures/", import.meta.url)).map((f) => f.replace(/\.webp$/, ""));
  assert.deepEqual(kept.filter((n) => !allShots.includes(n)), []);
});

test("labels are shown in the app's language, as text", () => {
  const label = (key, args) => (key === "a.b" ? `<Call> ${args.peer}` : "x");
  assert.equal(showLabels("Press {{a.b|peer=N1TEST}}.", label), 'Press <b class="ui">&lt;Call&gt; N1TEST</b>.');
});

test("searching: every word, without capitals or accents, titles first", () => {
  assert.equal(plain("<p>One&nbsp;<b>two</b></p><p>a &lt; b</p>"), "One two a < b");
  assert.equal(fold("Équipo"), "equipo");
  assert.deepEqual(wordsOf("  Dummy  load dummy "), ["dummy", "load"]);
  const parts = partsOf([
    { id: "c1", title: "Radio", html: "<p>Use a dummy load.</p><h2 id=\"tune\">Tune</h2><p>A carrier.</p>", sections: [{ id: "tune", title: "Tune" }] },
    { id: "c2", title: "Sound", html: "<p>Tune into a dummy load, then listen.</p>", sections: [] },
  ]);
  assert.deepEqual(search(parts, "LOAD dummy").map((h) => h.id), ["c1", "c2"]);
  assert.deepEqual(search(parts, "tune").map((h) => h.id), ["tune", "c2"]);
  assert.equal(search(parts, "tune")[0].chapter, "Radio");
  assert.deepEqual(search(parts, "   "), []);
  // A chapter that starts with a section: the words belong to that section.
  const direct = partsOf([{ id: "c1", title: "Radio", html: '<h2 id="a">One</h2><p>first</p><h2 id="b">Two</h2><p>second</p>', sections: [{ id: "a", title: "One" }, { id: "b", title: "Two" }] }]);
  assert.deepEqual(search(direct, "first").map((h) => h.id), ["a"]);
  assert.deepEqual(search(direct, "second").map((h) => h.id), ["b"]);
  assert.deepEqual(search(parts, "nothing"), []);
  const real = partsOf(book.map((c) => ({ ...c, html: showLabels(c.html, (k) => locales.en[k]) })));
  assert.ok(search(real, "dummy load").length > 1);
  for (const h of search(real, "antenna")) assert.ok(fold(h.snippet + h.title).includes("antenna"), h.id);
});

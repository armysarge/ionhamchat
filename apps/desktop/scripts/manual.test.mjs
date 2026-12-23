// The user manual (manual/): it names only labels, values and pictures that exist, so a
// renamed button fails here and not in a reader's hands. Printing it needs Windows
// (scripts/manual.mjs); this does not.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { flatten, frequencyRows, headingPages, radioNames, render } from "../../../manual/render.mjs";
import { allShots } from "../../../manual/shots.mjs";

const read = (p) => readFileSync(new URL(`../../../${p}`, import.meta.url), "utf8").replace(/\r/g, "");
const source = read("manual/manual.html");
const page = (over = {}) => render({
  source,
  labels: flatten(JSON.parse(read("apps/desktop/src/i18n/locales/en.json"))),
  values: { version: "1.2.3", mercury: "1.0", hamlib: "4.0", date: "January 2027" },
  radios: radioNames(read("crates/mercury-adapter/src/cat/builtin.mccat")),
  frequencies: frequencyRows(read("crates/mc-core/src/presets.rs")),
  shots: allShots,
  image: (name) => `${name}.png`,
  css: "",
  logo: "",
  ...over,
});

test("every label, value, picture and link in the manual exists", () => {
  const html = page();
  assert.ok(html.includes("For version 1.2.3"));
  assert.ok(html.includes("Icom</th><td>"), "the radios of the built-in list");
  assert.ok(html.includes("<td>14.085</td>"), "the suggested frequencies");
  assert.ok(!html.includes("undefined"));
});

test("every picture that is taken is used, once", () => {
  const used = [...source.replace(/<!--[\s\S]*?-->/g, "").matchAll(/<shot name="([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual([...used].sort(), [...allShots].sort());
});

test("a label, value, picture or link that does not exist stops the build", () => {
  assert.throws(() => page({ source: "{{nav.gone}}" }), /nav\.gone/);
  assert.throws(() => page({ source: "{{=gone}}" }), /gone/);
  assert.throws(() => page({ source: '<shot name="gone" alt="a">b</shot>' }), /gone/);
  assert.throws(() => page({ source: '<a href="#gone">x</a>' }), /#gone/);
  assert.throws(() => page({ source: "{{nav.map" }), /not understood/);
});

test("the contents list shows the page of each chapter", () => {
  const pdf = [
    "%PDF-1.4",
    "1 0 obj\n<</Type /Catalog\n/Pages 2 0 R\n/Dests 7 0 R>>\nendobj",
    "2 0 obj\n<</Type /Pages\n/Kids [3 0 R 6 0 R]>>\nendobj",
    "3 0 obj\n<</Type /Pages\n/Kids [5 0 R 4 0 R]>>\nendobj",
    "4 0 obj\n<</Type /Page>>\nendobj",
    "5 0 obj\n<</Type /Page>>\nendobj",
    "6 0 obj\n<</Type /Page>>\nendobj",
    "7 0 obj\n<</c1 [4 0 R /XYZ 0 1 0]\n/c1-1 [6 0 R /XYZ 0 1 0]>>\nendobj",
  ].join("\n");
  const pages = headingPages(pdf);
  assert.deepEqual(pages, { c1: 2, "c1-1": 3 });
  const html = page({ source: "<h1>One</h1><h2>Two</h2>", pages });
  assert.match(html, /1\. One<\/span><i>2<\/i>/);
  assert.match(html, /Two<\/span><i>3<\/i>/);
});

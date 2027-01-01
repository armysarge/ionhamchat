// Unit tests for src/layout.ts: what the simple layout has, and what comes back by itself.
// Run from the repo root: node --test apps/desktop/scripts/layout.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { LAYOUTS, hasPage, hasPart, hasSetting, readLayout } from "../src/layout.ts";

const read = (p) => readFileSync(new URL(`../src/${p}`, import.meta.url), "utf8");
const pages = [...read("App.vue").matchAll(/\{ id: "(\w+)", page:/g)].map((m) => m[1]);
const settings = [.../const TABS = \[([^\]]*)\]/.exec(read("views/Settings.vue"))[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);

test("the full layout is the default, also for anything that was not written by this version", () => {
  for (const kept of [null, "", "full", "emergency", "__proto__", "{}"]) assert.equal(readLayout(kept), "full", String(kept));
  assert.equal(readLayout("simple"), "simple");
});

test("the full layout has everything", () => {
  for (const id of pages) assert.ok(hasPage("full", id, false, 0), id);
  for (const id of settings) assert.ok(hasSetting("full", id, false), id);
  assert.ok(hasPart("full", "games"));
});

test("the simple layout has the pages for a contact, all of them real", () => {
  assert.deepEqual(pages.filter((id) => hasPage("simple", id, false, 0)), ["operate", "chats", "logbook", "map", "settings"]);
  const kept = settings.filter((id) => hasSetting("simple", id, false));
  // Without these a station cannot be set up, or the layout changed back.
  for (const id of ["station", "modem", "rig", "audio", "appearance"]) assert.ok(kept.includes(id), id);
  assert.equal(kept.length, 10);
});

test("what it leaves out comes back while it is open, waits for the operator or is on", () => {
  assert.ok(!hasPage("simple", "planned", false, 0));
  assert.ok(hasPage("simple", "planned", false, 1));
  assert.ok(hasPage("simple", "files", true, 0));
  assert.ok(hasSetting("simple", "relay", true));
  assert.ok(!hasPart("simple", "encryption-switch"));
  assert.ok(hasPart("simple", "encryption-switch", true));
});

test("each layout has its name and words in all four languages", () => {
  for (const l of ["en", "es", "fr", "pt-BR"]) {
    const words = JSON.parse(read(`i18n/locales/${l}.json`)).layout;
    for (const layout of LAYOUTS) assert.ok(words.name[layout] && words.about[layout], `${l} ${layout}`);
  }
});

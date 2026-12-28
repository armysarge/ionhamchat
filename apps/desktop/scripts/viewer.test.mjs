// Another station on this screen: what this device may do there (src/viewer.ts).
import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { refusalOf, STATION_ONLY, stationOnScreen, VIEWER_TROUBLES } from "../src/viewer.ts";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const camel = (s) => s[0].toLowerCase() + s.slice(1);

test("a command the station does not let this device do is refused with the reason", () => {
  assert.equal(refusalOf("sendCq", "operate", ["sendCq"]), "");
  assert.equal(refusalOf("sendCq", "view", ["snapshot"]), "remote.notAllowed");
  assert.equal(refusalOf("sendCq", "settings", ["snapshot"]), "remote.unsupported");
  assert.equal(refusalOf("deleteProfile", "settings", []), "remote.stationOnly");
  // The shell's own: the window's language always, a file only for who may send one.
  assert.equal(refusalOf("setUiLanguage", "view", []), "");
  assert.equal(refusalOf("prepareFile", "view", ["snapshot"]), "remote.notAllowed");
  assert.equal(refusalOf("prepareFile", "operate", ["sendFile"]), "");
});

test("what stays at the station is what the station says", () => {
  const list = read("../../../crates/mc-remote/src/policy.rs").match(/Need::Station => \[([\s\S]*?)\n    \]/)[1].replace(/\/\/.*/g, "");
  const theirs = [...list.matchAll(/\w+/g)].map((m) => camel(m[0]));
  const byTheShell = ["prepareFile", "exportLogbook", "exportConversation", "exportNet", "setUiLanguage", "setNotifyPrefs"];
  assert.deepEqual([...STATION_ONLY].sort(), theirs.filter((c) => !byTheShell.includes(c)).sort());
});

test("every trouble the shell names has its words", () => {
  const list = read("../../../crates/mc-remote/src/viewer.rs").match(/pub enum Trouble \{([\s\S]*?)\n\}/)[1].replace(/\/\/.*/g, "");
  assert.deepEqual([...VIEWER_TROUBLES].sort(), [...list.matchAll(/\w+/g)].map((m) => camel(m[0])).sort());
});

test("the station on the screen is found by its key", () => {
  const known = { id: "a", name: "ZS6ABC", hosts: [], port: 1, role: "view" };
  assert.equal(stationOnScreen({ current: "a", stations: [known], link: null, pairing: false, deviceName: "" }), known);
  assert.equal(stationOnScreen({ current: null, stations: [known], link: null, pairing: false, deviceName: "" }), null);
  assert.equal(stationOnScreen(null), null);
});

test("v-needs names commands there are", () => {
  const known = read("../src/bindings/AppCommand.ts");
  for (const file of globSync("src/**/*.vue", { cwd: new URL("..", import.meta.url) })) {
    for (const [, name] of read(`../${file}`).matchAll(/v-needs="'(\w+)'"/g)) assert.ok(known.includes(`"type": "${name}"`), `${file}: ${name}`);
  }
});

// Unit tests for src/modems.ts: plain node (`node --test`), TypeScript by type stripping.
// Run from the repo root: node --test apps/desktop/scripts/modems.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { pairedModemAt, spectrumFor } from "../src/modems.ts";

const at = (kind, host = "127.0.0.1", controlPort = 8300) => ({ kind, host, controlPort });
const input = { from: "input", name: "Line 1" };

test("a modem is shown by its name and address", () => {
  assert.equal(pairedModemAt(at("varaHf")), "VARA HF · 127.0.0.1:8300");
  assert.equal(pairedModemAt(at("xara", "radio.lan", 8400)), "XARA HF · radio.lan:8400");
  assert.equal(pairedModemAt(at("data2g")), "Data2G · 127.0.0.1:8300");
  assert.equal(pairedModemAt(at("aether")), "Aether HF · 127.0.0.1:8300");
});

test("a new modem shows its own spectrum, or the sound input it uses", () => {
  assert.deepEqual(spectrumFor(at("xara"), []), { from: "modem", port: 8080 });
  assert.deepEqual(spectrumFor(at("varaHf"), [null, undefined]), { from: "auto" });
  assert.deepEqual(spectrumFor(at("data2g"), []), { from: "auto" });
  assert.deepEqual(spectrumFor(at("aether"), []), { from: "auto" });
});

test("saving a modem's ports again keeps the spectrum chosen for it", () => {
  const known = [{ kind: "existing", ...at("existing") }, { ...at("varaHf"), spectrum: input }];
  assert.equal(spectrumFor(at("varaHf", " 127.0.0.1 "), known), input);
  assert.deepEqual(spectrumFor(at("xara"), known), { from: "modem", port: 8080 }, "another modem");
  assert.deepEqual(spectrumFor(at("varaHf", "radio.lan"), known), { from: "auto" }, "another computer");
  assert.deepEqual(spectrumFor(at("varaHf", "127.0.0.1", 8400), known), { from: "auto" }, "another port");
});

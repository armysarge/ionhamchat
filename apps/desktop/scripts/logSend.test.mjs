// Unit tests for src/logSend.ts: what the Logbook says of a contact that goes
// to logging programs. Run from the repo root: node --test apps/desktop/scripts/logSend.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { newerRecord, placeName, sendState, unsent } from "../src/logSend.ts";

const at = (id, on = true) => ({ id, on, place: { kind: "program", format: "adif", host: "127.0.0.1", port: 2333 } });
const went = (target, failure = null) => ({ target, failure, detail: null, atUtc: "" });
const q = (state, ...logSent) => ({ state, logSent });

test("a contact is sent once every place that is on has had it", () => {
  const two = [at("a"), at("b")];
  assert.equal(sendState(q("final", went("a"), went("b")), two), "sent");
  assert.equal(sendState(q("final", went("a")), two), "notSent");
  assert.equal(sendState(q("final", went("a")), [at("a"), at("b", false)]), "sent");
  assert.equal(sendState(q("final", went("a"), went("b", "nobodyListening")), two), "failed");
  assert.equal(sendState(q("final", went("a", "noBand"), went("b", "noBand")), two), "noBand");
  assert.equal(sendState(q("draft"), two), "", "a draft goes nowhere yet");
  assert.equal(sendState(q("final"), []), "", "nothing is said when nothing is sent anywhere");
});

test("only what can go is counted as waiting", () => {
  const qsos = [q("draft"), q("final"), q("final", went("a")), q("final", went("a", "notWritten")), q("final", went("a", "noBand"))];
  assert.equal(unsent(qsos, [at("a")]), 2);
});

test("a file is named without its folder", () => {
  for (const path of ["/home/pat/my.adi", "C:\\logs\\my.adi", "my.adi"]) assert.equal(placeName({ id: "f", on: true, place: { kind: "file", path } }), "my.adi");
  assert.equal(placeName(at("a")), "127.0.0.1:2333");
});

test("a late answer does not undo what became of the contact", () => {
  const known = q("final", went("a"));
  assert.deepEqual(newerRecord(known, q("final")).logSent, known.logSent);
  assert.deepEqual(newerRecord(undefined, q("final")).logSent, []);
  assert.deepEqual(newerRecord(q("draft"), known), known);
});

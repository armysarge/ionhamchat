// Unit tests for src/queueNote.ts: what a chat with no link says about its messages.
// Run from the repo root: node --test apps/desktop/scripts/queueNote.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { autoState, queuedCount, queueNote } from "../src/queueNote.ts";

const A = "ZS6ABC", B = "ZS1XYZ";

test("a chat says its messages wait unless its own station is on the link", () => {
  assert.equal(queueNote(A, "listening", null, null), "waiting");
  assert.equal(queueNote(A, "unavailable", null, null), "waiting");
  assert.equal(queueNote(A, "connected", A, A), null);
  assert.equal(queueNote(A, "connected", B, B), "waiting", "the link is with another station");
  assert.equal(queueNote("", "listening", null, null), null, "no chat open");
});

test("while the link is set up they go once it is up, and a link that is ending takes no more", () => {
  assert.equal(queueNote(A, "calling", null, A), "connecting");
  assert.equal(queueNote(A, "negotiating", null, A), "connecting");
  assert.equal(queueNote(A, "calling", null, B), "waiting");
  assert.equal(queueNote(A, "draining", A, A), "waiting");
});

test("only our own messages that no link has taken count as queued", () => {
  const m = (direction, state) => ({ direction, state });
  assert.equal(queuedCount([m("out", "queued"), m("out", "queued"), m("out", "submitting"), m("out", "uncertain"), m("in", "received")]), 2);
});

test("auto-connect is read for the open station only", () => {
  const list = [{ peer: A, calls: 0, maxCalls: 3, gaveUp: false }, { peer: B, calls: 3, maxCalls: 3, gaveUp: true }];
  assert.deepEqual([A, B, "ZS9ZZZ"].map((p) => autoState(list, p)), ["on", "gaveUp", "off"]);
  assert.equal(autoState(undefined, A), "off");
});

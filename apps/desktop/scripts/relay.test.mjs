// Unit tests for src/relay.ts: the order of the carried messages, when sending
// through a relay is on offer, and the words under a relayed message.
// Run from the repo root: node --test apps/desktop/scripts/relay.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { isHeld, relayBlock, relayDetail, relayLine, relayOrder, toDecide } from "../src/relay.ts";

const item = (id, state, receivedUtc) => ({ id, state, receivedUtc, origin: "ZS1AAA", destination: "ZS1CCC" });
const msg = (direction, state, relay) => ({ id: "1", peer: "ZS1CCC", direction, state, relay });
const mark = (detail = null, via = "ZS1RLY") => ({ via, signature: null, writtenUtc: null, detail });

test("what needs a decision comes first, then what is held, then the past", () => {
  const items = [
    item("a", "delivered", "2026-12-24T12:00:00Z"),
    item("b", "waiting", "2026-12-24T09:00:00Z"),
    item("c", "review", "2026-12-24T08:00:00Z"),
    item("d", "refused", "2026-12-24T13:00:00Z"),
  ];
  assert.deepEqual(relayOrder(items).map((i) => i.id), ["c", "b", "d", "a"]);
  assert.equal(toDecide(items), 1);
  assert.deepEqual(items.filter(isHeld).map((i) => i.id), ["b", "c"]);
});

test("sending through a relay is not offered while linked with the station, or encrypted", () => {
  assert.equal(relayBlock("", null, false), "relay.send.noPeer");
  assert.equal(relayBlock("ZS1CCC", "ZS1CCC", false), "relay.refused.linked");
  assert.equal(relayBlock("ZS1CCC", null, true), "relay.refused.encrypted");
  assert.equal(relayBlock("ZS1CCC", "ZS1RLY", false), null);
});

test("the line under a message says where it is", () => {
  assert.equal(relayLine(msg("out", "relay_waiting", mark())), "relay.line.waiting");
  assert.equal(relayLine(msg("out", "with_relay", mark())), "relay.line.with");
  assert.equal(relayLine(msg("out", "delivered", mark())), "relay.line.sent");
  assert.equal(relayLine(msg("in", "received", mark())), "relay.line.received");
  assert.equal(relayLine(msg("in", "received", null)), null);
});

test("while a direct copy is on its way the relay is not named", () => {
  for (const s of ["queued", "submitting", "awaiting_receipt"]) {
    assert.equal(relayLine(msg("out", s, mark("full"))), null);
    assert.equal(relayDetail(msg("out", s, mark("full"))), null);
  }
});

test("the relay's answer has words, except the plain yes and what is unknown", () => {
  assert.equal(relayDetail(msg("out", "relay_waiting", mark("notRelaying"))), "relay.detail.notRelaying");
  assert.equal(relayDetail(msg("out", "with_relay", mark("review"))), "relay.detail.review");
  assert.equal(relayDetail(msg("out", "with_relay", mark("accepted"))), null);
  assert.equal(relayDetail(msg("out", "failed", mark("somethingNew"))), null);
  // The direct copy took the relayed one's place: no station to name, but a word.
  assert.equal(relayLine(msg("in", "received", mark("differed", null))), null);
  assert.equal(relayDetail(msg("in", "received", mark("differed", null))), "relay.detail.differed");
});

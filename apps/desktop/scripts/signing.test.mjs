// Unit tests for src/signing.ts (signed messages, 12 Dec 2026): which text a
// link or broadcast signature shows, and a broadcast row gaining its
// signature after it was listed.
// Run from the repo root: node --test apps/desktop/scripts/signing.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { applyBroadcastSignature, linkSignatureKey, signedMarkKey } from "../src/signing.ts";

test("verified, noKey, mismatch and unsigned map to their texts", () => {
  assert.equal(linkSignatureKey({ result: "verified", fingerprint: "15f742d27d6487bb" }), "verified");
  assert.equal(linkSignatureKey({ result: "noKey" }), "noKey");
  assert.equal(linkSignatureKey({ result: "mismatch" }), "mismatch");
  assert.equal(linkSignatureKey(null), null);
  assert.equal(linkSignatureKey(undefined), null);
  assert.equal(signedMarkKey({ result: "verified", fingerprint: "x" }), "verified");
  assert.equal(signedMarkKey(null), null, "unsigned shows nothing");
});

test("a mismatch is never hidden", () => {
  assert.equal(signedMarkKey({ result: "mismatch" }), "mismatch");
  assert.equal(linkSignatureKey({ result: "mismatch" }), "mismatch");
});

test("a broadcast row gains its signature by id, and nothing else changes", () => {
  const rows = [
    { id: 2, callsign: "ZS6PEER", message: "two", signature: null },
    { id: 1, callsign: "ZS6PEER", message: "one", signature: null },
  ];
  const sig = { result: "verified", fingerprint: "15f742d27d6487bb" };
  const got = applyBroadcastSignature(rows, 1, sig);
  assert.deepEqual(got[1], { ...rows[1], signature: sig });
  assert.equal(got[0], rows[0], "the other row is the same object");
  assert.notEqual(got, rows, "a new list, so Vue sees the change");
  assert.deepEqual(applyBroadcastSignature(rows, 9, sig), rows, "an unknown id changes nothing");
});

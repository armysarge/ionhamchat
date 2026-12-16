import test from "node:test";
import assert from "node:assert/strict";
import { pendingMerge } from "../src/pendingMerge.ts";

// Audit 2 L34: a second change made before the first save reached the
// snapshot builds on that first change, not on the older snapshot.
test("a change before the last save settles keeps that save's change", () => {
  const m = pendingMerge();
  const snapshot = { message: false, incoming: false };
  const first = m.next(snapshot, { message: true });
  const second = m.next(snapshot, { incoming: true });
  assert.deepEqual(second, { message: true, incoming: true });
  m.settled(first);
  // Still waiting on the second save: a third change builds on it.
  assert.deepEqual(m.next(snapshot, { message: false }), { message: false, incoming: true });
});

test("once every save has settled, changes build on the snapshot again", () => {
  const m = pendingMerge();
  const a = m.next({ x: 1, y: 1 }, { x: 2 });
  m.settled(a);
  assert.deepEqual(m.next({ x: 5, y: 5 }, { y: 6 }), { x: 5, y: 6 });
});

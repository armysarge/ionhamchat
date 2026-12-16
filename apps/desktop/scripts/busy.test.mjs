import test from "node:test";
import assert from "node:assert/strict";
import { useBusy } from "../src/busy.ts";

// Audit 2 L41: a double click sends the command once.
test("a second run while the first is in flight does nothing", async () => {
  const { busy, run } = useBusy();
  let calls = 0;
  let release;
  const first = run(() => { calls++; return new Promise((r) => (release = r)); });
  assert.equal(busy.value, true);
  assert.equal(await run(async () => { calls++; }), undefined);
  release("done");
  assert.equal(await first, "done");
  assert.equal(busy.value, false);
  assert.equal(calls, 1);
});

test("a failed run frees the button again", async () => {
  const { busy, run } = useBusy();
  await assert.rejects(run(async () => { throw new Error("refused"); }));
  assert.equal(busy.value, false);
});

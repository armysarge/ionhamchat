// Unit tests for src/switchChange.ts: a switch whose change fails goes back to
// where it was, so it never shows a setting the core does not have (audit 2
// M16). Run from the repo root: node --test apps/desktop/scripts/switchChange.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { changeSwitch } from "../src/switchChange.ts";

const input = (checked) => ({ target: { checked } });

test("a change that works leaves the switch where it was put, with no error", async () => {
  const e = input(false);
  let sent;
  const err = await changeSwitch(e, async (on) => { sent = on; });
  assert.equal(err, null);
  assert.equal(sent, false);
  assert.equal(e.target.checked, false);
});

test("a change that fails puts the switch back, and gives the error", async () => {
  const e = input(false); // the operator switched it off
  const err = await changeSwitch(e, async () => { throw new Error("storage"); });
  assert.equal(e.target.checked, true, "the switch still shows off while the core is on");
  assert.equal(err.message, "storage");
});

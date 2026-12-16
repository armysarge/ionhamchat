import test from "node:test";
import assert from "node:assert/strict";
import { markUnsaved, mustAsk } from "../src/unsavedForms.ts";

// Audit 2 L39 (owner, 16 Dec): switching station asks first when a form of
// the station in use has unsaved edits, and names those forms.
test("a switch asks only while a form has unsaved edits", () => {
  assert.deepEqual(mustAsk("b", "a"), []);
  markUnsaved("stationInfo.title", true);
  markUnsaved("rigSettings.title", true);
  assert.deepEqual(mustAsk("b", "a"), ["stationInfo.title", "rigSettings.title"]);
  // Picking the station already in use changes nothing: no question.
  assert.deepEqual(mustAsk("a", "a"), []);
  markUnsaved("stationInfo.title", false);
  assert.deepEqual(mustAsk("b", "a"), ["rigSettings.title"]);
  markUnsaved("rigSettings.title", false);
  assert.deepEqual(mustAsk(null, "a"), []);
});

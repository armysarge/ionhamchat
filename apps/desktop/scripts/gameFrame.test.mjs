// What chat treats as a game move (src/games/frame.ts) is exactly what the games read (rules.ts).
import test from "node:test";
import assert from "node:assert/strict";
import { isGameMove } from "../src/games/frame.ts";
import { wire } from "../src/games/rules.ts";

test("a game frame is a game move", () => {
  for (const action of ["IC", "A", "e2e4", "e7e8q", "F99", "M24", "L48", "P"]) assert.ok(isGameMove(wire("80154b09b176adfe", 3, action)), action);
});

test("other text is not", () => {
  for (const body of ["MCG1 is the games protocol", "MCG1 80154B09B176ADFE 0 IC", "MCG1 80154b09b176adfe 01 A", "MCG1 80154b09b176adfe 0 IC extra", " MCG1 80154b09b176adfe 0 IC", "hello"]) {
    assert.equal(isGameMove(body), false, body);
  }
});

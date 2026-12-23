// Unit tests for src/headerFit.ts: plain node (`node --test`), TypeScript by type stripping.
// The real header is measured by lab/windows/header-check.mjs.
// Run from the repo root: node --test apps/desktop/scripts/headerFit.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { FIT_STEPS, fewestSteps, fitTokens, onlyDigitsChanged } from "../src/headerFit.ts";

test("no more parts go than needed", () => {
  assert.equal(fewestSteps(() => true), 0);
  assert.equal(fewestSteps((n) => n >= 3), 3);
  assert.equal(fewestSteps((n) => n >= 3, 5), 5, "while resizing, none come back");
  assert.equal(fewestSteps(() => false), FIT_STEPS, "all of them when nothing fits");
  assert.equal(fitTokens(0), "");
  assert.equal(fitTokens(3), "1 2 3");
});

test("a ticking clock does not measure the header again", () => {
  assert.ok(onlyDigitsChanged("11:29:49 UTC", "11:29:50 UTC"));
  assert.ok(!onlyDigitsChanged("01:00:00", "59:59"), "a shorter countdown leaves room");
  assert.ok(!onlyDigitsChanged("ready", "calling"));
});

test("App.vue has a style for every step", () => {
  const app = readFileSync(new URL("../src/App.vue", import.meta.url), "utf8");
  const steps = new Set([...app.matchAll(/header\[data-fit~="(\d+)"\]/g)].map((m) => Number(m[1])));
  assert.deepEqual([...steps].sort((a, b) => a - b), Array.from({ length: FIT_STEPS }, (_, i) => i + 1));
});

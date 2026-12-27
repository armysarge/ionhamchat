// Unit tests for src/buildKind.ts: Diagnostics is on the rail for development
// builds only, not for a beta or a release (owner, 26 Dec).
// Run from the repo root: node --test apps/desktop/scripts/buildKind.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { isPreRelease, showDiagnostics } from "../src/buildKind.ts";

test("a beta or other pre-release does not show Diagnostics", () => {
  assert.equal(showDiagnostics({ app_version: "0.5.0-beta.1", simulator: false }), false);
  assert.equal(showDiagnostics({ app_version: "1.0.0-rc.2", simulator: false }), false);
  assert.equal(showDiagnostics({ app_version: "1.0.0-alpha", simulator: false }), false);
});

test("a release does not either", () => {
  assert.equal(showDiagnostics({ app_version: "1.0.0", simulator: false }), false);
  assert.equal(showDiagnostics({ app_version: "2.3.1+build.7", simulator: false }), false);
});

test("only a pre-release is called a beta", () => {
  assert.equal(isPreRelease("0.5.0-beta.12"), true);
  assert.equal(isPreRelease("0.6.0"), false);
});

test("a development build always does", () => {
  assert.equal(showDiagnostics({ app_version: "1.0.0", simulator: true }), true);
});

test("before the shell has said, it does not (no flash in a release)", () => {
  assert.equal(showDiagnostics(null), false);
});

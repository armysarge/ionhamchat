// Unit tests for src/plans.ts: which list a planned contact is in, its times
// and what the form takes. Run from the repo root: node --test apps/desktop/scripts/plans.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
process.env.TZ = "Africa/Johannesburg";
const {
  PLAN_MAX_DAYS, firstGuess, noteBytes, planDetail, planGroups, planLocal, planModem, planStrip, planUtc, plansToAnswer, timeProblem, utcFields, utcOf,
} = await import("../src/plans.ts");

const plan = (id, state, startUtc, more = {}) => ({ id, state, startUtc, peer: "ZS1AAA", detail: null, untold: false, active: false, missedUtc: null, ...more });

test("each plan is in one list, the next one first and the latest past one first", () => {
  const items = [
    plan("late", "agreed", "2026-12-30T19:00:00.000Z"), plan("soon", "own", "2026-12-29T19:00:00.000Z"),
    plan("asked", "offered", "2026-12-31T19:00:00.000Z"), plan("ours", "proposed", "2026-12-31T20:00:00.000Z"),
    plan("old", "done", "2026-12-01T19:00:00.000Z"), plan("newer", "cancelled", "2026-12-20T19:00:00.000Z"),
  ];
  const g = planGroups(items);
  const ids = (l) => l.map((p) => p.id);
  assert.deepEqual([ids(g.offers), ids(g.coming), ids(g.waiting), ids(g.past)], [["asked"], ["soon", "late"], ["ours"], ["newer", "old"]]);
  assert.equal(plansToAnswer(items), 1);
});

test("the line on every page: what is now, then what was missed", () => {
  const items = [
    plan("missed", "missed", "2026-12-28T19:00:00.000Z", { missedUtc: "2026-12-28T19:00:00.000Z" }),
    plan("next", "agreed", "2026-12-30T19:00:00.000Z"),
    plan("now", "agreed", "2026-12-29T19:00:00.000Z", { active: true, missedUtc: "2026-12-22T19:00:00.000Z" }),
  ];
  assert.deepEqual(planStrip(items).map((p) => p.id), ["now", "missed"]);
});

test("what the other station does not know yet is said", () => {
  assert.equal(planDetail(plan("a", "proposed", "", { untold: true })), "plans.detail.notSent");
  assert.equal(planDetail(plan("a", "cancelled", "", { untold: true, detail: "me" })), "plans.detail.untold");
  assert.equal(planDetail(plan("a", "proposed", "", { untold: true, detail: "unsupported" })), "plans.detail.unsupported");
  assert.equal(planDetail(plan("a", "declined", "", { detail: "them" })), "plans.detail.them");
  assert.equal(planDetail(plan("a", "agreed", "")), null);
});

test("the form's boxes are in UTC", () => {
  assert.deepEqual(utcFields(new Date("2026-12-31T22:30:00Z")), { date: "2026-12-31", time: "22:30" });
  assert.equal(utcOf("2026-12-31", "22:30"), "2026-12-31T22:30:00.000Z");
  assert.equal(utcOf("2027-02-31", "10:00"), null);
  assert.equal(utcOf("", "10:00"), null);
  const now = Date.parse("2026-12-28T14:29:00Z");
  assert.equal(firstGuess(now).toISOString(), "2026-12-28T15:00:00.000Z");
  assert.equal(firstGuess(now + 120_000).toISOString(), "2026-12-28T16:00:00.000Z");
  assert.equal(timeProblem(null, now), "missing");
  assert.equal(timeProblem("2026-12-28T14:00:00.000Z", now), "passed");
  assert.equal(timeProblem(new Date(now + (PLAN_MAX_DAYS + 1) * 86_400_000).toISOString(), now), "tooFar");
  assert.equal(timeProblem("2026-12-28T15:00:00.000Z", now), null);
});

test("this computer's time has its day only when that is another one", () => {
  assert.equal(planLocal("2026-12-29T19:00:00.000Z", "en"), "21:00");
  assert.match(planLocal("2026-12-29T23:00:00.000Z", "en"), /30.* 01:00$/);
  const u = planUtc("2026-12-29T23:00:00.000Z", "en");
  assert.match(u.day, /Tue.*29/);
  assert.equal(u.time, "23:00");
});

test("modems and notes", () => {
  assert.deepEqual(["builtIn", "existing", "varaHf", "xara", "data2g", "aether", "simulator"].map((kind) => planModem({ kind })), ["mercury", "mercury", "varaHf", "xara", "data2g", "aether", ""]);
  assert.equal(planModem(null), "");
  assert.equal(noteBytes(" é "), 2);
});

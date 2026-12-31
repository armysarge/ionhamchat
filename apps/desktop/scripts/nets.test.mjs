// Unit tests for src/nets.ts: how a net's texts read, where a station stands
// and who is next. Run from the repo root: node --test apps/desktop/scripts/nets.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
const { bytesOf, netAsk, netSays, netStand, nextInLine, toConfirm } = await import("../src/nets.ts");

const at = "2026-12-27T06:31:00.000Z";
const station = (no, call, more = {}) => ({ no, call, traffic: "none", byHand: false, confirmed: no !== null, inUtc: at, calledUtc: null, spokeUtc: null, leftUtc: null, ...more });
const net = (stations, more = {}) => ({ netCall: "ZS6NET", name: "Sunday Net", mine: true, me: "no", turn: null, then: null, closedUtc: null, stations, ...more });

test("a net message reads as words, and any other text as it is", () => {
  const says = (text) => netSays({ text });
  assert.deepEqual(says("NET OPEN Sunday Net"), { key: "open", params: {} });
  assert.deepEqual(says("net in zs6net tfc"), { key: "traffic", params: {} });
  assert.equal(says("NET IN ZS6NET PRI").key, "priority");
  assert.deepEqual(says("NET OK 3 ZS5GHI ZR6JKL"), { key: "ok", params: { list: "3 ZS5GHI, 4 ZR6JKL" } });
  assert.deepEqual(says("NET NEXT 1 ZS1ABC ZS2DEF"), { key: "nextThen", params: { call: "ZS1ABC", then: "ZS2DEF" } });
  assert.deepEqual(says("NET NEXT 1 ZS1ABC"), { key: "next", params: { call: "ZS1ABC" } });
  assert.equal(says("NET OUT ZS6NET").key, "out");
  assert.equal(says("NET CLOSE").key, "close");
  for (const text of ["", "Rain 12 mm", "net tonight 18:00", "NET CLOSE soon", "NET IN PROGRESS now please", "NET OK x ZS1ABC", "NET NEXT week"]) assert.equal(says(text), null, text);
});

test("each station stands somewhere, and who was told so is next, then priority traffic", () => {
  const n = net([
    station(1, "A1A", { calledUtc: at, spokeUtc: at }), station(2, "A2A", { calledUtc: at }), station(3, "A3A", { calledUtc: at }),
    station(4, "A4A"), station(5, "A5A"), station(6, "A6A", { traffic: "priority" }), station(7, "A7A", { confirmed: false }),
    station(8, "A8A", { leftUtc: at }), station(null, "A9A"),
  ], { turn: "A3A", then: "A4A" });
  assert.deepEqual(n.stations.map((s) => netStand(n, s)), ["done", "silent", "now", "next", "waiting", "waiting", "again", "left", "new"]);
  assert.equal(nextInLine(n), "A4A");
  assert.equal(nextInLine({ ...n, then: null }), "A6A");
  assert.equal(toConfirm(n), 2);
  assert.equal(nextInLine(net([station(null, "A9A"), station(1, "A1A", { calledUtc: at })])), null);
});

test("the line over the other pages asks only what matters", () => {
  const me = "ZS5GHI";
  assert.equal(netAsk(null, me), null);
  assert.equal(netAsk(net([]), me), "running");
  assert.equal(netAsk(net([station(null, "A1A")]), me), "confirm");
  const other = (more) => netAsk(net([], { mine: false, ...more }), me);
  assert.equal(other({}), "checkIn");
  assert.equal(other({ me: "in" }), null);
  assert.equal(other({ me: "in", turn: me }), "turn");
  assert.equal(other({ me: "in", then: me }), "next");
  assert.equal(other({ me: "left" }), null);
  assert.equal(other({ closedUtc: at }), null);
});

test("a name's length is in bytes", () => assert.equal(bytesOf(" Réseau "), 7));

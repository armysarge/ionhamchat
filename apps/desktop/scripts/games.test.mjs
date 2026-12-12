import test from "node:test";
import assert from "node:assert/strict";
import { randomFleet, replay, wire } from "../src/games/rules.ts";

const id = "1234567890abcdef";
const fleet = Array.from({ length: 17 }, (_, i) => i);
const load = () => fleet;
function row(seq, action, local = seq % 2 === 0, peer = "ZS1AAA", key = id) {
  return {
    seq,
    body: wire(key, seq, action),
    peer,
    direction: local ? "out" : "in",
    state: local ? "queued" : "received",
    id: String(seq),
  };
}
const series = (...actions) => actions.map((a, i) => row(i, a));
const reverse = (rows) =>
  rows.map((r) => ({
    ...r,
    direction: r.direction === "in" ? "out" : "in",
    state: r.direction === "in" ? "delivered" : "received",
  }));
const game = (rows) => replay(rows, load)[0];

test("same and different opponents can have concurrent games", () => {
  const rows = [
    row(0, "IT"),
    row(0, "IC", true, "ZS1AAA", "abcde12345678900"),
    row(0, "IB", false, "ZS2BBB"),
    row(1, "A"),
  ];
  const games = replay(rows, load);
  assert.equal(games.length, 3);
  assert.equal(games[0].kind, "T");
  assert.equal(games[0].next, 2);
  assert.equal(games[1].next, 1);
  assert.equal(games[2].mine, true);
});
test("consent, declines, duplicates, out-of-turn and illegal actions", () => {
  const start = series("IT", "D", "0");
  assert.equal(game(start).result, "declined");
  assert.equal(game(start).moves.length, 0);
  const rows = [
    row(0, "IT"),
    row(1, "A", true),
    row(2, "0"),
    row(1, "A"),
    row(1, "A"),
    row(2, "0", false),
    row(2, "0"),
    row(3, "0"),
    row(4, "1"),
  ];
  assert.equal(game(rows).next, 3);
  assert.deepEqual(game(rows).moves, ["X1"]);
  assert.equal(replay([{ ...row(0, "IT"), body: "hello" }], load).length, 0);
});
test("win, draw, restart and resignation", () => {
  const rows = series("IT", "A", "0", "3", "1", "4", "2", "7");
  assert.equal(game(rows).result, "won");
  assert.equal(game(reverse(rows)).result, "lost");
  assert.equal(game(rows).moves.length, 5);
  assert.equal(game(series("IT", "A", "0", "1", "2", "4", "3", "5", "7", "6", "8")).result, "draw");
  assert.equal(game(series("IT", "A", "R")).result, "resigned");
});
test("chess legality, mate and identical restored positions", () => {
  const rows = series("IC", "A", "f2f3", "e7e5", "g2g4", "d8h4");
  assert.equal(game(series("IC", "A", "e2e5")).next, 2);
  assert.equal(game(rows).result, "lost");
  assert.equal(game(reverse(rows)).result, "won");
  assert.equal(game(rows).chess.fen(), game(reverse(rows)).chess.fen());
  assert.equal(game(rows).moves.at(-1), "Qh4#");
});
test("Battleships uses private fleets and explicit hit reports", () => {
  for (let i = 0; i < 50; i++) {
    const f = randomFleet();
    assert.equal(new Set(f).size, 17);
    assert.ok(f.every((x) => x >= 0 && x < 100));
  }
  const rows = series("IB", "A", "F00");
  assert.equal(game(rows).pending, 0);
  assert.equal(game(reverse([...rows, row(3, "M")])).next, 3);
  rows.push(row(3, "H"), row(4, "F99", false), row(5, "M", true), row(6, "F00", true));
  assert.equal(game(rows).next, 6);
  assert.equal(game(rows).mine, true);
  assert.equal(game(reverse(rows)).mine, false);
  assert.equal(game(rows).shots[0].get(0), "H");
  assert.equal(game(rows).shots[1].get(99), "M");
});
test("last hit ends both boards", () => {
  const rows = series("IB", "A");
  const push = (a, mine) => rows.push(row(rows.length, a, mine));
  for (let i = 0; i < 17; i++) {
    push("F" + String(i).padStart(2, "0"), true);
    push("H", false);
    if (i < 16) {
      push("F" + (50 + i), false);
      push("M", true);
    }
  }
  assert.equal(game(rows).result, "won");
  assert.equal(game(reverse(rows)).result, "lost");
});

const four = (digits) => game(series("IF", "A", ...digits));
test("four in a row detects both diagonals, horizontal and vertical from either side", () => {
  for (const digits of ["1212121", "1727364", "12234334544", "76654554344"]) {
    const rows = series("IF", "A", ...digits);
    assert.equal(game(rows).result, "won", digits);
    assert.equal(game(reverse(rows)).result, "lost");
    assert.equal(game(rows).winning.length, 4);
    assert.deepEqual(game(rows).marks, game(reverse(rows)).marks);
    assert.equal(four(digits + "2").moves.length, digits.length);
  }
});
test("drops obey gravity, reject invalid or full columns and allow a draw", () => {
  assert.equal(four("4").marks[38], "X");
  assert.equal(four("1111111").moves.length, 6);
  assert.equal(four("8").moves.length, 0);
  assert.equal(four("211712743677312752132746643636564135525454").result, "draw");
});
const hike = (...trail) =>
  series("II", "A", ...trail.map((n) => (typeof n === "number" ? "M" + String(n).padStart(2, "0") : n)));
test("cooperative rescue and identical island state after resuming", () => {
  const rows = hike(6, 8, 5, 9, 10, 14, 15, 19, 16, 18, 17, 13, 12, 8, "B");
  for (let n = 2; n <= rows.length; n++) {
    const history = rows.slice(0, n);
    assert.deepEqual(game(history).island, game(reverse(history)).island);
  }
  assert.equal(game(rows).result, "rescued");
  assert.equal(game(reverse(rows)).result, "rescued");
  assert.equal(game(rows).island.wood, 5);
  assert.equal(game(rows).island.metal, 3);
});
test("island rejects jumps, sea, occupied tiles and early building", () => {
  for (const n of [0, 7, 11, 13, 25, "B"]) assert.equal(game(hike(n)).next, 2);
  assert.equal(game(hike(6, 8, 5, 9, 0)).next, 6);
  assert.equal(game(hike(12, 12)).next, 3);
  assert.equal(game(hike(12, 8, "B")).next, 4);
});
test("food is picked only once, starvation and storm end the match", () => {
  assert.equal(game(hike(6, 14, 11, 13, 6)).island.food, 9);
  assert.equal(game(hike(10, 8, 11, 13, 10, 8, 11, 13, 10, 8)).result, "hungry");
  const path = [6, 8, 7, 9, 6, 14, 5, 9, ...Array(3).fill([6, 14, 11, 9]).flat()];
  assert.equal(game(hike(...path)).result, "storm");
});

import { actions, coverage, startNetwork, radioTurn } from "../src/games/frequency.ts";
test("Frequency Wars rejects illegal sites, overdraws and upgrades beyond level three", () => {
  const s = startNetwork();
  const snapshot = structuredClone(s);
  for (const action of ["S27", "U27", "L21", "L48", "S99", "S1", "S22x", "U22", "R"])
    assert.equal(radioTurn(s, action), false);
  assert.deepEqual(s, snapshot);
  assert.deepEqual(actions(s, 22), ["L", "S"]);
  assert.ok(radioTurn(s, "S22"));
  assert.equal(s.power[0], 0);
  assert.deepEqual(s.points, [0, 0]);
  assert.ok(radioTurn(s, "P"));
  assert.deepEqual(s.power, [2, 8]);
  assert.equal(radioTurn(s, "U22"), false);
  assert.ok(radioTurn(s, "P") && radioTurn(s, "P") && radioTurn(s, "U22") && radioTurn(s, "P"));
  assert.equal(s.sites[22].level, 3);
  assert.equal(radioTurn(s, "U22"), false);
});
test("Frequency Wars terrain, changing propagation and neutral ties", () => {
  const s = startNetwork();
  const first = coverage(s);
  assert.equal(first.totals[0], first.totals[1]);
  assert.equal(first.signals[0][22], 1);
  assert.equal(first.signals[0][14], 2);
  s.sites[24] = { owner: 0, level: 2 };
  assert.equal(coverage(s).signals[0][24], 4);
  s.sites[24] = null;
  radioTurn(s, "P");
  radioTurn(s, "P");
  assert.equal(coverage(s).signals[0][21], 4);
  s.sites[23] = { owner: 0, level: 2 };
  s.sites[25] = { owner: 1, level: 2 };
  assert.equal(coverage(s).owners[24], -1);
});
test("Frequency Wars restores both perspectives, scores ten rounds and locks finished games", () => {
  const rows = series("IW", "A", "S14", ...Array(20).fill("P"));
  for (let i = 2; i <= rows.length; i++) {
    const h = rows.slice(0, i);
    assert.deepEqual(game(h).network, game(reverse(h)).network);
  }
  const g = game(rows);
  assert.equal(g.network.turn, 20);
  assert.equal(g.result, "won");
  assert.equal(game(reverse(rows)).result, "lost");
  assert.equal(game(series("IW", "A", ...Array(20).fill("P"))).result, "draw");
});

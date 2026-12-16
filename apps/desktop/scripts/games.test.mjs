import test from "node:test";
import assert from "node:assert/strict";
import { GameLog, OFFERED, titles, validFleet, randomFleet, replay, wire } from "../src/games/rules.ts";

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
// The hidden games' rules are kept: their tests replay them from both sides.
const everyKind = Object.keys(titles);
const hidden = (rows) => replay(rows, load, everyKind)[0];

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
  assert.equal(hidden(reverse(rows)).result, "lost");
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
  assert.equal(hidden(reverse(rows)).result, "lost");
});

const four = (digits) => game(series("IF", "A", ...digits));
test("four in a row detects both diagonals, horizontal and vertical from either side", () => {
  for (const digits of ["1212121", "1727364", "12234334544", "76654554344"]) {
    const rows = series("IF", "A", ...digits);
    assert.equal(game(rows).result, "won", digits);
    assert.equal(hidden(reverse(rows)).result, "lost");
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
    assert.deepEqual(hidden(history).island, hidden(reverse(history)).island);
  }
  assert.equal(game(rows).result, "rescued");
  assert.equal(hidden(reverse(rows)).result, "rescued");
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
    assert.deepEqual(hidden(h).network, hidden(reverse(h)).network);
  }
  const g = game(rows);
  assert.equal(g.network.turn, 20);
  assert.equal(g.result, "won");
  assert.equal(hidden(reverse(rows)).result, "lost");
  assert.equal(game(series("IW", "A", ...Array(20).fill("P"))).result, "draw");
});

test("live receipts preserve chess position, other matches and move count", () => {
  const log = new GameLog(load);
  const rows = series("IC", "A", "e2e4");
  log.apply(row(0, "IT", false, "ZS2BBB"));
  rows.forEach((r) => log.apply(r));
  const [match, other] = log.list();
  assert.equal(log.apply({ ...rows[2], state: "delivered" }), true);
  const [delivered, untouched] = log.list();
  assert.equal(untouched, other);
  assert.equal(delivered.chess, match.chess);
  assert.equal(delivered.next, 3);
  assert.equal(delivered.last.state, "delivered");
  assert.equal(log.apply({ ...row(2, "e2e4"), seq: 12 }), false);
  assert.equal(log.apply({ ...row(3, "e7e5"), seq: 13 }), true);
  assert.deepEqual(log.list()[0].moves, ["e4", "e5"]);
});
test("unknown direction, invalid delivery state, unrelated text and invalid frames stay out of the index", () => {
  const log = new GameLog(load);
  const invite = row(0, "IC");
  for (const r of [
    { ...invite, direction: "unknown" },
    { ...invite, state: "received" },
    { ...invite, direction: "in" },
    { ...invite, body: "hello" },
    { ...invite, body: invite.body + " extra" },
    { ...invite, body: invite.body.replace("MCG1", "MCG2") },
  ])
    assert.equal(log.apply(r), false);
  assert.deepEqual(log.list(), []);
  assert.ok(log.apply(invite));
  assert.equal(log.list()[0].chess, undefined);
});
test("a new defender loads its own fleet on acceptance, never from the wire", () => {
  let stored = [];
  const log = new GameLog(() => stored);
  const [invite, accept] = reverse(series("IB", "A"));
  log.apply(invite);
  stored = randomFleet();
  log.apply(accept);
  assert.deepEqual(log.list()[0].fleet, stored);
  assert.equal(accept.body, wire(id, 1, "A"));
  assert.ok(validFleet(stored));
  assert.equal(validFleet([8, 9, 10, 11, 12, 20, 21, 22, 23, 30, 31, 32, 40, 41, 42, 50, 51]), false);
  assert.equal(validFleet([...stored.slice(0, 16), stored[0]]), false);
});
test("missing private storage does not invalidate earlier hit reports on replay", () => {
  const rows = reverse(series("IB", "A", "F00", "H"));
  const g = replay(rows, () => [])[0];
  assert.equal(g.next, 4);
  assert.equal(g.shots[1].get(0), "H");
  assert.equal(g.fleet.length, 0);
});
test("chess castling, en passant and threefold repetition survive restoration", () => {
  const castle = game(series("IC", "A", "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "e1g1"));
  assert.equal(castle.moves.at(-1), "O-O");
  assert.equal(castle.chess.get("f1").type, "r");
  const ep = game(series("IC", "A", "e2e4", "a7a6", "e4e5", "d7d5", "e5d6"));
  assert.equal(ep.chess.get("d5"), undefined);
  assert.equal(ep.chess.get("d6").color, "w");
  const cycle = ["g1f3", "g8f6", "f3g1", "f6g8"];
  assert.equal(game(series("IC", "A", ...cycle, ...cycle)).result, "draw");
});
test("chess requires an explicit promotion choice and accepts underpromotion", () => {
  const prior = series("IC", "A", "a2a4", "h7h5", "a4a5", "h5h4", "a5a6", "h4h3", "a6b7", "h3g2");
  assert.equal(game([...prior, row(10, "b7a8")]).next, 10);
  assert.equal(game([...prior, row(10, "b7a8n")]).chess.get("a8").type, "n");
});

test("only chess, tic-tac-toe, Battleships and Four in a Row are offered for now", () => {
  // Island Survival and Frequency Wars stay in the rules but are hidden (owner, 12 Dec 2026).
  assert.deepEqual([...OFFERED], ["T", "C", "B", "F"]);
  assert.ok(OFFERED.every((k) => k in titles));
});

// Audit 2 L42: a hidden game (not in OFFERED) has no page to answer it on, so
// an invitation for one from a peer opens no match.
test("an invitation for a hidden game is not taken", () => {
  for (const kind of ["II", "IW"]) {
    assert.deepEqual(replay([row(0, kind, false)], load), []);
  }
  assert.equal(replay([row(0, "IT", false)], load).length, 1);
});

// Audit 2 L43 (owner, 16 Dec): Give up at any time, even on the opponent's
// turn or before an invitation is answered. A give-up that crosses the other
// station's move on the air still ends the match the same way on both sides.
const rowN = (seq, n, action, local) => ({ ...row(seq, action, local), body: wire(id, n, action) });

test("a station can give up on the opponent's turn", () => {
  // We invited (0), they accepted (1), we moved (2): their turn at 3.
  assert.equal(game([...series("IT", "A", "0"), row(3, "R", true)]).result, "resigned");
  // They give up on our turn.
  assert.equal(game([...series("IT", "A"), row(2, "R", false)]).result, "forfeit");
});

test("a give-up that crosses a move ends the match on both sides", () => {
  const start = series("IT", "A", "0");
  // Ours: our give-up (n 3) is stored before their move n 3 arrives.
  const ours = game([...start, rowN(3, 3, "R", true), rowN(4, 3, "4", false)]);
  assert.equal(ours.result, "resigned");
  // Theirs: their move n 3 first, then our give-up n 3.
  const theirs = game([...reverse(start), rowN(3, 3, "4", true), rowN(4, 3, "R", false)]);
  assert.equal(theirs.result, "forfeit");
});

test("an unanswered invitation can be withdrawn, even as it is accepted", () => {
  assert.equal(game([row(0, "IT", true), row(1, "R", true)]).result, "withdrawn");
  assert.equal(game([row(0, "IT", false), row(1, "R", false)]).result, "withdrawnByPeer");
  // Crossing an accept: ours (withdrawn, then their accept) and theirs (accepted, then our withdrawal).
  assert.equal(game([row(0, "IT", true), rowN(1, 1, "R", true), rowN(2, 1, "A", false)]).result, "withdrawn");
  assert.equal(game([row(0, "IT", false), rowN(1, 1, "A", true), rowN(2, 1, "R", false)]).result, "withdrawnByPeer");
});

test("a give-up from long before is not taken", () => {
  // n 1 is long past at move 4: a stray or replayed give-up does nothing.
  assert.equal(game([...series("IT", "A", "0", "4"), rowN(4, 1, "R", false)]).result, "");
});

import { FRAME } from "./frame.ts";
import { startNetwork, radioTurn, conditions, coord, type Network } from "./frequency.ts";
import { Chess } from "chess.js";
import type { ChatMessage } from "../bindings/ChatMessage";

export const titles = {
  T: "Tic-tac-toe",
  C: "Chess",
  B: "Battleships",
  F: "Four in a Row",
  I: "Island Survival",
  W: "Frequency Wars",
};
export type Kind = keyof typeof titles;
/** The games a station can start, and the ones the Games page lists. Island Survival and Frequency Wars
 *  stay in the rules but are hidden for now (owner, 12 Dec 2026): not offered, and their matches not listed. */
export const OFFERED: readonly Kind[] = ["T", "C", "B", "F"];
export type Row = Pick<ChatMessage, "body" | "peer" | "direction" | "seq" | "state" | "id">;
export type Match = {
  id: string;
  peer: string;
  kind: Kind;
  host: boolean;
  mine: boolean;
  next: number;
  last: Row;
  result: string;
  moves: string[];
  marks: string[];
  winning?: number[];
  island?: Island;
  network?: Network;
  chess?: Chess;
  fleet: number[];
  shots: [Map<number, string>, Map<number, string>];
  pending: number | null;
};

const shipLengths = [5, 4, 3, 3, 2];
// The original writer stores each straight ship consecutively from left or top.
export function validFleet(f: unknown): f is number[] {
  if (
    !Array.isArray(f) ||
    f.length !== 17 ||
    new Set(f).size !== 17 ||
    !f.every((i) => Number.isInteger(i) && i >= 0 && i < 100)
  )
    return false;
  let start = 0;
  for (const size of shipLengths) {
    const step = f[start + 1] - f[start];
    if ((step !== 1 && step !== 10) || (step === 1 && (f[start] % 10) + size > 10)) return false;
    for (let j = 1; j < size; j++) if (f[start + j] !== f[start] + step * j) return false;
    start += size;
  }
  return true;
}

export function randomFleet(): number[] {
  const cells = new Set<number>();
  for (const size of shipLengths) {
    for (;;) {
      const step = Math.random() < 0.5 ? 1 : 10;
      const start = Math.floor(Math.random() * 100);
      if (step === 1 && (start % 10) + size > 10) continue;
      const ship = Array.from({ length: size }, (_, i) => start + i * step);
      if (ship.some((i) => i >= 100 || cells.has(i))) continue;
      ship.forEach((i) => cells.add(i));
      break;
    }
  }
  return [...cells];
}

export const wire = (id: string, n: number, action: string) => `MCG1 ${id} ${n} ${action}`;
export const square = (i: number) => String.fromCharCode(65 + (i % 10)) + (1 + Math.floor(i / 10));
export const report = (g: Match) => (g.pending !== null && g.fleet.includes(g.pending) ? "H" : "M");
const lines = ["012", "345", "678", "036", "147", "258", "048", "246"];

// Apply one legal action. A rejected action never consumes a sequence number.
function play(g: Match, a: string) {
  if (g.result) return false;
  const won = g.mine ? "won" : "lost";
  if (g.next === 1) {
    if (a === "D") g.result = "declined";
    return a === "A" || a === "D";
  }
  if (a === "R") {
    g.result = g.mine ? "resigned" : "forfeit";
    return true;
  }
  if (g.network) {
    const s = g.network;
    if (!radioTurn(s, a)) return false;
    g.moves.push((g.mine === g.host ? "X" : "O") + " " + (a === "P" ? "+2" : a[0] + coord(Number(a.slice(1)))));
    if (s.turn === conditions.length * 2) {
      const lead = s.points[0] - s.points[1];
      g.result = lead === 0 ? "draw" : lead > 0 === g.host ? "won" : "lost";
    }
    return true;
  }
  if (g.island) return explore(g, g.island, a);
  if (g.kind === "F") {
    if (!/^[1-7]$/.test(a)) return false;
    const col = +a - 1;
    if (g.marks[col]) return false;
    let row = 5;
    while (g.marks[row * 7 + col]) row--;
    const mark = g.host === g.mine ? "X" : "O";
    g.marks[row * 7 + col] = mark;
    g.moves.push(mark + a);
    for (const [dx, dy] of [
      [1, 0],
      [0, 1],
      [1, 1],
      [1, -1],
    ]) {
      const run = [row * 7 + col];
      for (const sign of [-1, 1]) {
        let x = col + sign * dx,
          y = row + sign * dy;
        while (x >= 0 && x < 7 && y >= 0 && y < 6 && g.marks[y * 7 + x] === mark) {
          run.push(y * 7 + x);
          x += sign * dx;
          y += sign * dy;
        }
      }
      if (run.length >= 4) {
        g.winning = run;
        g.result = won;
        break;
      }
    }
    if (!g.result && g.marks.every(Boolean)) g.result = "draw";
  } else if (g.kind === "T") {
    if (!/^[0-8]$/.test(a) || g.marks[+a]) return false;
    const mark = g.host === g.mine ? "X" : "O";
    g.marks[+a] = mark;
    if (lines.some((line) => [...line].every((i) => g.marks[+i] === mark))) g.result = won;
    else if (g.marks.every(Boolean)) g.result = "draw";
    g.moves.push(mark + (+a + 1));
  } else if (g.chess) {
    if (!/^[a-h][1-8][a-h][1-8][qrbn]?$/.test(a)) return false;
    const move = g.chess.moves({ verbose: true }).find((m) => m.lan === a);
    if (!move) return false;
    g.chess.move(move);
    g.moves.push(move.san);
    if (g.chess.isCheckmate()) g.result = won;
    else if (g.chess.isDraw()) g.result = "draw";
  } else if (g.pending === null) {
    if (!/^F\d{2}$/.test(a)) return false;
    const cell = Number(a.slice(1));
    if (g.shots[g.mine ? 0 : 1].has(cell)) return false;
    g.pending = cell;
    g.moves.push((g.mine ? "→ " : "← ") + square(cell));
  } else {
    if ((a !== "H" && a !== "M") || (g.mine && g.fleet.length === 17 && a !== report(g))) return false;
    const shots = g.shots[g.mine ? 1 : 0];
    shots.set(g.pending, a);
    g.moves[g.moves.length - 1] += a === "H" ? " ×" : " •";
    if ([...shots.values()].filter((x) => x === "H").length === 17) g.result = g.mine ? "lost" : "won";
    g.pending = null;
    g.mine = !g.mine; // The defender fires next, after reporting.
  }
  return true;
}

const frame = FRAME;
export function isGameRow(row: Row) {
  return (
    row.body.length <= 34 &&
    frame.test(row.body) &&
    ((row.direction === "in" && row.state === "received") ||
      (row.direction === "out" &&
        ["queued", "submitting", "awaiting_receipt", "delivered", "failed", "uncertain"].includes(row.state)))
  );
}

// Apply each accepted turn once. Delivery receipts only replace the last row.
// Invalid rows and duplicates never enter the live index.
export class GameLog {
  private matches = new Map<string, Match>();
  private loadFleet: (peer: string, id: string) => number[];
  private invitable: readonly Kind[];
  /** `invitable`: the kinds a peer may invite to (OFFERED: a hidden game has no page to answer on). */
  constructor(loadFleet: (peer: string, id: string) => number[], invitable: readonly Kind[] = OFFERED) {
    this.loadFleet = loadFleet;
    this.invitable = invitable;
  }
  apply(row: Row) {
    if (!isGameRow(row)) return false;
    const m = frame.exec(row.body)!;
    const [, id, n, action] = m;
    const key = row.peer + ":" + id;
    const local = row.direction === "out";
    const g = this.matches.get(key);
    if (!g) {
      if (n !== "0" || !/^I[TCBFIW]$/.test(action)) return false;
      const kind = action[1] as Kind;
      if (!local && !this.invitable.includes(kind)) return false;
      this.matches.set(key, {
        id,
        peer: row.peer,
        kind,
        host: local,
        mine: !local,
        next: 1,
        last: row,
        result: "",
        moves: [],
        marks: Array(kind === "F" ? 42 : 9).fill(""),
        network: kind === "W" ? startNetwork() : undefined,
        island: kind === "I" ? newIsland() : undefined,

        pending: null,
        fleet: kind === "B" ? this.loadFleet(row.peer, id) : [],
        shots: [new Map(), new Map()],
      });
    } else if (
      g.last.seq === row.seq &&
      g.last.id === row.id &&
      g.last.direction === row.direction &&
      g.last.body === row.body
    ) {
      if (g.last.state === row.state) return false;
      this.matches.set(key, { ...g, last: row });
    } else if (row.seq > g.last.seq && action === "R" && !g.result && (+n === g.next || +n === g.next - 1)) {
      // Give up (owner, audit 2 L43): from either side at any time, also on
      // the opponent's turn. Its number is the next one or the one just
      // used, so a give-up that crossed a move on the air ends the match the
      // same way on both sides; the move it crossed is then refused.
      const withdrawn = g.next === 1 || (g.next === 2 && +n === 1);
      const result = withdrawn ? (local ? "withdrawn" : "withdrawnByPeer") : local ? "resigned" : "forfeit";
      this.matches.set(key, { ...g, result, next: g.next + 1, last: row });
    } else if (row.seq > g.last.seq && g.next === +n && local === g.mine && play(g, action)) {
      if (g.kind === "C" && action === "A") g.chess = new Chess();
      if (g.kind === "B" && action === "A" && local) g.fleet = this.loadFleet(row.peer, id);
      // Vue computed board views compare nested state by identity.
      if (g.network) g.network = { ...g.network };
      if (g.island) g.island = { ...g.island };
      this.matches.set(key, { ...g, mine: !g.mine, next: g.next + 1, last: row });
    } else return false;
    return true;
  }
  list() {
    return [...this.matches.values()].sort((a, b) => b.last.seq - a.last.seq);
  }
}
export function replay(
  rows: Row[],
  loadFleet: (peer: string, id: string) => number[],
  invitable: readonly Kind[] = OFFERED,
) {
  const log = new GameLog(loadFleet, invitable);
  for (const row of [...rows].sort((a, b) => a.seq - b.seq)) log.apply(row);
  return log.list();
}

function newIsland() {
  return {
    tiles: [...["~WMW~", "FWFWM", "M.C.F", "WMWFW", "~FWM~"].join("")],
    positions: [11, 13],
    wood: 0,
    metal: 0,
    food: 10,
    remaining: 20,
  };
}
export type Island = ReturnType<typeof newIsland>;
export function reachable(s: Island, player: number, to: number) {
  const from = s.positions[player];
  return (
    to >= 0 &&
    to < 25 &&
    s.tiles[to] !== "~" &&
    !s.positions.includes(to) &&
    Math.abs((to % 5) - (from % 5)) + Math.abs(Math.floor(to / 5) - Math.floor(from / 5)) === 1
  );
}
export function canBuild(s: Island, player: number) {
  return s.positions[player] === 12 && s.wood >= 5 && s.metal >= 3;
}
function explore(g: Match, s: Island, a: string) {
  const player = g.mine === g.host ? 0 : 1;
  if (a === "B" && canBuild(s, player)) {
    g.result = "rescued";
    g.moves.push("B");
  } else {
    if (!/^M[0-2][0-9]$/.test(a)) return false;
    const to = Number(a.slice(1));
    if (!reachable(s, player, to)) return false;
    const tile = s.tiles[to];
    s.positions[player] = to;
    if (tile === "F") s.food += 4;
    if (tile === "W") s.wood++;
    if (tile === "M") s.metal++;
    if (tile !== "C") s.tiles[to] = ".";
    g.moves.push((player === 0 ? "X" : "O") + String.fromCharCode(65 + (to % 5)) + (1 + Math.floor(to / 5)));
  }
  s.food--;
  s.remaining--;
  if (!g.result && !s.food) g.result = "hungry";
  if (!g.result && !s.remaining) g.result = "storm";
  return true;
}

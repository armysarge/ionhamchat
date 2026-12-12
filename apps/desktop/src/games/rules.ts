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

export function randomFleet(): number[] {
  const cells = new Set<number>();
  for (const size of [5, 4, 3, 3, 2]) {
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
    if ((a !== "H" && a !== "M") || (g.mine && a !== report(g))) return false;
    const shots = g.shots[g.mine ? 1 : 0];
    shots.set(g.pending, a);
    g.moves[g.moves.length - 1] += a === "H" ? " ×" : " •";
    if ([...shots.values()].filter((x) => x === "H").length === 17) g.result = g.mine ? "lost" : "won";
    g.pending = null;
    g.mine = !g.mine; // The defender fires next, after reporting.
  }
  return true;
}

export function replay(rows: Row[], loadFleet: (peer: string, id: string) => number[]) {
  const games = new Map<string, Match>();
  for (const row of [...rows].sort((a, b) => a.seq - b.seq)) {
    const m = /^MCG1 ([0-9a-f]{16}) (0|[1-9]\d{0,4}) ([a-zA-Z0-9]{1,5})$/.exec(row.body);
    if (!m || (row.direction === "in" && row.state !== "received")) continue;
    const [, id, n, action] = m;
    const key = row.peer + ":" + id;
    const local = row.direction === "out";
    const g = games.get(key);
    if (!g) {
      if (n !== "0" || !/^I[TCBFIW]$/.test(action)) continue;
      const kind = action[1] as Kind;
      games.set(key, {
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
        chess: kind === "C" ? new Chess() : undefined,
        pending: null,
        fleet: kind === "B" ? loadFleet(row.peer, id) : [],
        shots: [new Map(), new Map()],
      });
    } else if (g.next === +n && local === g.mine && play(g, action)) {
      g.mine = !g.mine;
      g.next++;
      g.last = row;
    }
  }
  return [...games.values()].sort((a, b) => b.last.seq - a.last.seq);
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

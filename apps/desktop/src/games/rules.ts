import { Chess } from "chess.js";
import type { ChatMessage } from "../bindings/ChatMessage";

export const titles = { T: "Tic-tac-toe", C: "Chess", B: "Battleships" };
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
  if (g.kind === "T") {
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
      if (n !== "0" || !/^I[TCB]$/.test(action)) continue;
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
        marks: Array(9).fill(""),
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

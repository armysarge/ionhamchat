// Nets in the window: how a net's texts read, where each station stands, and
// who is next. No Vue here: the rules are tested on their own
// (scripts/nets.test.mjs). The core decides what is sent.
import type { NetLine } from "./bindings/NetLine";
import type { NetStation } from "./bindings/NetStation";
import type { NetView } from "./bindings/NetView";

/** The longest name of a net (the core's MAX_NAME), and of a broadcast (MESSAGE_MAX). */
export const NET_NAME_MAX = 24;
export const NET_REPORT_MAX = 40;
/** What a notice says to the operator (notify.ts). */
export const NET_NOTICES = ["open", "turn", "next", "closed", "notSent"] as const;
/** Where a station on the list stands. */
export const NET_STANDS = ["new", "again", "left", "now", "done", "next", "silent", "waiting"] as const;
export type NetStand = (typeof NET_STANDS)[number];
/** What the net messages say, in words. */
export const NET_SAYS = ["open", "in", "traffic", "priority", "ok", "next", "nextThen", "out", "close"] as const;
export const NET_TRAFFIC = ["none", "traffic", "priority"] as const;

export const bytesOf = (s: string) => new TextEncoder().encode(s.trim()).length;

export function netStand(n: NetView, s: NetStation): NetStand {
  if (s.leftUtc) return "left";
  if (s.no === null) return "new";
  if (n.turn === s.call) return "now";
  if (!s.confirmed) return "again";
  if (s.spokeUtc) return "done";
  if (n.then === s.call) return "next";
  return s.calledUtc ? "silent" : "waiting";
}

/** Who gets the next turn: the one told so, then priority traffic, then by number (the core's `next_turn`). */
export function nextInLine(n: NetView): string | null {
  const q = n.stations.filter((s) => s.no !== null && !s.leftUtc && !s.calledUtc && !s.spokeUtc);
  const first = q.find((s) => s.call === n.then) ?? q.find((s) => s.traffic === "priority") ?? q[0];
  return first?.call ?? null;
}

/** How many wait to be confirmed. */
export const toConfirm = (n: NetView) => n.stations.filter((s) => !s.leftUtc && !s.confirmed).length;

/** What a line says: a key under nets.says with its values, or null for an ordinary text. */
export function netSays(line: Pick<NetLine, "text">): { key: (typeof NET_SAYS)[number]; params: Record<string, string> } | null {
  const w = line.text.trim().split(/\s+/);
  if (w[0]?.toUpperCase() !== "NET") return null;
  const rest = w.slice(2);
  switch (w[1]?.toUpperCase()) {
    case "OPEN":
      return { key: "open", params: {} };
    case "CLOSE":
      return rest.length ? null : { key: "close", params: {} };
    case "IN": {
      const mark = rest[1]?.toUpperCase();
      if (!rest[0] || rest.length > 2 || (mark && mark !== "TFC" && mark !== "PRI")) return null;
      return { key: mark === "TFC" ? "traffic" : mark === "PRI" ? "priority" : "in", params: {} };
    }
    case "OUT":
      return rest.length === 1 ? { key: "out", params: {} } : null;
    case "OK": {
      const from = Number(rest[0]);
      if (!Number.isInteger(from) || rest.length < 2) return null;
      return { key: "ok", params: { list: rest.slice(1).map((c, i) => `${from + i} ${c.toUpperCase()}`).join(", ") } };
    }
    case "NEXT":
      if (!Number.isInteger(Number(rest[0])) || rest.length < 2 || rest.length > 3) return null;
      return rest[2]
        ? { key: "nextThen", params: { call: rest[1]!.toUpperCase(), then: rest[2].toUpperCase() } }
        : { key: "next", params: { call: rest[1]!.toUpperCase() } };
    default:
      return null;
  }
}

/** The line about a net over the other pages: what it asks of the operator, or null for nothing. */
export type NetAsk = "checkIn" | "turn" | "next" | "confirm" | "running";
export function netAsk(n: NetView | null, me: string): NetAsk | null {
  if (!n || n.closedUtc) return null;
  if (n.mine) return toConfirm(n) ? "confirm" : "running";
  if (n.me === "no") return "checkIn";
  if (n.me !== "in") return null;
  if (n.turn === me) return "turn";
  return n.then === me ? "next" : null;
}

export const hm = (iso: string) => iso.slice(11, 16);

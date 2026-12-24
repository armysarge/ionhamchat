// Relay (relay/1) in the window: which words and buttons a carried message and
// a message sent through a relay get. No Vue here: the rules are tested on
// their own (scripts/relay.test.mjs).
import type { ChatMessage } from "./bindings/ChatMessage";
import type { RelayItem } from "./bindings/RelayItem";

/** The longest text a relay carries (mch-protocol relay.rs MAX_TEXT). */
export const RELAY_MAX_BYTES = 1000;
/** The lifetimes offered; the core takes 1 to 72 hours. */
export const RELAY_HOURS = [1, 6, 12, 24, 48, 72] as const;
export const RELAY_WHO = ["favourites", "trusted", "anyone"] as const;
/** The core holds at most this many (session/relay.rs MAX_HELD). */
export const RELAY_HELD_MAX = 50;
/** Every state a carried message can be in (check-i18n reads this list). */
export const RELAY_STATES = ["review", "waiting", "handed", "delivered", "refused", "expired"] as const;
/** What a relay can answer, and why a message ended (relay.detail.*). */
export const RELAY_DETAILS = [
  "notRelaying", "notAllowed", "full", "expired", "badRoute", "review", "accepted", "encrypted", "refused",
  "cancelled", "noReceipt", "badReceipt", "differed", "operator",
] as const;

/** Held here for others and not yet passed on: what the page lists first. */
export const isHeld = (i: RelayItem) => i.state === "review" || i.state === "waiting";
/** The operator still has to say yes or no. */
export const toDecide = (items: RelayItem[]) => items.filter((i) => i.state === "review").length;

/** What is held first (what needs a decision before the rest), then the past, newest first. */
export function relayOrder(items: RelayItem[]): RelayItem[] {
  const rank = (i: RelayItem) => (i.state === "review" ? 0 : i.state === "waiting" ? 1 : 2);
  return [...items].sort((a, b) => rank(a) - rank(b) || b.receivedUtc.localeCompare(a.receivedUtc));
}

/** Why "Send via a relay" is not on offer for `peer`, as a key, or null. */
export function relayBlock(peer: string, linked: string | null, encryptionOn: boolean): string | null {
  if (!peer) return "relay.send.noPeer";
  if (linked === peer) return "relay.refused.linked";
  return encryptionOn ? "relay.refused.encrypted" : null;
}

/** A direct copy is on its way, so the relay's marks do not apply for now. */
const DIRECT = ["queued", "submitting", "awaiting_receipt"];

/** The key of the "through X" line under a message, or null. */
export function relayLine(m: ChatMessage): string | null {
  if (!m.relay?.via || DIRECT.includes(m.state)) return null;
  if (m.direction === "in") return "relay.line.received";
  if (m.state === "relay_waiting") return "relay.line.waiting";
  return m.state === "with_relay" ? "relay.line.with" : "relay.line.sent";
}

/** The key of what the relay said about it, or null: the plain "it has it"
 *  is what the state already says. */
export function relayDetail(m: ChatMessage): string | null {
  const d = m.relay?.detail;
  if (!d || d === "accepted" || DIRECT.includes(m.state)) return null;
  return (RELAY_DETAILS as readonly string[]).includes(d) ? `relay.detail.${d}` : null;
}

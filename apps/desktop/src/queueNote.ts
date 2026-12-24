// What a chat says about messages written while its station is not on the
// link: they are queued until it is. No Vue here: QueueNotice.vue shows it
// and the rules are tested on their own.
import type { AutoConnectStation } from "./bindings/AutoConnectStation";
import type { ChatMessage } from "./bindings/ChatMessage";

export type QueueNote =
  /** No link with this station: what is sent now waits. */
  | "waiting"
  /** The link is being set up: what is sent now goes once it is up. */
  | "connecting";

/** What to say in `open`'s chat, or null while messages go straight out. */
export function queueNote(open: string, modemState: string, sessionPeer: string | null, linkPeer: string | null): QueueNote | null {
  if (!open) return null;
  // A link that is ending takes nothing more.
  if (modemState === "draining") return "waiting";
  if (sessionPeer === open) return null;
  return linkPeer === open ? "connecting" : "waiting";
}

/** The messages in this chat that no link has taken yet. */
export function queuedCount(messages: ChatMessage[]): number {
  return messages.filter((m) => m.direction === "out" && m.state === "queued").length;
}

/** Whether `peer` is called when it is next heard, or was in vain. */
export function autoState(stations: AutoConnectStation[] | undefined, peer: string): "off" | "on" | "gaveUp" {
  const s = stations?.find((x) => x.peer === peer);
  return !s ? "off" : s.gaveUp ? "gaveUp" : "on";
}

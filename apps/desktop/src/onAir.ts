// What is being transmitted to everyone right now (a CQ, a beacon, a
// broadcast message or a QSY), from the core's broadcast outcomes. The core
// sends one at a time; while one is on air the UI says so in one place and
// disables the other sends (owner, 30 Nov), instead of showing the core's
// refusal next to every button.
import type { BroadcastKind } from "./bindings/BroadcastKind";
import type { BroadcastOutcome } from "./bindings/BroadcastOutcome";

/** The core's refusal while a broadcast is in flight (service.rs). */
const BUSY = "a broadcast is still being sent";

export function isBusyRefusal(text: string): boolean {
  return text.includes(BUSY);
}

/** What is on air after `kind`'s `outcome`: a send the modem took is on air
 *  until its own outcome arrives; a refusal changes nothing. */
export function nextOnAir(current: BroadcastKind | null, kind: BroadcastKind, outcome: BroadcastOutcome): BroadcastKind | null {
  switch (outcome.type) {
    case "submitted":
      return kind;
    case "refused":
      return current;
    default:
      return current === kind ? null : current;
  }
}

/** What the core says of the radio and the modem, as far as `keyed` needs it. */
export interface KeyedFrom {
  /** The modem says its PTT is on. The core takes it back when the modem is lost. */
  modemKeyed: boolean;
  tuning: boolean;
  /** The radio's own PTT, and whether it has stopped following the modem. */
  rigOn: boolean;
  rigStuck: boolean;
}

/** The radio is transmitting now. Not from a send to its outcome, as the notice
 *  is: only while something is keyed. The radio's own reading comes late, so it
 *  counts only once the core has found that it stayed keyed by itself. */
export function keyed(s: KeyedFrom): boolean {
  return s.modemKeyed || s.tuning || (s.rigOn && s.rigStuck);
}

// What Mercury 1.9.27 cannot do from a callsign (tcp_interfaces.c,
// callsign_encodable): a CALL carries only A-Z, 0-9 and "-", at most 14
// characters, and a CQ the same at most 15. Any callsign answers calls (an
// ACCEPT carries only checksums). The app explains a refusal when it comes
// (app/modem.rs cannot_call); this warns while the callsign is typed.

export type CallsignLimit = "profile.callsignNoCallOrCq" | "profile.callsignNoCall";

/** The warning for a callsign Mercury cannot place calls from, or null.
 * Anything not a callsign at all is left to the form's own check. */
export function callsignLimit(typed: string): CallsignLimit | null {
  const c = typed.trim().toUpperCase();
  if (!/^[A-Z0-9/-]{1,15}$/.test(c)) return null;
  if (c.includes("/")) return "profile.callsignNoCallOrCq";
  return c.length > 14 ? "profile.callsignNoCall" : null;
}

/** Whether the core takes `typed` as a station's callsign (Callsign::parse):
 *  1 to 15 of A-Z, 0-9, "/" and "-", with a letter or digit, no spaces inside. */
export function isCallsign(typed: string): boolean {
  const c = typed.trim().toUpperCase();
  return /^[A-Z0-9/-]{1,15}$/.test(c) && /[A-Z0-9]/.test(c);
}

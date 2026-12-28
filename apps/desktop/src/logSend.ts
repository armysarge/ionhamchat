// Finished contacts and the logging programs they go to (Settings → Logging):
// what the Logbook says of each contact. "Sent" means that it left: the
// programs do not answer. Pure: unit-tested by scripts/logSend.test.mjs.
import type { LogFormat } from "./bindings/LogFormat";
import type { LogSent } from "./bindings/LogSent";
import type { LogTarget } from "./bindings/LogTarget";

type Contact = { state: string; logSent: readonly LogSent[] };

/** The port the programs of each kind usually listen on. */
export const USUAL_PORT: Record<LogFormat, number> = { adif: 2333, wsjtx: 2237 };

export type SendState = "sent" | "failed" | "noBand" | "notSent";

/** What came of a contact at the places that are on; "" for a draft, or with no place on. */
export function sendState(q: Contact, targets: readonly LogTarget[]): SendState | "" {
  const on = targets.filter((x) => x.on);
  if (q.state !== "final" || !on.length) return "";
  const results = on.map((x) => q.logSent.find((s) => s.target === x.id));
  if (results.some((r) => r?.failure === "noBand")) return "noBand";
  if (results.some((r) => r?.failure)) return "failed";
  return results.every((r) => r) ? "sent" : "notSent";
}

/** How many contacts "Send all not sent" would send. One with no band has to get one first. */
export const unsent = (qsos: readonly Contact[], targets: readonly LogTarget[]): number =>
  qsos.filter((q) => ["failed", "notSent"].includes(sendState(q, targets))).length;

/** A place in a few words: the address, or the file's name. */
export function placeName(target: LogTarget): string {
  const p = target.place;
  return p.kind === "file" ? (p.path.split(/[/\\]/).pop() ?? p.path) : `${p.host}:${p.port}`;
}

/** The record to keep of two: a command's answer can come after the event that says what became of
 *  the contact, and results are only ever added. An older station (remote access) sends none. */
export const newerRecord = <Q extends Contact>(had: Q | undefined, got: Q): Q =>
  had && had.state === "final" && (had.logSent?.length ?? 0) > (got.logSent?.length ?? 0) ? { ...got, logSent: had.logSent } : got;

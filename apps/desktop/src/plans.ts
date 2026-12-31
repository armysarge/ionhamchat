// Planned contacts (plan/1) in the window: what goes in which list, the times
// in UTC and here, and what the form fills in. No Vue here: the rules are
// tested on their own (scripts/plans.test.mjs).
import type { ModemTarget } from "./bindings/ModemTarget";
import type { PlanView } from "./bindings/PlanView";

/** The longest note (mch-protocol plan.rs MAX_NOTE). */
export const PLAN_NOTE_MAX = 64;
/** How far ahead a contact can be planned (the core's MAX_AHEAD). */
export const PLAN_MAX_DAYS = 366;
/** Every state a plan can be in (check-i18n reads these lists). */
export const PLAN_STATES = [
  "proposed", "offered", "agreed", "own", "declined", "cancelled", "replaced", "expired", "done", "missed",
] as const;
/** What a notice of a planned net says. */
export const NET_PLAN_NOTICES = ["offered", "soon", "start", "missed", "notMoved"] as const;
export const PLAN_REPEATS = ["never", "daily", "weekly"] as const;
/** What a notice says to the operator (notify.ts); "moved" is only a line in the activity log. */
export const PLAN_NOTICES = [
  "offered", "accepted", "declined", "full", "cancelled", "unsupported", "expired", "soon", "start", "missed", "notMoved",
] as const;
/** The modes a proposal can carry; "" leaves the mode alone. */
export const PLAN_MODES = ["", "USB", "LSB", "PKTUSB", "PKTLSB", "FM", "PKTFM"] as const;
export const PLAN_MODEMS = ["mercury", "varaHf", "xara", "data2g", "aether"] as const;
export const planModemNames: Record<string, string> = {
  mercury: "Mercury", varaHf: "VARA HF", xara: "XARA HF", data2g: "Data2G", aether: "Aether HF",
};

/** The name plans give a modem; "" for the simulator, which is all of them. */
export function planModem(m: Pick<ModemTarget, "kind"> | null | undefined): string {
  if (!m || m.kind === "simulator") return "";
  return m.kind === "builtIn" || m.kind === "existing" ? "mercury" : m.kind;
}

const OPEN = ["proposed", "offered", "agreed", "own"];
export const planOpen = (p: PlanView) => OPEN.includes(p.state);

/** The page's lists: what needs an answer, what will take place, what waits for them, and the past. */
export function planGroups(items: PlanView[]) {
  const soonest = (a: PlanView, b: PlanView) => a.startUtc.localeCompare(b.startUtc);
  const of = (...states: string[]) => items.filter((p) => states.includes(p.state)).sort(soonest);
  return {
    offers: of("offered"),
    coming: of("agreed", "own"),
    waiting: of("proposed"),
    past: items.filter((p) => !planOpen(p)).sort((a, b) => soonest(b, a)),
  };
}

/** The proposals that wait for this operator's yes or no: the rail's counter. */
export const plansToAnswer = (items: PlanView[]) => items.filter((p) => p.state === "offered").length;

/** What is shown on every page: what takes place now, then what passed while the app was closed. */
export function planStrip(items: PlanView[]): PlanView[] {
  const { coming } = planGroups(items);
  const passed = items.filter((p) => p.missedUtc && !p.active).sort((a, b) => a.startUtc.localeCompare(b.startUtc));
  return [...coming.filter((p) => p.active), ...passed];
}

/** Why the state is what it is, as a key, or null when the state says it all. */
export function planDetail(p: PlanView): string | null {
  if (p.detail === "unsupported") return "plans.detail.unsupported";
  if (p.detail === "full") return "plans.detail.full";
  if (p.untold) return p.state === "proposed" ? "plans.detail.notSent" : "plans.detail.untold";
  if (p.state === "cancelled" || p.state === "declined") return p.detail === "them" ? "plans.detail.them" : p.detail === "me" ? "plans.detail.me" : null;
  return null;
}

const two = (n: number) => String(n).padStart(2, "0");

/** The form's date and time boxes, both in UTC. */
export function utcFields(at: Date): { date: string; time: string } {
  const iso = at.toISOString();
  return { date: iso.slice(0, 10), time: iso.slice(11, 16) };
}

/** The boxes as an ISO time, or null while they are not filled in. */
export function utcOf(date: string, time: string): string | null {
  if (!/^\d{4}-\d\d-\d\d$/.test(date) || !/^\d\d:\d\d$/.test(time)) return null;
  const iso = `${date}T${time}:00.000Z`;
  const at = new Date(iso);
  // 31 February becomes March when read; it is no date.
  return !Number.isNaN(at.getTime()) && at.toISOString() === iso ? iso : null;
}

/** The next full hour that is at least half an hour away. */
export function firstGuess(now: number): Date {
  const HOUR = 3_600_000;
  return new Date(Math.ceil((now + HOUR / 2) / HOUR) * HOUR);
}

export type TimeProblem = "missing" | "passed" | "tooFar";
export function timeProblem(iso: string | null, now: number): TimeProblem | null {
  if (!iso) return "missing";
  const at = Date.parse(iso);
  if (at <= now) return "passed";
  return at > now + PLAN_MAX_DAYS * 86_400_000 ? "tooFar" : null;
}

const day = (at: Date, locale: string, timeZone?: string) =>
  new Intl.DateTimeFormat(locale, { weekday: "short", day: "numeric", month: "short", timeZone }).format(at);

/** "Tue, 29 Dec" and "19:00", in UTC. */
export function planUtc(iso: string, locale: string): { day: string; time: string } {
  const at = new Date(iso);
  return { day: day(at, locale, "UTC"), time: `${two(at.getUTCHours())}:${two(at.getUTCMinutes())}` };
}

/** The same time on this computer's clock; the day only when it is another one. */
export function planLocal(iso: string, locale: string): string {
  const at = new Date(iso);
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  const here = day(at, locale);
  return here === day(at, locale, "UTC") ? time : `${here} ${time}`;
}

export const noteBytes = (s: string) => new TextEncoder().encode(s.trim()).length;

// The UI's only route to the core (docs/02 §2–§3): typed commands through
// `app_call`, events on `mc://event`, and `events_since` to fill gaps.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ActivityEntry } from "./bindings/ActivityEntry";
import type { AppCommand } from "./bindings/AppCommand";
import type { AppEvent } from "./bindings/AppEvent";
import type { BroadcastKind } from "./bindings/BroadcastKind";
import type { HeardBroadcast } from "./bindings/HeardBroadcast";
import type { SignatureCheck } from "./bindings/SignatureCheck";
import type { BroadcastOutcome } from "./bindings/BroadcastOutcome";
import type { HeardStation } from "./bindings/HeardStation";
import type { Qso } from "./bindings/Qso";
import type { AppError } from "./bindings/AppError";
import type { AppSnapshot } from "./bindings/AppSnapshot";
import type { ChatMessage } from "./bindings/ChatMessage";
import type { CommandOk } from "./bindings/CommandOk";
import type { EventEnvelope } from "./bindings/EventEnvelope";
import type { Since } from "./bindings/Since";
import type { TransferView } from "./bindings/TransferView";
import { t, te } from "./i18n";

export const EVENT_CHANNEL = "mc://event";

/** While the window shows another station (viewerState.ts): why this device may
 *  not do a command there, as an i18n key, and what to do when no answer came. */
export const elsewhere = { refuses: (_command: string): string => "", unknown: () => {} };

/** Run one command. Rejects with an `AppError`. */
export async function call(cmd: AppCommand): Promise<CommandOk> {
  const reason = elsewhere.refuses(cmd.type);
  if (reason) throw { code: "refused", key: "errors.refused", reason, message: reason } satisfies AppError;
  try {
    return await invoke<CommandOk>("app_call", { cmd });
  } catch (e) {
    // It may or may not have been done: the station's own state says which.
    if ((e as AppError | null)?.code === "refused" && (e as { reason?: string }).reason === "remote.unknown") elsewhere.unknown();
    throw e;
  }
}

export function eventsSince(seq: number): Promise<Since> {
  return invoke<Since>("events_since", { seq });
}

export function onEvent(handler: (env: EventEnvelope) => void): Promise<UnlistenFn> {
  return listen<EventEnvelope>(EVENT_CHANNEL, (e) => handler(e.payload));
}

export async function snapshot(): Promise<AppSnapshot> {
  const r = await call({ type: "snapshot" });
  if (r.type !== "snapshot") throw new Error(`expected a snapshot, got ${r.type}`);
  const { type: _type, ...snap } = r;
  return snap;
}

/**
 * Operator-readable text for anything a command rejects with: the translation
 * of the error's stable `key` when the UI has one, else the core's English
 * message. Field errors (validation) carry the core's English text only.
 */
export function describeError(e: unknown): string {
  if (e && typeof e === "object" && "code" in e) {
    const err = e as AppError;
    if (err.code === "validation" && err.errors.length) return err.errors.map((f) => `${f.field}: ${f.message}`).join("; ");
    // Encryption, chat-extras, planned-contact, net, relay, update and remote refusals have words of their own; the others show the core's.
    if (err.code === "refused" && /^(encryption|extras|updates|plans|nets|psk|logging|gps|relay|remote|viewer)\./.test(err.reason) && te(err.reason)) return t(err.reason);
    if (te(err.key)) {
      return err.code === "notFound" ? t(err.key, { id: err.id }) : t(err.key, { message: "message" in err ? err.message : "" });
    }
    return "message" in err ? err.message : String(err.code);
  }
  return String(e);
}

/** The core refused what was typed in this field. */
export const wrongField = (e: unknown, field: string): boolean => {
  const err = e as AppError | null;
  return !!err && typeof err === "object" && err.code === "validation" && err.errors.some((f) => f.field === field);
};

export interface View {
  snapshot: AppSnapshot;
  lastFault: string | null;
  /** The last call that did not lead to a session, as "PEER: reason". */
  callFailed: string | null;
}

export interface MirrorHooks {
  /** A message was queued, changed state, or arrived. */
  message?: (m: ChatMessage) => void;
  /** A heard-list row, new or changed (heard again, its SNR completed, starred). */
  heard?: (station: HeardStation) => void;
  /** A general broadcast heard, or its S/N, which follows a moment later. */
  broadcastHeard?: (broadcast: HeardBroadcast) => void;
  broadcastSigned?: (id: number, signature: SignatureCheck) => void;
  /** Heard stations and broadcasts from before this time were removed. */
  heardPurged?: (beforeUtc: string) => void;
  /** A line for the activity log. */
  activity?: (entry: ActivityEntry) => void;
  /** What became of a CQ or a beacon. */
  broadcast?: (kind: BroadcastKind, outcome: BroadcastOutcome) => void;
  /** A QSO record was created, edited or finalised. */
  qso?: (qso: Qso) => void;
  /** A file transfer changed state or made progress (M4). */
  transfer?: (t: TransferView) => void;
  /** The messages carried for others changed: read them again. */
  relayChanged?: () => void;
  /** A planned contact changed: read them again. */
  plansChanged?: () => void;
  /** The net on the screen or the past ones changed: read them again. */
  netsChanged?: () => void;
  /** Every event, after it is applied (desktop notifications). */
  event?: (event: AppEvent) => void;
  /** The local copy was rebuilt from a snapshot: message events may be missing. */
  resynced?: () => void;
}

/**
 * A local copy of the core's state, kept current from the event stream.
 * Events are applied one at a time in order. A gap in `seq` is filled from
 * `events_since`; a new generation or `snapshotNeeded` means a fresh snapshot.
 */
export class Mirror {
  private view: View | null = null;
  private queue: Promise<void> = Promise.resolve();
  private unlisten: UnlistenFn | null = null;

  constructor(
    private readonly changed: (v: View) => void,
    private readonly hooks: MirrorHooks = {},
  ) {}

  async start(): Promise<void> {
    // Listen first, then snapshot: anything the snapshot already holds is skipped by seq.
    this.unlisten = await onEvent((env) => this.enqueue(() => this.receive(env)));
    await this.enqueue(() => this.resync());
  }

  /** The core has stored a new interface language: show it (no event announces it). */
  setUiLanguage(language: string): void {
    if (!this.view) return;
    this.view.snapshot.uiLanguage = language;
    this.publish();
  }

  /** A setting the core keeps without announcing it by an event: show it in
   *  the local copy, so the next event does not put the old value back. */
  patch(change: Partial<AppSnapshot>): void {
    if (!this.view) return;
    Object.assign(this.view.snapshot, change);
    this.publish();
  }

  /** The operator closed the "call failed" notice: gone from the local copy
   *  too, so the next event does not bring it back. */
  dismissCallFailed(): void {
    if (!this.view) return;
    this.view.callFailed = null;
    this.publish();
  }

  stop(): void {
    this.unlisten?.();
    this.unlisten = null;
  }

  /** Replace the local copy with a fresh snapshot. */
  resync(): Promise<void> {
    return snapshot().then((s) => {
      this.view = { snapshot: s, lastFault: this.view?.lastFault ?? null, callFailed: this.view?.callFailed ?? null };
      this.publish();
      this.hooks.resynced?.();
    });
  }

  private enqueue(step: () => Promise<void>): Promise<void> {
    this.queue = this.queue.then(step).catch((e) => console.error("event mirror:", describeError(e)));
    return this.queue;
  }

  private publish(): void {
    if (this.view) this.changed({ ...this.view, snapshot: { ...this.view.snapshot } });
  }

  private async receive(env: EventEnvelope): Promise<void> {
    const v = this.view;
    if (!v || env.seq <= v.snapshot.seq) return; // not started yet, or already held
    if (env.generation !== v.snapshot.generation) return this.resync();
    let batch = [env];
    if (env.seq !== v.snapshot.seq + 1) {
      const since = await eventsSince(v.snapshot.seq);
      if (since.type === "snapshotNeeded" || since.events.some((e) => e.generation !== v.snapshot.generation)) {
        return this.resync();
      }
      batch = since.events;
    }
    for (const e of batch) {
      if (e.seq > this.view!.snapshot.seq) await this.apply(e);
    }
    this.publish();
  }

  /** A hook that throws is logged, not let stop the copy: the event is still
   *  applied and its seq taken, or every later event would replay it (audit 2 L21). */
  private safely(hook: () => void): void {
    try {
      hook();
    } catch (e) {
      console.error("event hook:", describeError(e));
    }
  }

  private async apply(env: EventEnvelope): Promise<void> {
    const v = this.view!;
    const ev = env.event;
    this.safely(() => this.hooks.event?.(ev));
    switch (ev.type) {
      case "modemState":
        v.snapshot.modem = ev.state;
        v.snapshot.modemDetail = ev.detail;
        // A new call is going out: what became of the last one is old news.
        if (ev.state.type === "calling") v.callFailed = null;
        break;
      case "builtIn":
        v.snapshot.builtinDetail = ev.detail;
        break;
      case "activeProfileChanged":
        v.snapshot.activeProfileId = ev.id;
        v.callFailed = null;
        break;
      case "receiveOnly":
        v.snapshot.receiveOnly = ev.on;
        v.snapshot.receiveOnlyPending = ev.pending;
        break;
      case "fault":
        v.lastFault = ev.message;
        break;
      case "session":
        v.snapshot.session = ev.session;
        if (ev.session) v.callFailed = null;
        break;
      case "callFailed":
        v.callFailed = `${ev.peer}: ${ev.reason}`;
        break;
      case "messageChanged":
        this.safely(() => this.hooks.message?.(ev.message));
        break;
      case "beacon":
        v.snapshot.beacon = ev.status;
        break;
      case "txWait":
        v.snapshot.txWait = ev.wait;
        break;
      case "busyTuning":
        v.snapshot.busyTuning = ev.view;
        break;
      case "ignoreBusy":
        v.snapshot.ignoreBusyUntilUtc = ev.untilUtc;
        break;
      case "broadcastGaps":
        v.snapshot.broadcastGaps = ev.gaps;
        break;
      case "stationId":
        v.snapshot.stationId = ev.view;
        break;
      case "gps":
        v.snapshot.gps = ev.gps;
        break;
      case "telemetry":
        v.snapshot.telemetry = ev.telemetry;
        break;
      case "rig":
        v.snapshot.rig = ev.rig;
        break;
      case "tune":
        v.snapshot.tune = ev.tune;
        break;
      case "scheduleNext":
        v.snapshot.scheduleNext = ev.next;
        break;
      case "qsy":
        v.snapshot.qsy = ev.qsy;
        break;
      case "autoConnect":
        v.snapshot.autoConnect = ev.stations;
        break;
      case "away":
        v.snapshot.away = ev.away;
        break;
      case "qso":
        // The card follows the latest session's record; an edit of an older one (Logbook) leaves it.
        if (!v.snapshot.currentQso || v.snapshot.currentQso.id === ev.qso.id || ev.qso.startUtc >= v.snapshot.currentQso.startUtc) {
          v.snapshot.currentQso = ev.qso;
        }
        this.safely(() => this.hooks.qso?.(ev.qso));
        break;
      case "heard":
      case "heardUpdated":
        this.safely(() => this.hooks.heard?.(ev.station));
        break;
      case "broadcastSigned":
        this.safely(() => this.hooks.broadcastSigned?.(ev.id, ev.signature));
        break;
      case "broadcastHeard":
        this.safely(() => this.hooks.broadcastHeard?.(ev.broadcast));
        break;
      case "heardPurged":
        this.safely(() => this.hooks.heardPurged?.(ev.beforeUtc));
        break;
      case "activity":
        this.safely(() => this.hooks.activity?.(ev.entry));
        break;
      case "broadcast":
        this.safely(() => this.hooks.broadcast?.(ev.kind, ev.outcome));
        break;
      case "transfer":
        this.safely(() => this.hooks.transfer?.(ev.transfer));
        break;
      case "plansChanged":
        this.safely(() => this.hooks.plansChanged?.());
        break;
      case "netsChanged":
        this.safely(() => this.hooks.netsChanged?.());
        break;
      case "relayChanged":
        this.safely(() => this.hooks.relayChanged?.());
        break;
      case "profilesChanged": {
        const fresh = await snapshot();
        v.snapshot = fresh;
        // Newer than this event: it took later events with it, whose hooks
        // never ran (history, transfers, the logbook): reload those too.
        if (fresh.seq > env.seq) {
          this.publish();
          this.hooks.resynced?.();
        }
        return; // the snapshot is at least as new as this event
      }
    }
    v.snapshot.seq = env.seq;
  }
}

// Another station on this screen, in the window: read from the shell at start
// and kept up to date by its `viewer-status` event. Changing the station loads
// the page anew, so nothing of the one before is left on the screen.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, ref, watch, type Directive } from "vue";
import { describeError, elsewhere } from "./api";
import { APP_START } from "./heardRun";
import { t } from "./i18n";
import type { RemoteDevice, RemoteRole } from "./remote";
import { refusalOf, stationOnScreen, type ViewerStatus } from "./viewer";

export const viewer = ref<ViewerStatus | null>(null);
/** The other station on the screen, or null: this computer's own. */
export const otherStation = computed(() => stationOnScreen(viewer.value));
export const linkUp = computed(() => viewer.value?.link?.state === "up");

/** Since when this run lists what was heard: the start of this app, or of the one at the station on the screen. */
export const runStart = ref(APP_START);

/** What the station last let this device do; null before its first connection. */
let rights: { role: RemoteRole; commands: string[] } | null = null;

/** Why this device may not do `command` at the station on the screen, in words, or "". */
export function why(command: string): string {
  const key = whyKey(command);
  return key ? t(key) : "";
}
export const whyKey = (command: string) => (viewer.value?.current && rights ? refusalOf(command, rights.role, rights.commands) : "");
elsewhere.refuses = whyKey;
export const can = (command: string): boolean => !whyKey(command);

/** `v-needs="'sendCq'"`: off, with the reason as its hint, while this device
 *  may not do that at the station. A new level loads the page anew. On
 *  anything but a control, everything inside is out of reach. */
export const vNeeds: Directive<HTMLElement, string> = { mounted: hold, updated: (el, b) => hold(el, b) };
function hold(el: HTMLElement, { value }: { value: string }) {
  const reason = why(value);
  if (!reason) return;
  const controls = "button, input, select, textarea";
  const own = el.matches(controls) ? el : el.classList.contains("switch") ? el.querySelector(controls) : null;
  if (own) (own as HTMLButtonElement).disabled = true;
  else el.inert = true;
  el.classList.add("not-allowed");
  el.title = reason;
}

let started = false;
/** `again`: connected once more, with the same level. */
export async function startViewer(again: () => void) {
  if (started) return;
  started = true;
  elsewhere.unknown = again;
  let told = false;
  let serial = 0;
  const take = (now: ViewerStatus | null) => {
    if (now?.link?.state === "up") {
      const { role, commands } = now.link;
      const changed = rights && (rights.role !== role || rights.commands.join() !== commands.join());
      const back = rights && now.link.serial !== serial;
      rights = { role, commands };
      serial = now.link.serial;
      runStart.value = Date.parse(now.link.startedUtc) || APP_START;
      if (changed) return location.reload();
      if (back) queueMicrotask(again);
    }
    viewer.value = now;
  };
  await listen<ViewerStatus>("viewer-status", (e) => {
    told = true;
    take(e.payload);
  });
  try {
    const now = await invoke<ViewerStatus | null>("viewer_status");
    // An event that came meanwhile is newer.
    if (!told) take(now);
  } catch {
    // Start-up failed: this window shows only that.
  }
}

/** Until the window has a station to show: at once, or when the other one answers. */
export function stationReady(): Promise<void> {
  return new Promise((done) => {
    if (!viewer.value?.current || linkUp.value) return done();
    const stop = watch(linkUp, (up) => {
      if (!up) return;
      stop();
      done();
    });
  });
}

async function ask(command: string, args?: Record<string, unknown>): Promise<string> {
  try {
    await invoke(command, args);
    return "";
  } catch (e) {
    return describeError(e);
  }
}

/** Show another station, or this computer's own (null). */
export async function showStation(id: string | null): Promise<string> {
  // What is still being typed goes to the station it was typed for.
  const { flushDrafts } = await import("./store");
  flushDrafts();
  const refused = await ask("viewer_show", { id });
  if (!refused) location.reload();
  return refused;
}
/** Try the station on the screen again now. */
export const tryAgain = () => ask("viewer_show", { id: viewer.value?.current ?? null });
export const pairWith = async (code: string, name: string): Promise<{ id: string } | { error: string }> => {
  try {
    return { id: await invoke<string>("viewer_pair", { code, name }) };
  } catch (e) {
    return { error: describeError(e) };
  }
};
export const stopPairingWith = () => ask("viewer_pair_stop");
export const forgetStationOf = (id: string) => ask("viewer_forget", { id });
export const setStationAddress = (id: string, address: string) => ask("viewer_address", { id, address });
export const saveReceived = (id: string, path: string) => ask("viewer_save_received", { id, path });
export const stationDevices = () => invoke<RemoteDevice[]>("viewer_devices");
export const removeStationDevice = (id: string) => ask("viewer_remove_device", { id });

// Another station on this screen: what the shell says about it
// (src-tauri/src/viewer.rs), and what this device may do there. No Vue here.
import type { RemoteRole } from "./remote";

export type ViewerTrouble =
  | "unreachable" | "lost" | "notAccepted" | "updateStation" | "updateDevice" | "full" | "replaced"
  | "notACode" | "badCode" | "declined" | "ownStation" | "cancelled" | "other";
export const VIEWER_TROUBLES: readonly ViewerTrouble[] = [
  "unreachable", "lost", "notAccepted", "updateStation", "updateDevice", "full", "replaced",
  "notACode", "badCode", "declined", "ownStation", "cancelled", "other",
];

export interface KnownStation { id: string; name: string; hosts: string[]; port: number; role: RemoteRole }
export type ViewerLink =
  | { state: "connecting" }
  | { state: "up"; role: RemoteRole; app: string; commands: string[]; startedUtc: string; serial: number }
  | { state: "down"; why: ViewerTrouble; again: boolean };
export interface ViewerStatus {
  /** The station on the screen; null: this computer's own. */
  current: string | null;
  stations: KnownStation[];
  link: ViewerLink | null;
  /** Waiting for the answer at a station this device pairs with. */
  pairing: boolean;
  deviceName: string;
}

export const stationOnScreen = (s: ViewerStatus | null): KnownStation | null => s?.stations.find((k) => k.id === s.current) ?? null;

/** Done only at the station itself, whatever the device's level (policy.rs). */
export const STATION_ONLY: ReadonlySet<string> = new Set([
  "getModemLaunch", "setModemLaunch", "saveLogFile", "exportPublicKey", "readPublicKey", "addTrustedStation", "saveDiagnostics",
  "createStationKey", "deleteStationKey", "removeTrustedStation", "deleteProfile",
  "showInFolder", "diagnosticsPreview", "updateBlocker", "holdForUpdate", "shutdown",
]);
/** Done by the shell on this computer, or by it in another way, and the command there that decides. */
const BY_THE_SHELL: Record<string, string | null> = {
  setUiLanguage: null, setNotifyPrefs: null, exportLogbook: null, exportConversation: null, exportNet: null, prepareFile: "sendFile",
};

/** Why this device may not do `command` at the station, as an i18n key, or "". `commands`: what the station lets it do. */
export function refusalOf(command: string, role: RemoteRole, commands: readonly string[]): "" | "remote.stationOnly" | "remote.notAllowed" | "remote.unsupported" {
  const needs = command in BY_THE_SHELL ? BY_THE_SHELL[command] : command;
  if (needs === null || commands.includes(needs)) return "";
  if (STATION_ONLY.has(needs)) return "remote.stationOnly";
  return role === "settings" ? "remote.unsupported" : "remote.notAllowed";
}

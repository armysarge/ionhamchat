// Remote access: what the shell says about the network station service
// (src-tauri/src/remote.rs), and the part of its page with no Vue in it.

export type RemoteRole = "view" | "operate" | "settings";
export const REMOTE_ROLES: readonly RemoteRole[] = ["view", "operate", "settings"];
export const REMOTE_PORT = { default: 47810, min: 1024, max: 65535 };

export interface RemoteDevice { id: string; name: string; role: RemoteRole; addedUtc: string; lastUtc: string | null }
export interface RemoteAsking { id: string; name: string; address: string; role: RemoteRole }
export interface RemoteStatus {
  on: boolean;
  port: number;
  error: string | null;
  hosts: string[];
  code: { text: string; qr: string[]; endsUtc: string } | null;
  devices: RemoteDevice[];
  /** The ids of the devices connected now. */
  connected: string[];
  pairing: boolean;
  asking: RemoteAsking | null;
}

export const validPort = (n: number): boolean => Number.isInteger(n) && n >= REMOTE_PORT.min && n <= REMOTE_PORT.max;

/** The names of the devices connected now, in the order they were paired. */
export const connectedNames = (s: RemoteStatus | null): string[] => (s ? s.devices.filter((d) => s.connected.includes(d.id)).map((d) => d.name) : []);

/** The QR code's black squares as one SVG path, a run of squares at a time. Four squares of white go around it. */
export function qrPath(rows: string[]): { size: number; path: string } {
  let path = "";
  rows.forEach((row, y) => {
    for (const run of row.matchAll(/1+/g)) path += `M${run.index + 4} ${y + 4}h${run[0].length}v1h-${run[0].length}z`;
  });
  return { size: rows.length + 8, path };
}

/** Minutes and seconds until `endsUtc`, as 4:05; never below zero. */
export function timeLeft(endsUtc: string, now: number): string {
  const s = Math.max(0, Math.round((Date.parse(endsUtc) - now) / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

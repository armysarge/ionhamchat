import type { ModemTarget } from "./bindings/ModemTarget";
import type { SpectrumSource } from "./bindings/SpectrumSource";

export const pairedModemNames = { data2g: "Data2G", varaHf: "VARA HF", xara: "XARA HF", aether: "Aether HF" } as const;
export type PairedModemKind = keyof typeof pairedModemNames;
/** Where XARA's Windows and Linux apps serve their web page. */
export const XARA_PAGE_PORT = 8080;
export type PairedModem = Extract<ModemTarget, { kind: PairedModemKind }>;

export function isPairedModem(modem?: ModemTarget | null): modem is PairedModem {
  return modem != null && Object.prototype.hasOwnProperty.call(pairedModemNames, modem.kind);
}

/** The modem's name and address, as the header's tooltip and the session panel show them. */
export function pairedModemAt(modem: Pick<PairedModem, "kind" | "host" | "controlPort">): string {
  return `${pairedModemNames[modem.kind]} · ${modem.host}:${modem.controlPort}`;
}

/** Where a modem's spectrum comes from: as chosen before for the same one, else its own, or the sound input it is found to use. */
export function spectrumFor(modem: Pick<PairedModem, "kind" | "host" | "controlPort">, known: (ModemTarget | null | undefined)[]): SpectrumSource {
  const host = (h: string) => h.trim().toLowerCase();
  for (const m of known) {
    if (isPairedModem(m) && m.kind === modem.kind && host(m.host) === host(modem.host) && m.controlPort === modem.controlPort) return m.spectrum;
  }
  return modem.kind === "xara" ? { from: "modem", port: XARA_PAGE_PORT } : { from: "auto" };
}

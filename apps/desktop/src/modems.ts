import type { ModemTarget } from "./bindings/ModemTarget";

export const pairedModemNames = { data2g: "Data2G", varaHf: "VARA HF", xara: "XARA HF" } as const;
export type PairedModemKind = keyof typeof pairedModemNames;
export type PairedModem = Extract<ModemTarget, { kind: PairedModemKind }>;

export function isPairedModem(modem?: ModemTarget | null): modem is PairedModem {
  return modem != null && Object.prototype.hasOwnProperty.call(pairedModemNames, modem.kind);
}

// Signed messages (12 Dec 2026): what a link's or a broadcast's signature
// shows. Unsigned shows nothing; a mismatch is always shown.
import type { SignatureCheck } from "./bindings/SignatureCheck";

export type SignatureKey = SignatureCheck["result"];

/** The `signing.link.*` text for a session's signature, or null when unsigned. */
export function linkSignatureKey(sig: SignatureCheck | null | undefined): SignatureKey | null {
  return sig ? sig.result : null;
}

/** The `signing.broadcast.*` mark for a heard broadcast, or null when unsigned. */
export function signedMarkKey(sig: SignatureCheck | null | undefined): SignatureKey | null {
  return sig ? sig.result : null;
}

/** `rows` with row `id` given its signature; a new list, other rows untouched. */
export function applyBroadcastSignature<T extends { id: number; signature: SignatureCheck | null }>(
  rows: T[],
  id: number,
  signature: SignatureCheck,
): T[] {
  return rows.some((r) => r.id === id) ? rows.map((r) => (r.id === id ? { ...r, signature } : r)) : rows;
}

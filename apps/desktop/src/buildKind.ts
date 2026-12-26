// What kind of build this is, as the shell reports it (diag.ts AppInfo).
// Diagnostics is on the rail for development builds only, not for a beta or
// a release (owner, 26 Dec). The header says "beta" only in a pre-release. No
// Vue here: tested on its own.

/** The shell's facts this needs. */
export type BuildFacts = { app_version: string; simulator: boolean };

/** A semver pre-release (`1.0.0-beta.1`, `-rc.2`); build metadata (`+…`) is not one. */
export function isPreRelease(version: string): boolean {
  return version.split("+")[0].includes("-");
}

/** Diagnostics is offered: a development build. Not before the shell has said
 *  so, so nothing else shows it for a moment. */
export function showDiagnostics(facts: BuildFacts | null): boolean {
  return !!facts?.simulator;
}

// Everything the manual is made from, read from the repository: for the PDF (scripts/manual.mjs)
// and for reading it inside the app (apps/desktop/manualPlugin.mjs).
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { flatten, frequencyRows, radioNames } from "./render.mjs";
import { allShots } from "./shots.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const FILES = {
  text: "manual/manual.html",
  labels: "apps/desktop/src/i18n/locales/en.json",
  radios: "crates/mercury-adapter/src/cat/builtin.mccat",
  frequencies: "crates/mc-core/src/presets.rs",
  modems: "lab/release/approved-modem.txt",
};
/** The files the text comes from. */
export const sourceFiles = Object.values(FILES).map((f) => join(root, f));

/** The pictures for reading in the app: the PDF's, at half their size (scripts/manual.mjs makes them). */
export const picture = (name) => join(root, "manual", "pictures", `${name}.webp`);
export const hasPicture = (name) => existsSync(picture(name));

export function manualParts() {
  const read = (f) => readFileSync(join(root, f), "utf8").replace(/\r/g, "");
  const modems = read(FILES.modems);
  const modem = (name) => modems.match(new RegExp(`^${name} v?(\\S+)`, "gm")).at(-1).split(" ")[1].replace(/^v/, "");
  return {
    source: read(FILES.text),
    labels: flatten(JSON.parse(read(FILES.labels))),
    values: { mercury: modem("mercury"), hamlib: modem("hamlib") },
    radios: radioNames(read(FILES.radios)),
    frequencies: frequencyRows(read(FILES.frequencies)),
    shots: allShots,
  };
}

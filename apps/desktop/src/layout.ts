// Which parts of the window each layout has (roadmap 15). Full has everything; a layout listed in
// PARTS has only what is named there. Nothing is switched off by a layout: what it leaves out goes
// on working, and comes back on the screen while it needs the operator (the rules below).
// This module is the part with no Vue in it; layoutState.ts keeps the choice.

export const LAYOUTS = ["simple", "full"] as const;
export type Layout = (typeof LAYOUTS)[number];
export const LAYOUT_KEY = "mc.layout";

/** What is kept, as a layout: anything unknown (also from a newer version) is the full one. */
export const readLayout = (kept: string | null): Layout => ((LAYOUTS as readonly string[]).includes(kept ?? "") ? (kept as Layout) : "full");

/** Parts of the window besides the pages on the left and in Settings. */
export type Part = "modem-menu" | "encryption-switch" | "broadcast-menu" | "station-state" | "on-air-details" | "games" | "relay-send" | "broadcast" | "beacons";

interface Parts { pages: readonly string[]; settings: readonly string[]; parts: readonly Part[] }
const PARTS: Record<Exclude<Layout, "full">, Parts> = {
  simple: {
    pages: ["operate", "chats", "logbook", "map", "settings"],
    settings: ["station", "profiles", "modem", "rig", "audio", "chat", "notifications", "updates", "appearance", "about"],
    parts: [],
  },
};

/** `inUse`: it is on, so it must be seen and can be turned off, whatever the layout. */
export const hasPart = (layout: Layout, part: Part, inUse = false): boolean => layout === "full" || inUse || PARTS[layout].parts.includes(part);

/** A page's button on the left. `here`: the page is open. `waiting`: how much on it is new or waits for an answer. */
export const hasPage = (layout: Layout, id: string, here: boolean, waiting: number): boolean =>
  layout === "full" || here || waiting > 0 || PARTS[layout].pages.includes(id);

/** A page of Settings. `here`: it is open, because something led to it. */
export const hasSetting = (layout: Layout, id: string, here: boolean): boolean => layout === "full" || here || PARTS[layout].settings.includes(id);

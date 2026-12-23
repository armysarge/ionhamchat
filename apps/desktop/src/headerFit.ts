// The window header's parts, fitted to its width. How much it holds depends on the language,
// the station, the modem and what is on (beacons, away), so no fixed window width suits all of
// it: a full header pushed the window's own buttons off the right edge. Here the least needed
// parts go one step at a time until the rest fits (the steps are in App.vue's styles).

/** The steps App.vue's styles know: 1 is the first part to go. */
export const FIT_STEPS = 10;

/** The fewest steps at which it fits, from `from` on; all of them when nothing does. */
export function fewestSteps(fits: (steps: number) => boolean, from = 0, max = FIT_STEPS): number {
  for (let n = from; n < max; n++) if (fits(n)) return n;
  return max;
}

/** As the header's data-fit: "1 2 3" for three steps. */
export const fitTokens = (steps: number): string => Array.from({ length: steps }, (_, i) => i + 1).join(" ");

/** The clock and the countdown tick in digits of one width: that changes no part's size. */
export const onlyDigitsChanged = (before: string, after: string): boolean => before.replace(/\d/g, "0") === after.replace(/\d/g, "0");

const text = (nodes: NodeList) => [...nodes].map((n) => n.textContent ?? "").join("");
const isTick = (r: MutationRecord) =>
  r.type === "characterData"
    ? onlyDigitsChanged(r.oldValue ?? "", r.target.textContent ?? "")
    : [...r.addedNodes, ...r.removedNodes].every((n) => n.nodeType === Node.TEXT_NODE) && onlyDigitsChanged(text(r.removedNodes), text(r.addedNodes));

/** How long the width must rest before parts may come back. */
const SETTLED_MS = 150;

/** Keep `header` fitted while its width or its content changes. Returns the stop. */
export function keepFitted(header: HTMLElement): () => void {
  let steps = -1;
  let settling: ReturnType<typeof setTimeout> | undefined;
  // Written only when it changes: trying every step at every width of a resize held up the app's
  // calls for seconds afterwards (measured by header-check.mjs), most likely because each change
  // moves the header's drag region.
  const set = (n: number) => {
    if (n === steps) return;
    steps = n;
    header.dataset.fit = fitTokens(n);
  };
  const fitFrom = (from: number) => {
    const state = header.querySelector<HTMLElement>(":scope > .state");
    set(
      fewestSteps((n) => {
        set(n);
        return header.scrollWidth <= header.clientWidth && (!state || state.scrollWidth <= state.clientWidth);
      }, from),
    );
  };
  const fit = () => fitFrom(0);
  // While the window is being resized parts only go, before the next paint; they come back once it rests.
  const size = new ResizeObserver(() => {
    fitFrom(Math.max(steps, 0));
    clearTimeout(settling);
    settling = setTimeout(fit, SETTLED_MS);
  });
  size.observe(header);
  const content = new MutationObserver((records) => {
    if (!records.every(isTick)) fit();
  });
  content.observe(header, { childList: true, characterData: true, characterDataOldValue: true, subtree: true });
  // The theme, text size and density are set on the page itself; a font may load late.
  const look = new MutationObserver(fit);
  look.observe(document.documentElement, { attributes: true });
  void document.fonts.ready.then(fit);
  return () => {
    clearTimeout(settling);
    size.disconnect();
    content.disconnect();
    look.disconnect();
  };
}

// What the two screenshot scripts share (screenshots.mjs and manual-setup-shots.mjs):
// small scripted actions on the page, and saving the window or one element as a PNG.
import { statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { sleep, until } from "../lab/windows/cdp.mjs";
import { setInput } from "../lab/windows/m2-dom.mjs";

const q = (sel) => `document.querySelector(${JSON.stringify(sel)})`;

/**
 * Do the steps in order. Each is [action, ...arguments]:
 *   ["click", selector]          click the first match (it must exist and be enabled)
 *   ["set", selector, value]     type into an input or textarea
 *   ["pick", selector, value]    choose an option of a select
 *   ["wait", condition, what]    wait until the JS condition holds
 *   ["key", name]                a key press on the focused element
 *   ["run", expression]          a JS expression, for what the others cannot do
 *   ["pause", milliseconds]
 */
export async function act(s, steps = []) {
  for (const [action, a, b] of steps) {
    if (action === "click") await s.eval(`(() => { const e = ${q(a)}; if (!e) throw new Error('nothing to click: ' + ${JSON.stringify(a)}); if (e.disabled) throw new Error('disabled: ' + ${JSON.stringify(a)}); e.click(); })()`);
    else if (action === "set") await s.eval(setInput(a, b));
    else if (action === "pick") {
      await s.eval(`(() => { const e = ${q(a)}; if (!e) throw new Error('no select ' + ${JSON.stringify(a)}); e.value = ${JSON.stringify(b)}; if (e.value !== ${JSON.stringify(b)}) throw new Error('no option ' + ${JSON.stringify(b)}); e.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    } else if (action === "wait") await until(s, a, b ?? a, 60000);
    else if (action === "key") await s.eval(`(document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent('keydown', { key: ${JSON.stringify(a)}, bubbles: true }))`);
    else if (action === "run") await s.eval(a);
    else if (action === "pause") await sleep(a);
    else throw new Error(`no action "${action}"`);
    await sleep(60);
  }
}

/** Pictures come from a development build, the only kind with Diagnostics on the menu:
 *  hide it, and put Settings at the foot as users have it (App.vue, .rail). */
const HIDE_DIAGNOSTICS = `(() => {
  const e = document.querySelector('.rail [data-rail=diagnostics]');
  if (!e) return;
  e.style.display = 'none';
  if (e.nextElementSibling) e.nextElementSibling.style.marginTop = 'auto';
})()`;

/** Save the window, or only `clip` (a CSS selector, with a margin), as `<out>/<name>.png`. Returns its size in bytes. */
export async function capture(s, out, name, { clip, margin = 12, maxBytes } = {}) {
  await s.eval(HIDE_DIAGNOSTICS);
  let area;
  if (clip) {
    const r = await s.eval(`(() => { const e = ${q(clip)}; e?.scrollIntoView({ block: 'nearest' }); const b = e?.getBoundingClientRect(); return b && { x: b.x, y: b.y, width: b.width, height: b.height }; })()`);
    if (!r) throw new Error(`${name}: nothing matches ${clip}`);
    area = { x: Math.max(0, r.x - margin), y: Math.max(0, r.y - margin), width: r.width + 2 * margin, height: r.height + 2 * margin, scale: 1 };
  }
  const { data } = await s.send("Page.captureScreenshot", { format: "png", ...(area ? { clip: area } : {}) });
  const file = join(out, `${name}.png`);
  writeFileSync(file, Buffer.from(data, "base64"));
  const size = statSync(file).size;
  if (maxBytes && size > maxBytes) throw new Error(`${name}.png is ${Math.round(size / 1024)} KB, over ${Math.round(maxBytes / 1024)} KB`);
  return size;
}

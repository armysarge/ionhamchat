// The window header at every width from tablet portrait up: nothing may lie on
// top of its neighbour or run past the right edge (found at about 1180 px, with
// the beacon countdown on). The fullest header there is: a built-in modem with
// its menu and the encryption switch, a radio's frequency, periodic beacons with
// the longest countdown, and "I'm away" on; in each language, answering calls
// and in Receive only.
// A debug build with a FAKE bundle: no Mercury, no audio device, no rig, no RF.
// Build first:
//   npm --prefix apps/desktop run build && cargo build -p mercurychat --features tauri/custom-protocol
//   cargo build -p mercury-adapter --bins
// Usage: node lab/windows/header-check.mjs <mercurychat.exe> <empty data dir> [png out dir] [port]
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { firstUse, kill, launch, sleep, until } from "./cdp.mjs";
import { fakeBundle } from "./fakebundle.mjs";
import { pill, setInput } from "./m2-dom.mjs";

const [exe, dataDir, outDir = "", port = "9378"] = process.argv.slice(2);
if (!exe || !dataDir) {
  console.error("usage: node header-check.mjs <mercurychat.exe> <empty data dir> [png out dir] [port]");
  process.exit(2);
}
const WIDTHS = [];
for (let w = 768; w <= 1600; w += 8) WIDTHS.push(w);
/** One picture each, to look at. */
const PICTURES = [768, 1024, 1104, 1184, 1280, 1504];

/** What is wrong with the header now: [] when each part has its own room. */
const FAULTS = `(() => {
  const shown = (e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && !e.matches('.grow, .tx-wave'); }; // the waves lie behind everything
  const name = (e) => e.className.split(' ')[0] || e.tagName.toLowerCase();
  const parts = [...document.querySelectorAll('.shell > header > *')].filter(shown);
  const out = [];
  // Where a part's content really ends: what spills out of its box counts.
  const right = (e) => Math.max(...[e, ...e.querySelectorAll('*')].filter((x) => !x.closest('.sr-only, .detail') && x.getBoundingClientRect().width > 0).map((x) => x.getBoundingClientRect().right));
  parts.forEach((e, i) => {
    const end = right(e);
    const next = parts[i + 1];
    if (next && end > next.getBoundingClientRect().left + 0.5) out.push(name(e) + ' over ' + name(next) + ' by ' + Math.round(end - next.getBoundingClientRect().left));
    if (end > innerWidth + 0.5) out.push(name(e) + ' past the edge by ' + Math.round(end - innerWidth));
    if (e.classList.contains('state') && end > e.getBoundingClientRect().right + 0.5) out.push('state spills out of its box by ' + Math.round(end - e.getBoundingClientRect().right));
  });
  return out;
})()`;
const rail = (id) => `document.querySelector('.rail [data-rail=${id}]')`;
const tab = async (id) => {
  await s.eval(`${rail("settings")}.click()`);
  await until(s, `!!document.getElementById('tab-${id}')`, "the Settings tabs");
  await s.eval(`document.getElementById('tab-${id}').click()`);
};
const resize = (width) => s.send("Emulation.setDeviceMetricsOverride", { width, height: 760, deviceScaleFactor: 1, mobile: false });

const results = [];
let s;
let app;
try {
  if (existsSync(dataDir)) rmSync(dataDir, { recursive: true, force: true });
  if (outDir) mkdirSync(outDir, { recursive: true });
  process.env.MC_BUNDLE_DIR = fakeBundle(exe, dataDir);
  app = launch(exe, dataDir, port);
  delete process.env.MC_BUNDLE_DIR;
  s = await firstUse(port, "Built-in Mercury", 60000);
  await s.eval("localStorage.setItem('mc.tourOffered', '1')");
  await resize(1500);
  await s.eval(setInput('form.builtin input[name="callsign"]', "ZS6HDR"));
  await s.eval("document.querySelector('form.builtin details.advanced').open = true");
  for (const [n, v] of [["control", 18660], ["broadcast", 18310], ["ui", 20360], ["rigctld", 14792]]) {
    await s.eval(setInput(`form.builtin input[name="${n}"]`, String(v)));
  }
  await s.eval("document.querySelector('form.builtin button[type=submit]').click()");
  await until(s, `['ready','listening'].includes(${pill}) || !!document.querySelector('form.builtin button.use-free')`, "the modem or a free set of ports", 40000);
  await s.eval("document.querySelector('form.builtin button.use-free')?.click()");
  await until(s, `['ready','listening'].includes(${pill}) && !!document.querySelector('.station-home')`, "the built-in modem ready", 40000);

  // The encryption switch is there once the station has a key and the notice is read.
  await tab("encryption");
  await until(s, "!!document.querySelector('.station-key button.create-key')", "Create key");
  await s.eval("document.querySelector('.station-key button.create-key').click()");
  await s.eval("document.querySelector('.encryption button.acknowledge').click()");
  await until(s, "!!document.querySelector('header .encryption-switch')", "the encryption switch", 20000);

  await s.eval(`${rail("operate")}.click()`);
  await until(s, `['ready','listening'].includes(${pill}) && !!document.querySelector('.station-home .open-beacons:not([disabled])')`, "the Beacons button", 40000);
  await sleep(500);
  await s.eval("document.querySelector('.station-home .open-beacons').click()");
  await until(s, "!!document.querySelector('.modal input.beacon-toggle')", "the Beacons box");
  // An hour or more: the longest countdown.
  await s.eval("(() => { const e = document.querySelector('.modal select.beacon-interval'); e.value = '60'; e.dispatchEvent(new Event('change', { bubbles: true })); })()");
  await sleep(500);
  await s.eval("document.querySelector('.modal input.beacon-toggle').click()");
  await until(s, "!!document.querySelector('header .beacon-in')", "the beacon countdown", 15000);
  await s.eval("document.querySelector('.modal-close').click()");

  await s.eval("document.querySelector('.station-pill').click()");
  await s.eval("document.querySelector('#station-panel .away-toggle').click()");
  await until(s, "!!document.querySelector('header .away-badge')", "the away badge");
  await s.eval("document.querySelector('#station-panel button.collapse').click()");

  for (const lang of ["en", "es", "fr", "pt-BR"]) {
    await resize(1500);
    await tab("appearance");
    await until(s, "!!document.querySelector('select.ui-language')", "the language list");
    await s.eval(`(() => { const e = document.querySelector('select.ui-language'); e.value = ${JSON.stringify(lang)}; e.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await sleep(600);
    for (const receiveOnly of [true, false]) {
      const box = "document.querySelector('header .station-mode input')";
      if ((await s.eval(`${box}.checked`)) !== receiveOnly) await s.eval(`${box}.click()`);
      await until(s, `${box}.checked === ${receiveOnly}`, "the Receive only switch");
      const mode = receiveOnly ? "receive only" : "answering";
      const bad = [];
      for (const w of WIDTHS) {
        await resize(w);
        await sleep(40);
        const faults = await s.eval(FAULTS);
        if (faults.length) bad.push(`${w}: ${faults.join("; ")}`);
        // Once the width rests, parts may come back: that must fit too.
        if (PICTURES.includes(w)) {
          await sleep(300);
          const rested = await s.eval(FAULTS);
          if (rested.length) bad.push(`${w}, at rest: ${rested.join("; ")}`);
        }
        if (outDir && !receiveOnly && PICTURES.includes(w)) {
          await sleep(200);
          const png = await s.send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: w, height: 60, scale: 1 } });
          writeFileSync(join(outDir, `header-${lang}-${w}.png`), Buffer.from(png.data, "base64"));
        }
      }
      // The resizing must not hold up the app's own calls.
      const began = Date.now();
      await s.eval("window.__TAURI_INTERNALS__.invoke('app_call', { cmd: { type: 'activity' } }).then(() => 1)");
      const took = Date.now() - began;
      if (took > 1000) bad.push(`the app answered only after ${took} ms`);
      results.push(bad.length ? `FAIL ${lang}, ${mode}: ${bad.length} of ${WIDTHS.length} widths\n  ${bad.join("\n  ")}` : `PASS ${lang}, ${mode}: ${WIDTHS.length} widths from ${WIDTHS[0]} to ${WIDTHS.at(-1)} px`);
    }
  }
} catch (e) {
  results.push(`FAIL ${e.message}`);
  if (app?.out) results.push(`APP OUTPUT ${app.out.slice(-1000)}`);
} finally {
  s?.close();
  kill(app);
  await sleep(500);
  rmSync(dataDir, { recursive: true, force: true });
  rmSync(`${dataDir}-bundle`, { recursive: true, force: true });
}
console.log(results.join("\n"));
process.exit(results.some((r) => r.startsWith("FAIL")) ? 1 : 0);

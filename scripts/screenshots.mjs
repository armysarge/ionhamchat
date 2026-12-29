// Screenshots of the real app for the repository and README (M3a Task 14;
// M5's manual generator calls it for every release, so no shot is taken by hand).
//
// It starts the built app on a fresh data folder, makes a simulator station with
// a neutral demo callsign (N0CALL; the simulator's own peer is SIM1), sets up
// what each shot needs through the window itself, and captures it over the
// WebView2 DevTools protocol. Nothing personal is shown: no owner callsign, no
// real endpoint, no lab path.
//
// Usage (Windows; the app built with its assets embedded,
// `cargo build -p mercurychat --features tauri/custom-protocol`):
//   node scripts/screenshots.mjs <mercurychat.exe> <out dir> [shots.json] [--only name,name]
//
// A shot is { name, view, theme, setup: [step...], clip? }:
//   view   home (the station home) | operate (a conversation) | logbook | settings | map
//   theme  a theme id from apps/desktop/src/themes/presets.ts (or "system")
//   setup  named steps (STEPS below), each done once per run, in order
//   side   the Operate sidebar tab: chats | heard
//   tab    a Settings tab id (station, rig, ...)
//   clip   a CSS selector: capture only that element (plus a margin)
//   scroll a CSS selector to scroll into view first
//   ready  a JS condition to wait for once the view is showing
//   click  a CSS selector to click once the view is showing (the map's "Fit stations")
//   game   a game kind (games/rules.ts titles): select that match on the Games page
//   do     scripted steps once the view is showing (capture.mjs), such as opening a menu
//   after  scripted steps once the picture is taken, such as closing it again
// A list may also be { width, height, scale, maxKB, shots }: the window's size, the
// pixel density and the size limit (the user manual, manual/shots.mjs).
// Each PNG must be at most MAX_BYTES (or maxKB); a larger one fails the run.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { connect, firstUse, kill, launch, pages, sleep, until } from "../lab/windows/cdp.mjs";
import { click, compose, pill, setInput } from "../lab/windows/m2-dom.mjs";
import { act, capture } from "./capture.mjs";

// More than SIM1 beacons, so the map has pins to show (the simulator's MC_SIM_CROWD).
process.env.MC_SIM_CROWD = "1";

const MAX_BYTES = 400 * 1024;
/** The Games page shows a match on its 3D board (WebGL), not the flat fallback. */
const GAME_3D = "!!document.querySelector('.games article canvas') && getComputedStyle(document.querySelector('.games article canvas')).display !== 'none'";
const WIDTH = 1500;
const HEIGHT = 920;
const CALL = "N0CALL";

/** The default shot list: what the README and the manual use. */
const SHOTS = [
  // The idle station home comes first: it is gone once a conversation is open.
  { name: "station-home", view: "home", theme: "midnight", setup: ["station", "heard", "beacons"], side: "heard" },
  { name: "operate-dark", view: "operate", theme: "midnight", setup: ["session", "chat", "panel"], side: "heard" },
  { name: "qso-card", view: "operate", theme: "midnight", setup: ["session", "qso"], clip: "section.qso-card" },
  { name: "operate-light", view: "operate", theme: "daylight", setup: ["session"], side: "chats" },
  // Games against SIM1 (it echoes every chat line, so it plays the moves typed for it).
  { name: "games-chess", view: "games", theme: "midnight", setup: ["session", "chess"], game: "C", ready: GAME_3D },
  { name: "games-four", view: "games", theme: "daylight", setup: ["session", "four"], game: "F", ready: GAME_3D },
  { name: "settings-station", view: "settings", theme: "midnight", setup: ["stationInfo"], tab: "station" },
  { name: "map", view: "map", theme: "midnight", setup: ["stationInfo", "session", "qso", "disconnect", "mapPins"], ready: "document.querySelectorAll('.map-page .pin').length >= 7", click: ".map-page .map-fit" },
  { name: "logbook", view: "logbook", theme: "midnight", setup: ["disconnect"] },
  { name: "settings-rig", view: "settings", theme: "midnight", setup: ["disconnect", "rigTest"], tab: "rig", scroll: ".rig-settings fieldset.box:has(button.rig-test)" },
];

const args = process.argv.slice(2);
const only = (() => {
  const i = args.indexOf("--only");
  if (i < 0) return null;
  const list = args[i + 1]?.split(",") ?? [];
  args.splice(i, 2);
  return list;
})();
const [exe, outArg, listArg] = args;
if (!exe || !outArg) {
  console.error("usage: node scripts/screenshots.mjs <mercurychat.exe> <out dir> [shots.json] [--only name,name]");
  process.exit(2);
}
const out = resolve(outArg);
mkdirSync(out, { recursive: true });
const given = listArg ? JSON.parse(readFileSync(listArg, "utf8")) : SHOTS;
const list = Array.isArray(given) ? { shots: given } : given;
const shots = list.shots.filter((s) => !only || only.includes(s.name));
const maxBytes = list.maxKB ? list.maxKB * 1024 : MAX_BYTES;

// The rail by its ids, not its labels (Operate is "Chats" there).
const rail = (id) => `document.querySelector('.rail [data-rail=${id}]')`;
const VIEW_RAIL = { home: "operate", operate: "chats", logbook: "logbook", settings: "settings", map: "map", games: "games", files: "files", broadcasts: "broadcasts", planned: "planned", band: "band", propagation: "propagation" };
// The sidebar has no tabs (owner, 1 Dec): the rail's Chats shows the chats, any
// other item the heard stations; Operate is the one that stays on this view.
const sideTab = (id) =>
  id === "chats"
    ? `${rail("chats")}.click()`
    : `document.querySelector('.sidebar')?.dataset.side === 'heard' || ${rail("operate")}.click()`;
const sim1 = `.heard .row[data-callsign="SIM1"]`;

/** A game line (MCG1) as the transcript shows it: a "Game move" note with the frame as its tooltip. */
const gameLine = (dir, body) => `!!document.querySelector('.transcript li.msg[data-direction=${dir}] .game-move[title=${JSON.stringify(body)}]')`;

/**
 * Start a `kind` match with SIM1 from the Games page and play `moves` (from sequence 1) through the
 * composer. SIM1 echoes each line: our own moves count as ours (its echo is a duplicate), and a move
 * typed for SIM1 counts as its move (ours is out of turn, so only the echo is valid). games/README.md.
 */
async function playGame(s, kind, moves) {
  await s.eval(`${rail("games")}.click()`);
  await until(s, "!!document.querySelector('.games form select')", "the Games page");
  const before = await s.eval("document.querySelectorAll('.games aside button').length");
  await s.eval(setInput(".games form input", "SIM1"));
  await s.eval(`(() => { const e = document.querySelector('.games form select'); e.value = ${JSON.stringify(kind)}; e.dispatchEvent(new Event('change')); })()`);
  await s.eval("document.querySelector('.games form button').click()");
  await until(s, `document.querySelectorAll('.games aside button').length > ${before}`, "the new match", 20000);
  await s.eval(`${rail("chats")}.click()`);
  await s.eval(sideTab("chats"));
  const invite = new RegExp(`^MCG1 ([0-9a-f]{16}) 0 I${kind}$`);
  await until(s, `[...document.querySelectorAll('.transcript li.msg[data-direction=out] .game-move')].some((e) => ${invite}.test(e.title))`, "the invitation in chat", 30000);
  const id = await s.eval(`[...document.querySelectorAll('.transcript li.msg[data-direction=out] .game-move')].map((e) => e.title).filter((t) => ${invite}.test(t)).at(-1).split(' ')[1]`);
  for (const [i, action] of moves.entries()) {
    const body = `MCG1 ${id} ${i + 1} ${action}`;
    await s.eval(compose(body));
    await until(s, gameLine("in", body), `SIM1's echo of ${body}`, 45000);
  }
}

/** The named set-up steps. Each runs at most once per run. */
const STEPS = {
  async station(s) {
    await s.eval(setInput('form.simulator input[name="callsign"]', CALL));
    await s.eval(click("Use simulator"));
    await until(s, `['ready','listening'].includes(${pill}) && !!document.querySelector('.station-home')`, "the station home", 30000);
  },
  async heard(s) {
    await s.eval(sideTab("heard"));
    await until(s, `!!document.querySelector('${sim1} .grid')`, "SIM1 heard with its locator", 75000);
  },
  async beacons(s) {
    await until(s, "!!document.querySelector('.station-home .open-beacons')", "the Beacons button");
    await s.eval("document.querySelector('.station-home .open-beacons').click()");
    await until(s, "!!document.querySelector('.modal input.beacon-toggle')", "the Beacons box");
    if (!(await s.eval("document.querySelector('.modal input.beacon-toggle').checked"))) await s.eval("document.querySelector('.modal input.beacon-toggle').click()");
    await until(s, "!!document.querySelector('header .beacon-in')", "the beacon countdown", 15000);
    await s.eval("document.querySelector('.modal-close').click()");
    await until(s, "!document.querySelector('.modal')", "the Beacons box closed");
  },
  async session(s) {
    if ((await s.eval(pill)) === "connected") return;
    await s.eval(`${rail("chats")}.click()`);
    await s.eval(sideTab("heard"));
    await until(s, `!!document.querySelector('${sim1} button.pick')`, "SIM1 in the Heard list", 75000);
    await s.eval(`document.querySelector('${sim1} button.pick').click()`);
    await until(s, "document.querySelector('.peer-header h1')?.textContent.trim() === 'SIM1'", "SIM1 open");
    if ((await s.eval(pill)) !== "connected") {
      await until(s, "!!document.querySelector('.peer-header button.primary:not([disabled])')", "the Call button");
      await s.eval("document.querySelector('.peer-header button.primary').click()");
    }
    await until(s, `${pill} === 'connected'`, "connected to SIM1", 30000);
  },
  async panel(s) {
    const toggle = "document.querySelector('.peer-header button.toggle-session')";
    if ((await s.eval(`${toggle}.getAttribute('aria-pressed')`)) !== "true") await s.eval(`${toggle}.click()`);
    await until(s, "!!document.querySelector('.session-pane .qso-card')", "the QSO record panel", 20000);
  },
  async chat(s) {
    for (const text of ["Good afternoon from N0CALL, testing IonHamChat on the simulator.", "Signal looks clean here. 73!"]) {
      await s.eval(compose(text));
      await until(s, `[...document.querySelectorAll('.transcript [data-id]')].some(e => e.dataset.state === 'delivered' && e.querySelector('.body').textContent === ${JSON.stringify(text)})`, "a delivered message", 20000);
    }
  },
  async qso(s) {
    await STEPS.panel(s);
    await until(s, "!!document.querySelector('section.qso-card input[name=rstSent]')", "the QSO card", 20000);
    for (const [name, value] of [["rstSent", "59"], ["rstRcvd", "57"], ["name", "Sam"], ["qth", "Simulator"]]) {
      await s.eval(setInput(`section.qso-card input[name=${name}]`, value));
    }
    await s.eval(setInput("section.qso-card textarea[name=notes]", "First contact on IonHamChat."));
    await s.eval("document.querySelector('section.qso-card button.qso-save').click()");
    await until(s, "/\\S/.test(document.querySelector('section.qso-card .saved')?.textContent ?? '')", "the record saved");
  },
  async stationInfo(s) {
    await s.eval(`${rail("settings")}.click()`);
    await until(s, "!!document.getElementById('tab-station')", "the Settings tabs");
    await s.eval("document.getElementById('tab-station').click()");
    await until(s, "!!document.querySelector('form.station-info')", "the station information form");
    const fields = { name: "Alex", grid: "FN31pr", qth: "Springfield", rig: "HF transceiver", power: "50 W", antenna: "End-fed half-wave", about: "Portable station, evenings and weekends" };
    for (const [k, v] of Object.entries(fields)) await s.eval(setInput(`form.station-info input[name=${k}]`, v));
    await s.eval("document.querySelector('form.station-info button[type=submit]').click()");
    await until(s, "/\\S/.test(document.querySelector('form.station-info .saved')?.textContent ?? '')", "station information saved");
    await until(s, "document.querySelectorAll('.macro-editor .macro').length >= 3", "the macros");
  },
  async rigTest(s) {
    await s.eval(`${rail("settings")}.click()`);
    await until(s, "!!document.getElementById('tab-rig')", "the Settings tabs");
    await s.eval("document.getElementById('tab-rig').click()");
    await until(s, "!!document.querySelector('.rig-settings button.rig-test')", "the rig link test");
    await s.eval("document.querySelector('.rig-settings button.rig-test').click()");
    await until(s, "document.querySelectorAll('.rig-test-steps li').length === 6", "the six test steps", 15000);
  },
  /** Wait for the crowd to have been heard, then show the Map zoomed to the pins. */
  async mapPins(s) {
    await s.eval(sideTab("heard"));
    // A beacon heard while the chat was up is not made up later: wait for a whole round after it.
    await until(s, "['SIM2', 'SIM3', 'SIM4', 'SIM5', 'SIM6'].every((c) => !!document.querySelector(`.heard .row[data-callsign=\"${c}\"]`))", "the demo stations in the Heard list", 180000);
    await s.eval(`${rail("map")}.click()`);
    try {
      await until(s, "document.querySelectorAll('.map-page .pin').length >= 7 && document.querySelectorAll('.map-page .link').length >= 6", "the pins and their links", 30000);
    } catch (e) {
      const seen = await s.eval("JSON.stringify({ pins: [...document.querySelectorAll('.map-page .pin')].map((p) => p.textContent.trim()), links: document.querySelectorAll('.map-page .link').length, foot: document.querySelector('.map-page .foot')?.innerText })");
      throw new Error(`${seen} :: ${e.message}`);
    }
    await s.eval("document.querySelector('.map-page .map-fit').click()");
    await sleep(400);
  },
  // An Italian opening: SIM1 accepts (sequence 1), then three moves each.
  async chess(s) {
    await playGame(s, "C", ["A", "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"]);
  },
  // Four in a Row: six counters, nobody has won.
  async four(s) {
    await playGame(s, "F", ["A", "4", "4", "3", "5", "3", "2"]);
  },
  async disconnect(s) {
    if ((await s.eval(pill)) !== "connected") return;
    await s.eval(`${rail("chats")}.click()`);
    await s.eval("document.querySelector('.peer-header button.disconnect').click()");
    await until(s, `['ready','listening'].includes(${pill})`, "the session ended", 20000);
  },
};

async function setTheme(s, id) {
  await s.eval(`${rail("settings")}.click()`);
  await until(s, `!!document.querySelector('[data-theme-id=${JSON.stringify(id)}]')`, `theme ${id}`);
  await s.eval(`document.querySelector('[data-theme-id=${JSON.stringify(id)}]').click()`);
  await sleep(300);
}

const data = join(tmpdir(), `mc-shots-${process.pid}`);
rmSync(data, { recursive: true, force: true });
// No check for updates: its notice would be in the pictures.
mkdirSync(data, { recursive: true });
writeFileSync(join(data, "desktop.json"), JSON.stringify({ checkUpdates: false }));
const port = String(list.port ?? 9371);
const app = launch(exe, data, port);
const done = new Set();
const results = [];
try {
  // A new install opens the setup wizard; this leaves it for the plain setup screen.
  let s = await firstUse(port, "Use simulator", 90000);
  // No shot shows the app tour's one-time offer (app-tour design). The page reads
  // this as it loads, so a new WebView profile needs a reload.
  if ((await s.eval("localStorage.getItem('mc.tourOffered')")) !== "1") {
    await s.eval("localStorage.setItem('mc.tourOffered', '1'); location.reload()");
    s.close();
    await sleep(500);
    s = await firstUse(port, "Use simulator", 90000);
  }
  await s.send("Emulation.setDeviceMetricsOverride", { width: list.width ?? WIDTH, height: list.height ?? HEIGHT, deviceScaleFactor: list.scale ?? 1, mobile: false });
  for (const step of ["station"]) {
    await STEPS[step](s);
    done.add(step);
  }
  for (const shot of shots) {
    for (const step of shot.setup ?? []) {
      if (done.has(step)) continue;
      if (!STEPS[step]) throw new Error(`${shot.name}: no step "${step}"`);
      await STEPS[step](s);
      done.add(step);
    }
    if (shot.theme) await setTheme(s, shot.theme);
    await s.eval(`${rail(VIEW_RAIL[shot.view] ?? "chats")}.click()`);
    if (shot.side) await s.eval(sideTab(shot.side));
    if (shot.game) {
      await until(s, "!!document.querySelector('.games aside button')", "the matches");
      await s.eval(`[...document.querySelectorAll('.games aside button')].find((b) => b.dataset.kind === ${JSON.stringify(shot.game)})?.click()`);
    }
    if (shot.ready) await until(s, shot.ready, `${shot.name} ready`, 30000);
    if (shot.click) await s.eval(`document.querySelector(${JSON.stringify(shot.click)})?.click()`);
    if (shot.tab) await s.eval(`document.getElementById(${JSON.stringify(`tab-${shot.tab}`)}).click()`);
    await sleep(600);
    if (shot.scroll) await s.eval(`document.querySelector(${JSON.stringify(shot.scroll)})?.scrollIntoView({ block: 'start' })`);
    await sleep(300);
    if (shot.do) {
      await act(s, shot.do);
      await sleep(400);
    }
    const size = await capture(s, out, shot.name, { clip: shot.clip, margin: shot.margin, maxBytes });
    await act(s, shot.after);
    results.push(`OK ${shot.name}.png ${Math.round(size / 1024)} KB (${shot.view}, ${shot.theme})`);
  }
  s.close();
} catch (e) {
  results.push(`FAIL ${e.message.slice(0, 1200)}`);
  if (app.out) results.push(`APP OUTPUT ${app.out.slice(-1500)}`);
  // What the window was doing: no DevTools port, no page, or another screen.
  results.push(`APP ${app.exitCode === null ? "still running" : `exited ${app.exitCode}`}`);
  try {
    const found = await pages(port);
    results.push(`DEVTOOLS PAGES ${found.length}`);
    for (const t of found) {
      const c = await connect(t.webSocketDebuggerUrl);
      results.push(`PAGE ${t.url} TEXT ${String(await c.eval("document.body ? document.body.innerText : '(no body)'")).slice(0, 800)}`);
      c.close();
    }
  } catch (d) {
    results.push(`DIAG ${d.message}`);
  }
} finally {
  kill(app);
  await sleep(500);
  rmSync(data, { recursive: true, force: true });
}
console.log(results.join("\n"));
process.exit(results.some((r) => r.startsWith("FAIL")) ? 1 : 0);

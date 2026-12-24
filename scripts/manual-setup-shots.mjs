// The setup guide, radio and key pictures for the user manual: a new install walked through
// the guide in the real window. The built-in modem is a stand-in (lab/windows/fakebundle.mjs):
// no Mercury, no sound card, no radio and no RF. "Key the radio" and the PTT test are never
// pressed, and the CAT form is filled in for the picture but never saved.
// Usage: node scripts/manual-setup-shots.mjs <mercurychat.exe> <out dir> <list.json> (manual/shots.mjs setupRun)
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { kill, launch, page, sleep, until } from "../lab/windows/cdp.mjs";
import { fakeBundle } from "../lab/windows/fakebundle.mjs";
import { act, capture } from "./capture.mjs";

const [exe, outArg, listArg] = process.argv.slice(2);
if (!exe || !outArg || !listArg) {
  console.error("usage: node scripts/manual-setup-shots.mjs <mercurychat.exe> <out dir> <list.json>");
  process.exit(2);
}
const out = resolve(outArg);
const list = JSON.parse(readFileSync(listArg, "utf8"));
const data = join(tmpdir(), `mc-setup-shots-${process.pid}`);
mkdirSync(out, { recursive: true });
mkdirSync(data, { recursive: true });
writeFileSync(join(data, "desktop.json"), JSON.stringify({ checkUpdates: false }));
// The Mercury and Hamlib a release ships (lab/release/approved-modem.txt).
const mercury = readFileSync(new URL("../lab/release/approved-modem.txt", import.meta.url), "utf8").match(/^mercury v(\S+)/gm).at(-1).replace("mercury v", "");
process.env.MC_BUNDLE_DIR = fakeBundle(exe, data, mercury);
// Made-up noise for the busy detector to measure.
process.env.MC_FAKE_NOISE = "1";
const app = launch(exe, data, String(list.port));

const taken = [];
let s;
const size = (height) => s.send("Emulation.setDeviceMetricsOverride", { width: list.width, height, deviceScaleFactor: list.scale, mobile: false });
/** `height`: the window's, for a step that needs less or more room than the rest. */
const shot = async (name, { clip, margin, height = list.height } = {}) => {
  await size(height);
  if (!list.names.includes(name)) throw new Error(`${name} is not in manual/shots.mjs`);
  await sleep(500);
  const bytes = await capture(s, out, name, { clip, margin, maxBytes: list.maxKB * 1024 });
  taken.push(name);
  console.log(`OK ${name}.png ${Math.round(bytes / 1024)} KB`);
};
const next = ["click", ".wizard .nav .next"];
const at = (step) => ["wait", `document.querySelector('.wizard .body')?.dataset.step === '${step}'`, `the ${step} step`];
const tab = (id) => [["click", ".rail [data-rail=settings]"], ["wait", `!!document.getElementById('tab-${id}')`], ["click", `#tab-${id}`]];

let failed = false;
try {
  s = await page(String(list.port), (t) => t.includes("Welcome to IonHamChat"), "the setup guide", 90000);
  await s.eval("localStorage.setItem('mc.tourOffered', '1')");
  // The light theme, as the rest of the manual: a new install follows the computer's.
  await s.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
  await act(s, [["wait", `document.querySelector('.wizard .need')?.textContent.includes('${mercury}')`, "the modem's version"]]);
  await shot("guide-welcome", { height: 600 });

  await act(s, [next, at("station"), ["set", ".wizard input[name=callsign]", "N0CALL"], ["set", ".wizard input[name=name]", "Alex"], ["set", ".wizard input[name=grid]", "FN31pr"]]);
  await shot("guide-station", { height: 600 });
  // Off once pictured: a picture run reports nothing to PSK Reporter.
  await act(s, [["click", ".wizard input.psk-enabled"], next, at("modem"), ["wait", "!!document.querySelector('.wizard form.builtin')"]]);
  await shot("guide-modem", { height: 600 });

  // Ports of its own, away from a Mercury or rigctld already running here.
  const ports = { control: 18640, broadcast: 18290, ui: 20340, rigctld: 14772 };
  await act(s, [
    ["run", "document.querySelector('.wizard form.builtin details.advanced').open = true"],
    ...Object.entries(ports).map(([k, v]) => ["set", `.wizard form.builtin input[name=${k}]`, String(v)]),
    ["click", ".wizard form.builtin button[type=submit]"],
    // One of them in use after all: take the free set the app offers.
    ["wait", "document.querySelector('.wizard .body')?.dataset.step === 'audio' || !!document.querySelector('.wizard form.builtin button.use-free')", "the modem started"],
    ["run", "document.querySelector('.wizard form.builtin button.use-free')?.click()"],
    at("audio"),
    ["wait", "[...(document.querySelector('.wizard select.audio-input')?.options ?? [])].some((o) => o.textContent.includes('USB CODEC'))", "the sound cards"],
    ["pick", ".wizard select.audio-input", "in2"], ["pick", ".wizard select.audio-output", "out2"],
    ["click", ".wizard button.audio-apply"], ["wait", "!!document.querySelector('.wizard .audio-settings .ok')", "the sound card applied"],
  ]);
  await shot("guide-audio", { height: 640 });

  await act(s, [next, at("rig"), ["wait", "document.querySelectorAll('#rig-models option').length >= 4", "Hamlib's models"]]);
  await act(s, [["set", ".wizard input.rig-model", "3073"], ["set", ".wizard input.rig-serial-port", "COM3"], ["pick", ".wizard select.rig-ptt", "cat"], ["click", ".wizard button.rig-test-own"], ["wait", "document.querySelectorAll('.wizard .rig-test-steps li').length === 6", "the six test steps"]]);
  await act(s, [["run", "document.querySelector('.wizard .rig-settings')?.scrollIntoView({ block: 'start' })"]]);
  await shot("guide-rig", { height: 860 });

  await act(s, [next, at("operate"), ["click", ".wizard input.op-answering"]]);
  await shot("guide-operate", { height: 600 });
  await act(s, [next, at("computer"), ["wait", "!!document.querySelector('.wizard input.computer-sign-in')"]]);
  // Only this card: the one beside it lists this computer's speakers.
  await shot("guide-computer", { clip: ".wizard section.computer", margin: 0 });
  await act(s, [["click", ".wizard .nav .skip"], at("done"), ["click", ".wizard .nav .finish"], ["wait", "!document.querySelector('.wizard') && !!document.querySelector('.station-home')", "the station home"]]);

  await act(s, [...tab("appearance"), ["click", "[data-theme-id=daylight]"], ["click", ".rail [data-rail=operate]"], ["wait", "/\\d/.test(document.querySelector('.pill-freq')?.textContent ?? '')", "the radio's frequency"]]);
  await act(s, [["run", "document.querySelector('#station-panel')?.checkVisibility() || document.querySelector('.station-pill').click()"]]);
  await shot("strip", { clip: "#station-panel", margin: 0 });
  await act(s, [["click", "#station-panel button.collapse"], ["click", "button.modem-picker"], ["wait", "!!document.querySelector('.modem-panel')"]]);
  await shot("modem-menu", { clip: ".modem-panel", margin: 8 });
  await act(s, [["click", "button.modem-picker"], ...tab("rig"), ["wait", "!!document.querySelector('.rig-settings select.rig-freq-control')"]]);
  await shot("rig-hamlib", { clip: ".rig-settings", height: 900 });
  await shot("frequency-list", { clip: ".freq-list-editor" });
  // Filled in for the picture only: Save is never pressed, so no port is opened.
  await act(s, [["pick", "select.rig-freq-control", "catFile"], ["wait", "[...(document.querySelector('select.rig-radio')?.options ?? [])].some((o) => o.value === 'Icom IC-7300')", "the built-in radios"], ["pick", "select.rig-radio", "Icom IC-7300"], ["set", "input.rig-serial-port", "COM3"], ["pick", "select.rig-baud", "115200"]]);
  await shot("rig-builtin", { clip: ".rig-settings fieldset.box:has(select.rig-radio)", margin: 0 });
  // A measurement takes a minute.
  await act(s, [...tab("modem"), ["click", ".busy-tuning button.busy-measure"], ["pause", 45000], ["wait", "!!document.querySelector('.busy-tuning .result')", "the busy detector's suggestion"]]);
  await shot("busy-detector", { clip: ".busy-tuning", height: 900 });
  await act(s, [...tab("encryption"), ["click", ".station-key button.create-key"], ["wait", "!!document.querySelector('.station-key .fingerprint')", "the station's key"]]);
  await shot("encryption", { clip: "#panel-encryption section.encryption", height: 900 });

  // XARA HF with nothing on its ports: only its settings are pictured. With its web page
  // chosen, no sound input of this computer is listed.
  await act(s, [...tab("profiles"), ["wait", "!!document.querySelector('#panel-profiles select[name=externalModem]')"],
    ["pick", "#panel-profiles select[name=externalModem]", "xara"], ["set", "#panel-profiles form.existing input[name=controlPort]", "18660"], ["set", "#panel-profiles form.existing input[name=kissPort]", "18670"],
    ["click", "#panel-profiles form.existing button[type=submit]"],
    // The CAT form filled in for rig-builtin was never saved: the app asks before it drops it.
    ["wait", "!!document.querySelector('.switch-go')", "the question about unsaved changes"], ["click", ".switch-go"], ["wait", "document.querySelector('.modem-picker')?.textContent.includes('XARA HF')", "the station with XARA HF"],
    ...tab("audio"), ["wait", "!!document.querySelector('.spectrum-settings .spectrum-port')", "where the spectrum comes from"]]);
  await shot("spectrum-source", { clip: ".spectrum-settings" });

  const missing = list.names.filter((n) => !taken.includes(n));
  if (missing.length) throw new Error(`not taken: ${missing.join(", ")}`);
} catch (e) {
  failed = true;
  console.log(`FAIL ${e.message.slice(0, 1500)}`);
  if (app.out) console.log(`APP OUTPUT ${app.out.slice(-1200)}`);
} finally {
  s?.close();
  kill(app);
  await sleep(700);
  rmSync(data, { recursive: true, force: true });
  rmSync(`${data}-bundle`, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);

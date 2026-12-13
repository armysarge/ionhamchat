// Start time and memory over a long run (the beta checklist). Measures an
// installed MercuryChat without touching the operator's own station:
//
//   1. Cold start, 5 times: a new data folder each time, so the app opens on
//      the setup guide. MC_UI_READY_MS is the time to the first snapshot.
//   2. Sets up a lab station through the guide: built-in Mercury on ports
//      that are not the defaults, no sound card (Mercury runs with null audio
//      until one is chosen), the rig step skipped, Receive only. Nothing can
//      transmit.
//   3. Leaves it on Operate for the given hours, sampling every minute the
//      app's process tree (mercurychat.exe and its WebView2 processes; the
//      built-in Mercury is its child but is counted on its own) and this
//      run's mercury.exe (found by its own data folder).
//   4. Warm start, 5 times, on the station just set up (Mercury starts too).
//
// Each instance has its own data folder (MC_DATA_DIR) and WebView2 profile,
// so a MercuryChat the operator has open is never the one measured.
//
//   node lab/windows/long-run.mjs <mercurychat.exe> <out dir> [hours=8] [devtools port=9371]
import { execFileSync, spawn } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { kill, launch, page, sleep, until } from "./cdp.mjs";
import { pill, setInput } from "./m2-dom.mjs";

const [exe, outDir, hoursArg = "8", port = "9371"] = process.argv.slice(2);
if (!exe || !outDir) {
  console.error("usage: node long-run.mjs <mercurychat.exe> <out dir> [hours=8] [devtools port=9371]");
  process.exit(2);
}
const HOURS = Number(hoursArg);
const CALL = "ZS6LNG";
// Not the built-in defaults (8300/8100/10000/4532), so a station started meanwhile is never touched.
const PORTS = { control: 18700, broadcast: 18350, ui: 20400, rigctld: 14832 };
mkdirSync(outDir, { recursive: true });
const report = join(outDir, "report.txt");
writeFileSync(report, "");
const say = (line) => {
  console.log(line);
  appendFileSync(report, line + "\n");
};
const step = "document.querySelector('.wizard .body')?.dataset.step";
const press = (s, sel) => s.eval(`document.querySelector(${JSON.stringify(sel)}).click()`);
const at = (s, name, ms = 15000) => until(s, `${step} === ${JSON.stringify(name)}`, `the ${name} step`, ms);

/** One launch to its first snapshot: MC_UI_READY_MS, then the app exits. */
function timedStart(dataDir) {
  return new Promise((resolve) => {
    const env = { ...process.env, MC_DATA_DIR: dataDir, MC_SELF_MEASURE: "1", MC_EXIT_AFTER_READY_MS: "2000" };
    const child = spawn(exe, [], { env, stdio: ["ignore", "pipe", "pipe"] });
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    const t = setTimeout(() => kill(child), 90000);
    child.on("exit", () => {
      clearTimeout(t);
      const m = out.match(/MC_UI_READY_MS=(\d+)/);
      resolve(m ? Number(m[1]) : null);
    });
  });
}

const stats = (xs) => {
  const v = xs.filter((x) => x !== null).sort((a, b) => a - b);
  if (!v.length) return "no readings";
  return `median ${v[Math.floor(v.length / 2)]} ms, min ${v[0]}, max ${v.at(-1)} (${v.join(", ")})`;
};

/** The app's process tree (without Mercury, its child, and what Mercury starts) and this run's Mercury, as one sample. */
function sample(appPid, dataDir) {
  const ps = `
$all = Get-CimInstance Win32_Process
$kids = @{}; foreach ($p in $all) { $k = [int]$p.ParentProcessId; if (-not $kids[$k]) { $kids[$k] = @() }; $kids[$k] += $p }
$tree = @(); $q = New-Object System.Collections.Queue; $all | Where-Object { $_.ProcessId -eq ${appPid} } | ForEach-Object { $q.Enqueue($_) }
while ($q.Count) { $p = $q.Dequeue(); if ($p.Name -eq 'mercury.exe') { continue }; $tree += $p; foreach ($c in $kids[[int]$p.ProcessId]) { $q.Enqueue($c) } }
$m = $all | Where-Object { $_.Name -eq 'mercury.exe' -and $_.CommandLine -like '*${dataDir.replace(/'/g, "''")}*' } | Select-Object -First 1
$cpu = { param($x) ([double]$x.KernelModeTime + [double]$x.UserModeTime) / 1e7 }
[string]::Format([Globalization.CultureInfo]::InvariantCulture, '{0}|{1:F1}|{2:F1}|{3:F2}|{4:F1}|{5:F1}|{6:F2}', $tree.Count,
  (($tree | Measure-Object PrivatePageCount -Sum).Sum / 1MB), (($tree | Measure-Object WorkingSetSize -Sum).Sum / 1MB),
  (($tree | ForEach-Object { & $cpu $_ }) | Measure-Object -Sum).Sum,
  ($m.PrivatePageCount / 1MB), ($m.WorkingSetSize / 1MB), ($(if ($m) { & $cpu $m } else { 0 })))`;
  const out = execFileSync("powershell", ["-NoProfile", "-Command", ps], { encoding: "utf8" }).trim();
  const [procs, priv, ws, cpu, mPriv, mWs, mCpu] = out.split("|").map(Number);
  return { procs, priv, ws, cpu, mPriv, mWs, mCpu };
}

// ---- 1. Cold starts.
const cold = [];
for (let i = 1; i <= 5; i++) {
  const dir = join(outDir, `cold-${i}`);
  rmSync(dir, { recursive: true, force: true });
  cold.push(await timedStart(dir));
  await sleep(2000);
}
say(`cold start (new data folder, opens on the setup guide): ${stats(cold)}`);

// ---- 2. A lab station through the guide.
const dataDir = join(outDir, "station");
rmSync(dataDir, { recursive: true, force: true });
const app = launch(exe, dataDir, port);
let s = await page(port, (t) => t.includes("Welcome to MercuryChat"), "the setup guide", 60000);
await s.eval(`(() => {
  window.__uiErrors = [];
  const keep = (x) => window.__uiErrors.push(String(x?.stack ?? x?.message ?? x).slice(0, 300));
  const err = console.error.bind(console);
  console.error = (...a) => { keep(a.join(" ")); err(...a); };
  addEventListener("error", (e) => keep(e.error ?? e.message));
  addEventListener("unhandledrejection", (e) => keep(e.reason));
})()`);
await at(s, "welcome");
await press(s, ".wizard .nav .next");
await at(s, "station");
await s.eval(setInput('.wizard input[name="callsign"]', CALL));
await press(s, ".wizard .nav .next");
await at(s, "modem");
await s.eval("document.querySelector('.wizard form.builtin details.advanced').open = true");
for (const [n, v] of Object.entries(PORTS)) await s.eval(setInput(`.wizard form.builtin input[name="${n}"]`, String(v)));
await press(s, ".wizard form.builtin button[type=submit]");
await at(s, "audio", 60000);
await press(s, ".wizard .nav .skip"); // no sound card: Mercury stays on null audio
await at(s, "rig");
await press(s, ".wizard .nav .skip"); // no radio
await at(s, "operate");
await s.eval("document.querySelector('.wizard input.op-receive-only').click()");
await press(s, ".wizard .nav .next");
// This computer exists from the version after 0.5.0-beta.3 on.
await until(s, `["computer", "done"].includes(${step})`, "This computer or Done");
if ((await s.eval(step)) === "computer") await press(s, ".wizard .nav .skip");
await at(s, "done");
await press(s, ".wizard .nav .finish");
await until(s, "!document.querySelector('.wizard') && !!document.querySelector('section.strip')", "Operate", 20000);
await sleep(10000); // Mercury starts on null audio
say(`station ${CALL}: built-in Mercury on ${PORTS.control}, no sound card, no radio, Receive only; modem "${await s.eval(pill)}"`);

// ---- 3. The long run.
const samples = join(outDir, "samples.csv");
writeFileSync(samples, "minute,app_procs,app_private_mb,app_ws_mb,app_cpu_s,mercury_private_mb,mercury_ws_mb,mercury_cpu_s\n");
const first = sample(app.pid, dataDir);
let last = first;
let peak = first;
const end = Date.now() + HOURS * 3600_000;
for (let minute = 0; ; minute++) {
  if (app.exitCode !== null) {
    say(`the app exited during the run (code ${app.exitCode}) at minute ${minute}`);
    break;
  }
  last = sample(app.pid, dataDir);
  if (last.priv > peak.priv) peak = last;
  appendFileSync(samples, `${minute},${last.procs},${last.priv},${last.ws},${last.cpu},${last.mPriv},${last.mWs},${last.mCpu}\n`);
  if (Date.now() >= end) break;
  await sleep(60_000);
}
const mins = HOURS * 60;
say(`long run: ${HOURS} h on Operate, sampled every minute (${samples})`);
say(`  app (mercurychat.exe + WebView2, ${last.procs} processes): private ${first.priv} -> ${last.priv} MB (peak ${peak.priv}), working set ${first.ws} -> ${last.ws} MB`);
say(`  app CPU: ${(last.cpu - first.cpu).toFixed(1)} s over ${mins} min (${((100 * (last.cpu - first.cpu)) / (mins * 60)).toFixed(2)}% of one core)`);
say(`  Mercury: private ${first.mPriv} -> ${last.mPriv} MB, working set ${first.mWs} -> ${last.mWs} MB, CPU ${(last.mCpu - first.mCpu).toFixed(1)} s`);
const errors = await s.eval("(window.__uiErrors ?? []).length").catch(() => "?");
say(`  window errors recorded: ${errors}`);
s.close();
kill(app);
await sleep(3000);

// ---- 4. Warm starts on the station.
const warm = [];
for (let i = 1; i <= 5; i++) {
  warm.push(await timedStart(dataDir));
  await sleep(3000);
}
say(`warm start (the lab station, built-in Mercury starting): ${stats(warm)}`);
say(existsSync(join(dataDir, "stations")) ? `data folder: ${dataDir}` : "");

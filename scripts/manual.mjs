// Build the user manual, manual/IonHamChat-manual.pdf: take its pictures from the real app
// (no radio, sound card or transmission), then print manual/manual.html with Microsoft Edge.
//
// Usage (Windows), from the repository's folder:
//   npm --prefix apps/desktop ci && npm --prefix apps/desktop run build
//   cargo build -p mercury-adapter --bins
//   cargo build -p mercurychat --features tauri/custom-protocol
//   node scripts/manual.mjs target/debug/mercurychat.exe [--version 1.2.3] [--no-shots]
//   --version    the version on the cover (default: the one in package.json)
//   --no-shots   use the pictures in target/manual/shots again, for a change to the text only
// It also writes manual/pictures, the same pictures smaller, for the manual inside the app: commit both.
import { spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { headingPages, render } from "../manual/render.mjs";
import { allShots, phoneShots, remoteRun, setupRun, simulatorRuns } from "../manual/shots.mjs";
import { manualParts, picture } from "../manual/source.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const read = (p) => readFileSync(join(root, p), "utf8");
const args = process.argv.slice(2);
const flag = (name) => (args.includes(name) ? args.splice(args.indexOf(name), 1).length > 0 : false);
const option = (name) => (args.includes(name) ? args.splice(args.indexOf(name), 2)[1] : undefined);
const noShots = flag("--no-shots");
const version = option("--version") ?? JSON.parse(read("package.json")).version;
const exe = args[0];
if (!exe && !noShots) {
  console.error("usage: node scripts/manual.mjs <mercurychat.exe> [--version x] [--no-shots]");
  process.exit(2);
}
const work = join(root, "target", "manual");
const shots = join(work, "shots");
mkdirSync(shots, { recursive: true });

/** Run one of the picture scripts; its output is shown when it ends. */
function run(script, listName, list, extra = {}) {
  const file = join(work, listName);
  writeFileSync(file, JSON.stringify(list));
  const child = spawn(process.execPath, [join(root, "scripts", script), resolve(exe), shots, file], { env: { ...process.env, ...extra } });
  let out = "";
  child.stdout.on("data", (d) => (out += d));
  child.stderr.on("data", (d) => (out += d));
  return new Promise((done, fail) => child.on("close", (code) => {
    console.log(out.trim());
    if (code === 0) done();
    else fail(new Error(`${script} (${listName}) failed`));
  }));
}

if (!noShots) {
  // The picture "sent" in the file window: one of the app's own screenshots.
  const photo = join(work, "shack.png");
  copyFileSync(join(root, "design", "screenshots", "operate-light.png"), photo);
  const runs = simulatorRuns(photo).map(({ env, ...list }, i) => run("screenshots.mjs", `run-${i}.json`, list, env));
  const ended = await Promise.allSettled([...runs, run("manual-setup-shots.mjs", "setup.json", setupRun), run("manual-remote-shots.mjs", "remote.json", remoteRun)]);
  const failed = ended.filter((r) => r.status === "rejected");
  if (failed.length) {
    for (const f of failed) console.error(f.reason.message);
    process.exit(1);
  }
}
/** Those taken here. */
const taken = allShots.filter((n) => !phoneShots.includes(n));
for (const name of taken) if (!existsSync(join(shots, `${name}.png`))) throw new Error(`no picture ${name}: run without --no-shots`);

const made = manualParts();
const parts = {
  ...made,
  values: { ...made.values, version, date: new Date().toLocaleDateString("en-GB", { month: "long", year: "numeric" }) },
  image: (name) => pathToFileURL(phoneShots.includes(name) ? picture(name) : join(shots, `${name}.png`)).href,
  css: read("manual/manual.css"),
  logo: read("apps/desktop/public/ionhamchat.svg").replace(/<\?xml[^>]*\?>/, ""),
};
const page = join(work, "manual.html");

/** The pictures for reading the manual inside the app: the same ones, at half their size (manual/pictures). */
async function savePictures(tab) {
  mkdirSync(dirname(picture("x")), { recursive: true });
  for (const name of taken) {
    const png = readFileSync(join(shots, `${name}.png`)).toString("base64");
    const webp = await tab.evaluate(async (png) => {
      const image = new Image();
      image.src = `data:image/png;base64,${png}`;
      await image.decode();
      const canvas = Object.assign(document.createElement("canvas"), { width: Math.round(image.width / 2), height: Math.round(image.height / 2) });
      const g = canvas.getContext("2d");
      g.imageSmoothingQuality = "high";
      g.drawImage(image, 0, 0, canvas.width, canvas.height);
      return canvas.toDataURL("image/webp", 0.82).split(",")[1];
    }, png);
    writeFileSync(picture(name), Buffer.from(webp, "base64"));
  }
}

const { chromium } = createRequire(join(root, "apps", "desktop", "package.json"))("playwright-core");
const browser = await chromium.launch({ channel: "msedge" });
try {
  const tab = await browser.newPage();
  const out = join(root, "manual", "IonHamChat-manual.pdf");
  const print = async (pages) => {
    writeFileSync(page, render({ ...parts, pages }));
    await tab.goto(pathToFileURL(page).href, { waitUntil: "load" });
    const broken = await tab.evaluate(() => [...document.images].filter((i) => !i.naturalWidth).map((i) => i.src));
    if (broken.length) throw new Error(`pictures that do not load: ${broken.join(", ")}`);
    return headingPages((await tab.pdf({ path: out, preferCSSPageSize: true, printBackground: true, tagged: true, outline: true })).toString("latin1"));
  };
  // Twice: the first print tells which page each heading is on, the second shows it in the contents.
  const pages = await print({});
  const again = await print(pages);
  if (!pages.c1 || JSON.stringify(pages) !== JSON.stringify(again)) throw new Error("the page numbers in the contents list are not right");
  if (!noShots) await savePictures(tab);
  console.log(`OK ${out} ${Math.round(statSync(out).size / 1024)} KB`);
} finally {
  await browser.close();
}

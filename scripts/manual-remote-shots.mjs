// The manual's pictures of remote access and the Band page, from the window with its core replaced
// (apps/desktop/scripts/help-fixture.html): no station, radio, second computer or network is involved.
// Run by scripts/manual.mjs, or by itself after `npm --prefix apps/desktop ci`:
//   node scripts/manual-remote-shots.mjs - <folder for the pictures> <list.json>
// BROWSER_PATH names another browser than Microsoft Edge.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const app = fileURLToPath(new URL("../apps/desktop/", import.meta.url));
const need = createRequire(join(app, "package.json"));
const { chromium } = need("playwright-core");
const { createServer } = await import(pathToFileURL(join(app, "node_modules/vite/dist/node/index.js")).href);
const [, out, list] = process.argv.slice(2);
const shots = JSON.parse(readFileSync(list, "utf8"));


const server = await createServer({ root: app, server: { port: 0, host: "127.0.0.1", hmr: false }, logLevel: "error" });
await server.listen();
const path = process.env.BROWSER_PATH;
const browser = await chromium.launch(path ? { executablePath: path } : { channel: "msedge" });
try {
  for (const s of shots) {
    const p = await browser.newPage({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, colorScheme: "light" });
    await p.goto(`${server.resolvedUrls.local[0]}scripts/help-fixture.html${s.query}&shots`);
    await p.waitForFunction(() => window.ready && document.querySelector(".rail"), null, { timeout: 30_000 });
    if (s.tab) {
      await p.click(".rail [data-rail=settings]");
      await p.click(`#tab-${s.tab}`);
    }
    if (s.band) {
      // Half a minute of the radio's spectrum.
      await p.click(".rail [data-rail=band]");
      await p.locator(".band-page .none").waitFor();
      await p.evaluate((dial) => { for (let i = 0; i < 150; i++) window.shell("mc://band", window.bandPicture(dial)); }, s.band);
    }
    await p.waitForTimeout(500);
    await (s.clip ? p.locator(s.clip).first() : p).screenshot({ path: resolve(out, `${s.name}.png`) });
    console.log(`OK ${s.name}`);
    await p.close();
  }
} finally {
  await browser.close();
  await server.close();
}

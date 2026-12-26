// The start-up splash is drawn from splash.html alone, before its script runs, and Splash.vue
// then takes over without a visible change: both must hold the same first picture.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const html = read("splash.html");
const vue = read("src/splash/Splash.vue");

test("the page holds the logo, the name and the bar without its script", () => {
  const app = html.slice(html.indexOf('<div id="app">'), html.indexOf("<script"));
  for (const part of ['<main class="splash">', 'src="/ionhamchat.svg"', "IonHamChat</b>", '<div class="bar"><i></i></div>']) {
    assert.ok(app.includes(part), part);
  }
});

test("the page links every stylesheet it is drawn with", () => {
  for (const file of ["tokens.css", "ui.css", "splash/splash.css"]) assert.ok(html.includes(`<link rel="stylesheet" href="/src/${file}" />`), file);
  assert.ok(!vue.includes("<style"), "styles in Splash.vue would come only with the script");
});

test("the component shows the same logo, at the same size", () => {
  const size = vue.match(/<AppLogo[^>]*:size="(\d+)"/)?.[1];
  assert.ok(size && html.includes(`width="${size}" height="${size}"`));
  for (const name of ["mark", "name", "status small muted", "bar"]) assert.ok(vue.includes(`class="${name}"`) && html.includes(`class="${name}"`), name);
});

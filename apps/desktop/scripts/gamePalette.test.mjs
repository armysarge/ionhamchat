// The game boards take every colour from the theme (scene.ts through palette.ts, the boards through var(--game-*)).
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { hexNumber, lightOf, mix } from "../src/games/palette.ts";
import { PRESETS } from "../src/themes/presets.ts";

const GAME = ["game-board", "game-square", "game-mark", "game-p1", "game-p2"];

test("a theme colour reads as a number; anything else gives the fallback", () => {
  assert.equal(hexNumber("#1d3447", 1), 0x1d3447);
  assert.equal(hexNumber(" #FFB35C ", 1), 0xffb35c);
  assert.equal(hexNumber("#fa0", 1), 0xffaa00);
  for (const bad of ["", "red", "#12345", "rgb(1,2,3)", "#1d344780"]) assert.equal(hexNumber(bad, 7), 7, bad);
});

test("mixing two colours", () => {
  assert.equal(mix(0x000000, 0xffffff, 0), 0x000000);
  assert.equal(mix(0x000000, 0xffffff, 1), 0xffffff);
  assert.equal(mix(0xff0000, 0x0000ff, 0.5), 0x800080);
});

test("every theme sets the game colours", () => {
  for (const p of PRESETS) for (const k of GAME) assert.match(p.tokens[k], /^#[0-9a-f]{6}$/i, `${p.id} ${k}`);
});

test("the 3D scene holds no colour of its own", () => {
  const scene = readFileSync(new URL("../src/games/scene.ts", import.meta.url), "utf8");
  assert.deepEqual(scene.match(/0x[0-9a-f]{6}\b/gi) ?? [], []);
});

test("the scene is lit by the theme's brighter colour: text on dark themes, the background on light ones", () => {
  assert.equal(lightOf({ text: 0xe8eff8, canvas: 0x0b1018 }), 0xe8eff8);
  assert.equal(lightOf({ text: 0x162235, canvas: 0xeef2f7 }), 0xeef2f7);
  assert.equal(lightOf({ text: 0xff0000, canvas: 0x060000 }), 0xff0000);
});

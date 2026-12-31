// The window may call only the commands that build.rs names and a capability
// file grants. One that is missing from either is refused in the real app only:
// the tests with a stand-in shell do not notice.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const root = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const block = (text, start, end) => {
  const from = text.indexOf(start);
  assert.ok(from >= 0, `no ${start}`);
  return text.slice(from + start.length, text.indexOf(end, from)).replace(/\/\/.*/g, "");
};
const sorted = (names) => [...new Set(names)].sort();

const handled = sorted(block(read("src-tauri/src/lib.rs"), "generate_handler![", "]").split(",").map((c) => c.trim().split("::").pop()).filter(Boolean));
const named = sorted([...block(read("src-tauri/build.rs"), ".commands(&[", "]").matchAll(/"(\w+)"/g)].map((m) => m[1]));
const granted = (file) => JSON.parse(read(`src-tauri/capabilities/${file}`)).permissions
  .filter((p) => p.startsWith("allow-")).map((p) => p.slice("allow-".length).replaceAll("-", "_"));

test("every command of the shell is on both lists that allow it", () => {
  assert.ok(handled.length > 40);
  assert.deepEqual(named, handled, "src-tauri/build.rs");
  assert.deepEqual(sorted(readdirSync(new URL("src-tauri/capabilities/", root)).flatMap(granted)), handled, "src-tauri/capabilities");
});

test("the main window may call every command its code calls", () => {
  const src = new URL("apps/desktop/src/", root);
  const called = sorted(readdirSync(src, { recursive: true }).filter((f) => /\.(ts|vue)$/.test(f) && !/splash/i.test(f))
    .flatMap((f) => [...readFileSync(new URL(f.replaceAll("\\", "/"), src), "utf8").matchAll(/\binvoke(?:<[^()]*>)?\(\s*"(\w+)"/g)].map((m) => m[1])));
  assert.ok(called.length > 20, called.join());
  const main = granted("default.json");
  assert.deepEqual(called.filter((c) => !main.includes(c)), []);
});

// Unit tests for src/spelling.ts: the word under the pointer, and which words
// get the red line. Run from the repo root: node --test apps/desktop/scripts/spelling.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { pieces, radioWord, wordAt } from "../src/spelling.ts";

test("the word at a place in the text, inside it or at its edges", () => {
  const text = "The recieved señall, don't";
  assert.deepEqual(wordAt(text, 6), { start: 4, end: 12, text: "recieved" });
  assert.equal(wordAt(text, 4).text, "recieved");
  assert.equal(wordAt(text, 19).text, "señall");
  assert.equal(wordAt(text, 23).text, "don't", "an apostrophe is part of the word");
  assert.equal(wordAt("a  b", 2), null, "between words");
  assert.equal(wordAt("", 0), null);
  assert.deepEqual(wordAt("😀 helo", 5), { start: 3, end: 7, text: "helo" }, "offsets count as in a string");
});

test("callsigns and Q codes are never misspelled", () => {
  for (const w of ["ZS6ABC", "zs6abc", "QTH", "RST", "73", "599"]) assert.ok(radioWord(w), w);
  for (const w of ["recieved", "Recieved", "I", "señall"]) assert.ok(!radioWord(w), w);
});

test("misspelled words are marked, and the pieces make up the text", () => {
  const text = "Good mornning, ZS6ABC is verry strong";
  const errors = [{ start: 25, length: 5 }, { start: 5, length: 8 }, { start: 15, length: 6 }];
  const p = pieces(text, errors, null);
  assert.deepEqual(p.filter((x) => x.bad).map((x) => x.text), ["mornning", "verry"]);
  assert.equal(p.map((x) => x.text).join(""), text);
});

test("the word being typed is not marked until it is finished", () => {
  const errors = [{ start: 5, length: 5 }];
  assert.ok(!pieces("Good morni", errors, 10).some((x) => x.bad));
  assert.ok(pieces("Good morni ", errors, 11).some((x) => x.bad), "a space finishes it");
  assert.ok(pieces("Good morni", errors, null).some((x) => x.bad), "so does leaving it");
});

test("an answer that does not fit the text is ignored", () => {
  assert.deepEqual(pieces("abc", [{ start: 2, length: 9 }, { start: 1, length: 0 }], null), [{ text: "abc", bad: false }]);
  assert.deepEqual(pieces("", [], null), []);
});

// What the page draws exists: a missing picture shows nothing, without an error.
"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const ui = path.join(__dirname, "..");
const read = f => fs.readFileSync(path.join(ui, f), "utf8");
const html = read("index.html"), app = read("app.js"), css = read("app.css");

test("every icon the page asks for is drawn, and every drawn icon is used", () => {
  const drawn = [...html.matchAll(/<symbol id="i-([a-z]+)"/g)].map(m => m[1]);
  const asked = [...html.matchAll(/href="#i-([a-z]+)"/g), ...app.matchAll(/\bicon\("([a-z]+)"\)/g), ...app.matchAll(/#i-([a-z]+)/g)].map(m => m[1]);
  assert.ok(asked.length > 20);
  assert.deepEqual(asked.filter(n => !drawn.includes(n)), []);
  assert.deepEqual(drawn.filter(n => !asked.includes(n)), []);
});

test("every picture of the styles is in the page's folder", () => {
  const files = [...css.matchAll(/url\(([^)]+)\)/g)].map(m => m[1]);
  assert.ok(files.length > 0);
  for (const f of files) assert.ok(fs.existsSync(path.join(ui, f)), f);
});

test("every colour the styles use is defined, in the light and in the dark", () => {
  const names = s => new Set([...s.matchAll(/--([\w-]+):/g)].map(m => m[1]));
  const dark = css.indexOf("@media (prefers-color-scheme:dark)");
  const light = names(css.slice(0, dark));
  const used = new Set([...css.matchAll(/var\(--([\w-]+)\)/g)].map(m => m[1]));
  assert.deepEqual([...used].filter(n => !light.has(n)), []);
  // only the two corner sizes are the same in both
  const night = names(css.slice(dark, css.indexOf("}}", dark)));
  assert.deepEqual([...light].filter(n => !night.has(n)).sort(), ["r", "r-s"]);
});

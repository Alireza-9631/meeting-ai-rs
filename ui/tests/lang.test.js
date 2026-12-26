// node --test ui/tests
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const L = require("../lang.js");

const read = f => fs.readFileSync(path.join(__dirname, "..", f), "utf8").replace(/\r\n/g, "\n");
const app = read("app.js");
const html = read("index.html");

// The strings of a script, without its comments and regular expressions.
const literals = s => {
  const out = [];
  const token = /\/\/[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|(?<=[(,=]\s*)\/(?:\\.|\[(?:\\.|[^\]\n])*\]|[^/\n\\])+\/[a-z]*/g;
  for (const [x] of s.matchAll(token)) if (x[0] === '"') out.push(JSON.parse(x));
  return out;
};
const words = s => /\p{L}{2}/u.test(s);
const french = s => /[éèêàâçùûôîïœÉÀÊ«»…]|(^| )(le|la|les|un|une|des|du|et|est|sur|pas)( |$)/.test(s);

// The texts index.html shows.
const shown = () => {
  const body = html.slice(html.indexOf("<body>")).replace(/<svg class="sprite"[\s\S]*?<\/svg>\n\n/, "");
  const own = body.replace(/<([a-z0-9]+)[^>]*\sdata-en="[^"]*"[^>]*>[^<]*<\/\1>/g, "");
  const text = s => s.replace(/&amp;/g, "&").trim();
  return [...own.matchAll(/>([^<]+)</g)].map(m => text(m[1]))
    .concat([...body.matchAll(/\s(?:placeholder|aria-label|title)="([^"]+)"/g)].map(m => text(m[1])))
    .filter(s => (words(s) || s.includes("×")) && s !== "Meeting AI");
};

test("every text of index.html has its English", () => {
  const list = shown();
  assert.ok(list.length > 150, "texts found: " + list.length);
  assert.deepEqual(list.filter(s => !L.has(s)), []);
});

test("every text of app.js has its English", () => {
  const list = literals(app);
  assert.ok(list.filter(L.has).length > 200);
  assert.deepEqual(list.filter(s => french(s) && !L.has(s)), []);
  // what is asked for by name is there too, French-looking or not
  const asked = [...app.matchAll(/\btr\(("(?:\\.|[^"\\])*")/g)].map(m => JSON.parse(m[1]));
  assert.deepEqual(asked.filter(s => !L.has(s)), []);
});

test("a French text of app.js is always translated on its way to the screen", () => {
  // the tables give their text to tr() where they are used
  const code = app.replace(/ {2}const (TAGS|ERR|FIELDS) = \{[\s\S]*?\};\n/g, "");
  const bare = [...code.matchAll(/(.{0,14})("(?:\\.|[^"\\\n])*")/g)]
    .filter(m => french(JSON.parse(m[2])) && !/(\btr|\bmany)\([^()]*$/.test(m[1]));
  // the second texts of many(…) and of tr(a ? x : y)
  const lines = code.split("\n");
  const left = bare.filter(m => {
    const at = code.slice(0, m.index).split("\n").length - 1;
    return !/\b(tr|many)\(/.test(lines.slice(Math.max(0, at - 2), at + 1).join("\n")) && !lines[at].trim().startsWith("//");
  });
  assert.deepEqual(left.map(m => m[2]), []);
});

test("no English is left over, and the blanks are the same", () => {
  const presets = ["Compte-rendu complet", "Résumé court (10 lignes)", "Actions uniquement", "Décisions & risques", "Traduction anglaise", "Q/R technique"];
  const used = new Set([...literals(app), ...shown(), ...presets]);
  assert.deepEqual(Object.keys(L.EN).filter(k => !used.has(k)), []);
  const blanks = s => [...new Set(s.match(/\{\d\}/g))].sort().join();
  for (const [fr, en] of Object.entries(L.EN)) {
    assert.equal(blanks(en), blanks(fr), fr);
    assert.ok(en && en.trim() === en === (fr.trim() === fr) || fr === " : ", fr);
    assert.ok(fr === "Français" || !french(en.replace(/…/g, "")), en);
  }
});

test("filling in, plurals, another language for a moment", () => {
  assert.equal(L.t("Étape {0} sur {1}", 2, 4), "Étape 2 sur 4");
  assert.equal(L.many(0, "{0} réunion", "{0} réunions"), "0 réunion");
  assert.equal(L.many(2, "{0} réunion", "{0} réunions"), "2 réunions");
  assert.equal(L.within("en", () => L.t("Accueil")), "Home");
  assert.equal(L.code(), "fr", "back to French");
  L.set("en");
  assert.equal(L.t("Étape {0} sur {1}", 2, 4), "Step 2 of 4");
  assert.equal(L.many(0, "{0} réunion", "{0} réunions"), "0 meetings");
  assert.equal(L.many(1, "{0} réunion", "{0} réunions"), "1 meeting");
  // what the user typed is not a pattern
  assert.equal(L.t("Copier : {0}", "$& {0}"), "Copy: $& {0}");
  assert.throws(() => L.within("fr", () => { throw new Error("x"); }));
  assert.equal(L.code(), "en", "back even after an error");
  L.set("fr");
});

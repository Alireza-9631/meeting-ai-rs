// node --test ui/tests
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { parse, inline, plain } = require("../markdown.js");

const T = s => ({ t: "text", s });

test("inline marks", () => {
  assert.deepEqual(inline("a **b** c"), [T("a "), { t: "b", s: [T("b")] }, T(" c")]);
  assert.deepEqual(inline("__b__"), [{ t: "b", s: [T("b")] }]);
  assert.deepEqual(inline("*i* and _i_"), [{ t: "i", s: [T("i")] }, T(" and "), { t: "i", s: [T("i")] }]);
  assert.deepEqual(inline("`x **y**`"), [{ t: "code", s: "x **y**" }]);
  assert.deepEqual(inline("**a *b* c**"), [{ t: "b", s: [T("a "), { t: "i", s: [T("b")] }, T(" c")] }]);
});

test("unclosed or loose marks stay as text", () => {
  for (const s of ["**open", "a * b * c", "2 * 3", "file_name_here", "`", "**", "_", "* item", "a `` b", "*a * b"]) {
    assert.deepEqual(inline(s), [T(s)], s);
  }
  assert.deepEqual(inline(""), []);
});

test("the model's text never carries markup", () => {
  const evil = "<img src=x onerror=alert(1)> **<b>x</b>**";
  const flat = JSON.stringify(parse(evil));
  assert.ok(flat.includes("<img src=x onerror=alert(1)>"), "kept as text, not dropped or parsed");
  assert.deepEqual(Object.keys(parse(evil)[0]), ["type", "lines"]);
});

test("headings, paragraphs, rules", () => {
  const b = parse("# Titre\n\nUne ligne\nla suite\n\n---\n#### Petit ##\n####### pas un titre");
  assert.deepEqual(b.map(x => x.type), ["h", "p", "hr", "h", "p"]);
  assert.equal(b[0].level, 1);
  assert.deepEqual(b[0].s, [T("Titre")]);
  assert.deepEqual(b[1].lines, [[T("Une ligne")], [T("la suite")]]);
  assert.equal(b[3].level, 4);
  assert.deepEqual(b[3].s, [T("Petit")]);
  assert.deepEqual(b[4].lines, [[T("####### pas un titre")]]);
  assert.deepEqual(parse("#sans espace")[0].type, "p");
  for (const r of ["***", "___", "- - -", " ---  "]) assert.equal(parse(r)[0].type, "hr", r);
  assert.equal(parse("--")[0].type, "p");
  // deeper headings are shown at the smallest size
  assert.equal(parse("###### Six")[0].level, 4);
});

test("lists: bullets, numbers, nesting, boxes, continued lines", () => {
  const b = parse("- un\n* deux\n  - sous\n    suite\n+ trois\n\n3. a\n4) b\n- [ ] faire\n- [x] fait");
  assert.deepEqual(b.map(x => x.type), ["ul", "ol", "ul"]);
  assert.deepEqual(b[0].items.map(i => i.depth), [0, 0, 1, 0]);
  assert.deepEqual(b[0].items[2].s, [T("sous"), T(" "), T("suite")]);
  assert.equal(b[1].start, 3);
  assert.deepEqual(b[1].items.map(i => i.s), [[T("a")], [T("b")]]);
  assert.deepEqual(b[2].items.map(i => i.done), [false, true]);
  assert.equal(parse("- [X] fait")[0].items[0].done, true);
  assert.deepEqual(b[2].items[0].s, [T("faire")]);
  assert.deepEqual(parse("• puce")[0].type, "ul");
  // a nested list of the other kind stays in its list
  const mixed = parse("1. a\n   - b");
  assert.deepEqual(mixed.map(x => x.type), ["ol"]);
  assert.deepEqual(mixed[0].items.map(i => [i.kind, i.depth]), [["ol", 0], ["ul", 1]]);
  // a paragraph after a list
  assert.deepEqual(parse("- a\nTexte").map(x => x.type), ["ul", "p"]);
});

test("tables", () => {
  const b = parse("| Tâche | Qui |\n| :--- | ---: |\n| **A** | Nicolas |\n| B |\nFin");
  assert.deepEqual(b.map(x => x.type), ["table", "p"]);
  assert.deepEqual(b[0].head, [[T("Tâche")], [T("Qui")]]);
  assert.deepEqual(b[0].rows, [[[{ t: "b", s: [T("A")] }], [T("Nicolas")]], [[T("B")]]]);
  // without the line of dashes it is not a table
  assert.equal(parse("| a | b |\n| c | d |")[0].type, "p");
});

test("quotes and Windows line ends", () => {
  const b = parse("> dit\r\nfin");
  assert.deepEqual(b.map(x => x.type), ["quote", "p"]);
  assert.deepEqual(b[0].s, [T("dit")]);
  assert.deepEqual(parse(null), []);
  assert.deepEqual(parse("\n \n"), []);
});

test("plain text for a chat", () => {
  const md = "## Décisions\n\nLe **budget** de\n*mars*\n\n---\n3. a\n   - b\n   - c\n4. d\n\n1. x\n   1. y\n2. z\n   1. w\n\n- [x] fait\n\n| Qui | Quoi |\n|---|---|\n| Zoé | `plan` |";
  assert.equal(plain(md), "Décisions\n\nLe budget de\nmars\n\n3. a\n  - b\n  - c\n4. d\n\n1. x\n  1. y\n2. z\n  1. w\n\n☑ fait\n\nQui | Quoi\nZoé | plan");
  assert.equal(plain(""), "");
});

test("the page scripts can be read", () => {
  const { readFileSync } = require("node:fs");
  const { Script } = require("node:vm");
  for (const f of ["app.js", "bridge.js", "markdown.js"]) {
    new Script(readFileSync(require("node:path").join(__dirname, "..", f), "utf8"), { filename: f });
  }
});

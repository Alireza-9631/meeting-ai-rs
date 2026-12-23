// The minutes, readable: the Markdown the summary model writes (headings,
// lists, tables, bold, italics, code) shown as page elements. Only
// createElement and textContent: the model's text never becomes HTML.
// parse() is plain data (tested with node); render() builds the elements.
(function (root) {
  "use strict";

  // -------------------------------------------------------------- inline

  // **bold**, __bold__, *italics*, _italics_, `code`; the rest is text.
  // Unclosed marks stay as written.
  function inline(s) {
    const out = [];
    let text = "";
    const flush = () => { if (text) { out.push({ t: "text", s: text }); text = ""; } };
    let i = 0;
    while (i < s.length) {
      const c = s[i];
      if (c === "`") {
        const end = s.indexOf("`", i + 1);
        if (end > i + 1) { flush(); out.push({ t: "code", s: s.slice(i + 1, end) }); i = end + 1; continue; }
      }
      if ((c === "*" || c === "_") && s[i + 1] === c) {
        const end = s.indexOf(c + c, i + 2);
        if (end > i + 2) { flush(); out.push({ t: "b", s: inline(s.slice(i + 2, end)) }); i = end + 2; continue; }
      }
      if (c === "*" || c === "_") {
        // _ inside a word (snake_case, file_name) is text
        const word = c === "_" && /\w/.test(s[i - 1] || "");
        const end = s.indexOf(c, i + 1);
        if (!word && end > i + 1 && s[i + 1] !== " " && s[end - 1] !== " ") {
          flush(); out.push({ t: "i", s: inline(s.slice(i + 1, end)) }); i = end + 1; continue;
        }
      }
      text += c;
      i++;
    }
    flush();
    return out;
  }

  // -------------------------------------------------------------- blocks

  const HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
  const BULLET = /^(\s*)[-*+•]\s+(.*)$/;
  const NUMBER = /^(\s*)(\d{1,3})[.)]\s+(.*)$/;
  const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
  const ROW = /^\s*\|.*\|\s*$/;
  const SEP = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;

  function cells(line) {
    let s = line.trim();
    if (s.startsWith("|")) s = s.slice(1);
    if (s.endsWith("|")) s = s.slice(0, -1);
    return s.split("|").map(c => inline(c.trim()));
  }

  // A list item: a box ("[ ]" or "[x]") at the start becomes `done`.
  function item(text, depth, kind) {
    const box = /^\[([ xX])\]\s+(.*)$/.exec(text);
    if (box) return { depth, kind, done: box[1] !== " ", s: inline(box[2]) };
    return { depth, kind, s: inline(text) };
  }

  function parse(text) {
    const lines = String(text || "").replace(/\r\n?/g, "\n").split("\n");
    const blocks = [];
    let para = null;
    let list = null;
    const end = () => { para = null; list = null; };
    for (let n = 0; n < lines.length; n++) {
      const line = lines[n];
      if (!line.trim()) { end(); continue; }
      let m;
      if ((m = HEADING.exec(line))) {
        end();
        blocks.push({ type: "h", level: Math.min(m[1].length, 4), s: inline(m[2]) });
        continue;
      }
      if (RULE.test(line)) {
        end();
        blocks.push({ type: "hr" });
        continue;
      }
      if (ROW.test(line) && n + 1 < lines.length && SEP.test(lines[n + 1])) {
        end();
        const table = { type: "table", head: cells(line), rows: [] };
        n += 1;
        while (n + 1 < lines.length && ROW.test(lines[n + 1])) {
          n += 1;
          table.rows.push(cells(lines[n]));
        }
        blocks.push(table);
        continue;
      }
      const b = BULLET.exec(line);
      const o = b ? null : NUMBER.exec(line);
      if (b || o) {
        const kind = b ? "ul" : "ol";
        const depth = Math.min(Math.floor((b ? b[1] : o[1]).replace(/\t/g, "  ").length / 2), 3);
        if (!list || (list.type !== kind && depth === 0)) {
          para = null;
          list = { type: kind, items: [] };
          if (o) list.start = +o[2];
          blocks.push(list);
        }
        list.items.push(item(b ? b[2] : o[3], depth, kind));
        continue;
      }
      if (line.startsWith(">")) {
        end();
        blocks.push({ type: "quote", s: inline(line.replace(/^>\s?/, "")) });
        continue;
      }
      // a line under a list item goes on with it; otherwise a paragraph
      if (list && /^\s+/.test(line)) {
        const last = list.items[list.items.length - 1];
        last.s = last.s.concat([{ t: "text", s: " " }], inline(line.trim()));
        continue;
      }
      list = null;
      if (para) para.lines.push(inline(line.trim()));
      else { para = { type: "p", lines: [inline(line.trim())] }; blocks.push(para); }
    }
    return blocks;
  }

  // -------------------------------------------------------------- render

  function spans(doc, parts, into) {
    for (const p of parts) {
      if (p.t === "text") into.appendChild(doc.createTextNode(p.s));
      else {
        const el = doc.createElement(p.t === "b" ? "strong" : p.t === "i" ? "em" : "code");
        if (p.t === "code") el.textContent = p.s; else spans(doc, p.s, el);
        into.appendChild(el);
      }
    }
    return into;
  }

  function render(text, doc) {
    doc = doc || root.document;
    const frag = doc.createDocumentFragment();
    for (const b of parse(text)) {
      if (b.type === "h") frag.appendChild(spans(doc, b.s, doc.createElement("h" + (b.level + 2))));
      else if (b.type === "hr") frag.appendChild(doc.createElement("hr"));
      else if (b.type === "quote") frag.appendChild(spans(doc, b.s, doc.createElement("blockquote")));
      else if (b.type === "p") {
        const p = doc.createElement("p");
        b.lines.forEach((l, i) => { if (i) p.appendChild(doc.createElement("br")); spans(doc, l, p); });
        frag.appendChild(p);
      } else if (b.type === "table") {
        const wrap = doc.createElement("div");
        wrap.className = "md-table";
        const t = doc.createElement("table");
        const tr = doc.createElement("tr");
        for (const c of b.head) tr.appendChild(spans(doc, c, doc.createElement("th")));
        const thead = doc.createElement("thead");
        thead.appendChild(tr);
        t.appendChild(thead);
        const tbody = doc.createElement("tbody");
        for (const row of b.rows) {
          const r = doc.createElement("tr");
          for (let i = 0; i < Math.max(row.length, b.head.length); i++) {
            r.appendChild(spans(doc, row[i] || [], doc.createElement("td")));
          }
          tbody.appendChild(r);
        }
        t.appendChild(tbody);
        wrap.appendChild(t);
        frag.appendChild(wrap);
      } else {
        // nested items: a list inside the previous item
        const top = doc.createElement(b.type);
        if (b.start && b.start !== 1) top.start = b.start;
        const stack = [top];
        let lastLi = null;
        for (const it of b.items) {
          while (stack.length - 1 < it.depth && lastLi) {
            const sub = doc.createElement(it.kind);
            lastLi.appendChild(sub);
            stack.push(sub);
          }
          while (stack.length - 1 > it.depth) stack.pop();
          const li = doc.createElement("li");
          if (it.done !== undefined) {
            li.className = it.done ? "task done" : "task";
            li.appendChild(doc.createTextNode(it.done ? "☑ " : "☐ "));
          }
          spans(doc, it.s, li);
          stack[stack.length - 1].appendChild(li);
          lastLi = li;
        }
        frag.appendChild(top);
      }
    }
    return frag;
  }

  // -------------------------------------------------------------- plain

  const flat = parts => parts.map(p => typeof p.s === "string" ? p.s : flat(p.s)).join("");

  // The same without marks, for programs that take only text (a chat).
  function plain(text) {
    const out = [];
    for (const b of parse(text)) {
      if (b.type === "h" || b.type === "quote") out.push(flat(b.s));
      else if (b.type === "p") out.push(b.lines.map(flat).join("\n"));
      else if (b.type === "table") out.push([b.head, ...b.rows].map(r => r.map(flat).join(" | ")).join("\n"));
      else if (b.type !== "hr") {
        const next = [];
        out.push(b.items.map(it => {
          next.length = Math.min(next.length, it.depth + 1);
          let mark = it.done === undefined ? "- " : it.done ? "☑ " : "☐ ";
          if (it.kind === "ol") {
            const n = next[it.depth] || (it.depth === 0 && b.start) || 1;
            next[it.depth] = n + 1;
            mark = n + ". ";
          }
          return "  ".repeat(it.depth) + mark + flat(it.s);
        }).join("\n"));
      }
    }
    return out.join("\n\n");
  }

  const api = { parse, inline, render, plain };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.Markdown = api;
})(this);

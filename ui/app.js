"use strict";
// Règle de sécurité : aucun HTML n'est construit à partir d'une chaîne.
// Titres, transcriptions et comptes-rendus passent toujours par textContent.
(() => {
  const { t: tr, many } = Lang;
  const $ = id => document.getElementById(id);
  const BARS = 40;
  const S = { page: "home", phase: "idle", meetings: [], meeting: null,
              paused: false, marks: 0, stages: {}, gate: null, dialog: null };
  let api = null;

  const el = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined) n.textContent = text;
    return n;
  };
  const icon = name => {
    const ns = "http://www.w3.org/2000/svg";
    const s = document.createElementNS(ns, "svg");
    const u = document.createElementNS(ns, "use");
    u.setAttribute("href", "#i-" + name);
    s.append(u);
    return s;
  };
  const show = (id, on) => { $(id).hidden = !on; };
  const clock = s => [s / 3600, s % 3600 / 60, s % 60]
    .map(v => String(Math.floor(v)).padStart(2, "0")).join(":");
  const setText = (id, t) => { if ($(id).textContent !== t) $(id).textContent = t; };

  // Un appel en échec ne doit jamais laisser la page muette.
  async function call(name, ...args) {
    try {
      return await api[name](...args);
    } catch (e) {
      console.error(name, e);
      if (name !== "poll") toast(tr("Cette action a échoué. Réessayez."), "err");
      return null;
    }
  }

  function toast(text, kind) {
    const t = el("div", "toast " + (kind || ""), text);
    $("toasts").append(t);
    while ($("toasts").children.length > 4) $("toasts").firstChild.remove();
    setTimeout(() => t.remove(), kind === "err" ? 8000 : 4000);
  }

  // ------------------------------------------------------------ dialogue
  function ask(title, text, yes, no, then) {
    $("askTitle").textContent = title;
    $("askText").textContent = text;
    $("askYes").textContent = yes;
    $("askNo").textContent = no;
    S.dialog = then;
    if (!$("ask").open) $("ask").showModal();
  }
  function answered(value) {
    const then = S.dialog;
    S.dialog = null;
    if ($("ask").open) $("ask").close();
    if (then) then(value);
  }
  function showGate(q) {
    if (q === S.gate) return;
    S.gate = q;
    if (q === null) {
      if (S.dialog === gateAnswer) answered(undefined);
      return;
    }
    const asr = q.startsWith("①");
    ask(asr ? tr("Enregistrement terminé") : tr("Transcription terminée"),
        asr ? tr("Lancer la transcription maintenant ?")
            : tr("Rédiger le compte-rendu maintenant ?"),
        asr ? tr("Transcrire") : tr("Rédiger"), tr("Plus tard"), gateAnswer);
  }
  function gateAnswer(v) {
    if (v === undefined) return;
    S.gate = null;
    call("answer", v === true);
  }

  // ---------------------------------------------------------- navigation
  function go(page, sure) {
    if (S.page === "settings" && page !== "settings" && !sure && setDirty()) {
      return ask(tr("Abandonner les modifications ?"),
        tr("Les réglages modifiés ne sont pas enregistrés."), tr("Abandonner"), tr("Continuer"),
        ok => { if (ok) go(page, true); });
    }
    if (S.page === "meeting" && page !== "meeting") {
      if (!sure && dirty()) {
        return ask(tr("Abandonner les modifications ?"),
          tr("Le texte modifié n'est pas enregistré."), tr("Abandonner"), tr("Continuer"),
          ok => { if (ok) go(page, true); });
      }
      E.text = E.summary = false;
      pauseAudio();
    }
    S.page = page;
    for (const p of ["home", "record", "actions", "meeting", "settings", "welcome"]) show(p, p === page);
    for (const b of document.querySelectorAll(".nav")) {
      if (b.dataset.go === page) b.setAttribute("aria-current", "page");
      else b.removeAttribute("aria-current");
    }
    document.querySelector("main").scrollTop = 0;
    if (page === "home") loadMeetings();
    if (page === "record" && S.phase === "idle") { fillTemplates("rTemplate", $("rTemplate").value); loadCalendar(); }
    if (page === "actions") loadActions();
    if (page === "settings") openSettings();
    if (page === "welcome") wizStep(W.step);
  }

  // ------------------------------------------------------------- accueil
  const TAGS = { recorded: "À transcrire", transcribed: "À résumer",
                 summarized: "Compte-rendu prêt", interrupted: "À reprendre",
                 working: "En cours", recording: "En cours" };
  const locale = () => Lang.code() === "en" ? "en-GB" : "fr-FR";
  const DAY = { weekday: "long", day: "numeric", month: "long", year: "numeric" };
  const HOUR = { hour: "2-digit", minute: "2-digit" };
  // only: {} for the day alone
  const when = (ts, only = HOUR) => {
    const m = /^(\d{4})-(\d\d)-(\d\d)_(\d\d)-(\d\d)/.exec(ts);
    if (!m) return ts;
    return new Date(+m[1], m[2] - 1, +m[3], +m[4], +m[5]).toLocaleString(locale(), { ...DAY, ...only });
  };
  const nameOf = m => m.title || tr("Réunion du {0}", when(m.ts, {}));
  const comma = n => Lang.code() === "en" ? n : n.replace(".", ",");
  const size = n => n >= 1e6 ? tr("{0} Mo", comma((n / 1e6).toFixed(1)))
                             : tr("{0} Ko", Math.max(1, Math.round(n / 1e3)));
  // the day and the month, before the title
  function dateTile(ts) {
    const m = /^(\d{4})-(\d\d)-(\d\d)/.exec(ts);
    if (!m) return icon("file");
    const d = el("span", "date");
    d.setAttribute("aria-hidden", "true");
    d.append(el("i", "", new Date(+m[1], m[2] - 1, +m[3]).toLocaleString(locale(), { month: "short" })), el("b", "", String(+m[3])));
    return d;
  }
  function details(m) {
    // sans titre, la date est déjà dans le nom
    const p = [m.title ? when(m.ts) : m.ts.split("_")[1] ? m.ts.split("_")[1].slice(0, 5).replace("-", ":") : m.ts];
    if (m.minutes >= 1 && !m.title) p.push(Math.round(m.minutes) + " min");
    if (m.size) p.push(size(m.size));
    if (m.marks) p.push(many(m.marks, "{0} moment marqué", "{0} moments marqués"));
    return p.join(" · ");
  }

  async function loadMeetings() {
    const list = await call("meetings");
    if (list) { S.meetings = list; R.q = null; searchSoon(0); drawLabels(); drawMeetings(); drawAll(); }
  }
  // Dossiers : un nom libre par réunion, pour trier (client, projet).
  function drawLabels() {
    const names = [...new Set(S.meetings.map(m => m.label).filter(Boolean))].sort((a, b) => a.localeCompare(b, Lang.code()));
    const opt = (v, t) => { const o = el("option", "", t); o.value = v; return o; };
    $("labels").replaceChildren(...names.map(n => opt(n, n)));
    const was = $("label").value;
    $("label").replaceChildren(opt("", tr("Tous les dossiers")), ...names.map(n => opt(n, n)));
    $("label").value = names.includes(was) ? was : "";
    show("labelRow", names.length > 0);
  }
  // Question à toutes les réunions, ou à celles du dossier choisi.
  const H = { wait: false, list: [] };
  async function askAll() {
    const q = $("hText").value.trim();
    if (!q || S.phase !== "idle" || H.wait) return;
    H.wait = true;
    drawAll();
    if (await call("question_all", q, $("label").value)) return;
    H.wait = false;
    drawAll();
  }
  async function prepareNext() {
    if (S.phase !== "idle" || H.wait) return;
    H.wait = true;
    drawAll();
    if (await call("prepare", $("label").value)) return;
    H.wait = false;
    drawAll();
  }
  function gotAll(d) {
    H.list.unshift(d);
    if ($("hText").value.trim() === d.question) $("hText").value = "";
    drawAll();
  }
  function drawAll() {
    const label = $("label").value;
    show("hForm", S.meetings.some(m => m.has_text || m.has_minutes));
    $("hText").placeholder = label ? tr("Poser une question aux réunions du dossier « {0} »", label)
      : tr("Poser une question à toutes vos réunions");
    $("hSend").disabled = S.phase !== "idle" || H.wait;
    $("hText").readOnly = H.wait;
    show("prep", !!label && S.meetings.some(m => m.label === label && m.has_minutes));
    $("prep").disabled = $("hSend").disabled;
    show("hStop", H.wait);
    show("hWait", H.wait);
    if (!H.wait) show("hCard", false);
    $("hList").replaceChildren(...H.list.map(d => {
      const known = new Map(S.meetings.map(m => [m.id, m]));
      const link = c => {
        const m = known.get(c.id);
        if (!m) return tr("[réunion supprimée]");
        const b = el("button", "at", shortName(m) + (c.start === null ? "" : " · " + mmss(c.start)));
        b.addEventListener("click", async () => { await openMeeting(c.id); if (c.start !== null) showAt(c.start); });
        return b;
      };
      const read = d.prepared ? tr(d.read > 1
          ? "D'après les {1} derniers comptes-rendus du dossier « {0} ». Les tâches sont celles de la page Actions."
          : "D'après le dernier compte-rendu du dossier « {0} ». Les tâches sont celles de la page Actions.", d.label, d.read)
        : (d.read < d.of ? tr("Réponse d'après {0} réunions sur {1}, les plus proches de la question", d.read, d.of)
        : d.of > 1 ? tr("Réponse d'après les {0} réunions", d.of) : tr("Réponse d'après une réunion"))
          + (d.label ? tr(" du dossier « {0} »", d.label) : "") + ".";
      return replyBox(d, () => { H.list = H.list.filter(o => o !== d); drawAll(); },
        t => linkLines(t, n => n in d.cited ? link(d.cited[n]) : null), read);
    }));
  }
  const shortName = m => {
    const d = /^\d{4}-(\d\d)-(\d\d)_(\d\d)-(\d\d)/.exec(m.ts);
    return m.title || (d ? tr("{0} à {1}", Lang.code() === "en" ? when(m.ts, {}).split(" ").slice(1, 3).join(" ") : d[2] + "/" + d[1], d[3] + ":" + d[4]) : nameOf(m));
  };
  // Recherche dans les paroles et les comptes-rendus : R est la dernière
  // réponse, pour la recherche R.q.
  const R = { q: null, words: [], by: new Map(), timer: 0 };
  function searchSoon(ms) {
    clearTimeout(R.timer);
    const q = $("q").value.trim();
    if (q.length > 1 && q !== R.q) R.timer = setTimeout(async () => {
      const r = await call("search", q) || { words: [], meetings: [] };
      if (q !== $("q").value.trim()) return;       // la suite a été tapée
      Object.assign(R, { q, words: r.words, by: new Map(r.meetings.map(m => [m.id, m])) });
      drawMeetings();
    }, ms);
  }
  function drawHits(m, hit) {
    const ul = el("ul", "hits");
    for (const p of hit.passages) {
      const b = el("button", "hit");
      b.append(el("b", "", p.line === null ? tr("Compte-rendu : ") : mmss(p.start) + " " + p.speaker + tr(" : ")),
        ...p.text.map(([t, on]) => on ? el("mark", "", t) : t));
      b.addEventListener("click", () => openMeeting(m.id, p.line));
      const li = el("li");
      li.append(b);
      ul.append(li);
    }
    if (hit.more) ul.append(el("li", "sub", many(hit.more, "{0} autre passage", "{0} autres passages")));
    return ul;
  }
  function drawMeetings() {
    const plain = s => s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "");
    const typed = $("q").value.trim();
    const q = plain(typed);
    const known = typed === R.q;                  // la réponse est là
    const inside = m => {
      const hit = known && R.by.get(m.id);
      const head = plain(nameOf(m) + " " + when(m.ts));
      return hit && R.words.every((w, i) => hit.has[i] || head.includes(w)) ? hit : null;
    };
    const label = $("label").value;
    const found = S.meetings.filter(m => (!label || m.label === label)
      && (plain(nameOf(m) + " " + details(m)).includes(q) || inside(m)));
    const n = S.meetings.length;
    setText("count", n ? many(n, "{0} réunion", "{0} réunions") : "");
    show("q", n > 0);
    const broken = S.meetings.filter(m => m.status === "interrupted").length;
    show("recovery", broken > 0);
    setText("recTitle", many(broken, "Une réunion interrompue", "{0} réunions interrompues"));
    const rows = found.map(m => {
      const li = el("li", "row");
      const b = el("button", "open");
      const t = el("span", "grow");
      t.append(el("b", "", nameOf(m)), el("span", "", details(m) + (m.label ? " · " + m.label : "")));
      b.append(dateTile(m.ts), t);
      b.addEventListener("click", () => openMeeting(m.id));
      li.append(b, el("span", "tag " + m.status, TAGS[m.status] ? tr(TAGS[m.status]) : ""));
      if (m.status === "interrupted") {
        const r = el("button", "btn", tr("Reprendre"));
        r.setAttribute("aria-label", tr("Reprendre : {0}", nameOf(m)));
        r.disabled = S.phase !== "idle";
        r.addEventListener("click", () => resume(m.id));
        const x = el("button", "link", tr("Ignorer"));
        x.setAttribute("aria-label", tr("Ignorer : {0}", nameOf(m)));
        x.addEventListener("click", () => ask(tr("Ignorer cette réunion ?"),
          tr("Elle ne sera plus signalée. Ses fichiers sont conservés."),
          tr("Ignorer"), tr("Retour"), async ok => {
            if (ok) { await call("dismiss", m.id); loadMeetings(); }
          }));
        li.append(r, x);
      }
      const hit = inside(m);
      if (hit && (hit.passages.length || hit.more)) li.append(drawHits(m, hit));
      return li;
    });
    $("list").replaceChildren(...rows);
    show("empty", !found.length && (known || q.length < 2));
    setText("emptyTitle", n ? tr("Aucun résultat") : tr("Enregistrez votre première réunion"));
    setText("emptyText", n ? tr("Essayez d'autres mots.")
      : tr("Ou importez un fichier audio. Tout reste sur votre PC."));
  }
  async function resume(id) {
    if (await call("resume", id)) go("record");
    else loadMeetings();
  }

  // ------------------------------------------------------------- actions
  // Lues dans les comptes-rendus ; seule la coche est enregistrée.
  const A = { list: [] };
  const NOBODY = "\n";                               // jamais un nom
  async function loadActions() {
    const list = await call("actions");
    if (!list) return;
    A.list = list;
    const names = [...new Set(list.flatMap(m => m.actions.map(a => a.who)).filter(Boolean))]
      .sort((a, b) => a.localeCompare(b, Lang.code()));
    const was = $("actWho").value;
    const all = [["", tr("Tous les responsables")], ...names.map(n => [n, n])];
    if (list.some(m => m.actions.some(a => !a.who))) all.push([NOBODY, tr("Sans responsable")]);
    $("actWho").replaceChildren(...all.map(([v, t]) => { const o = el("option", "", t); o.value = v; return o; }));
    $("actWho").value = all.some(o => o[0] === was) ? was : "";
    drawActions();
  }
  function shownActions() {
    const show = $("actShow").value, who = $("actWho").value;
    return A.list.map(m => ({ m, actions: m.actions.filter(a =>
      (show === "all" || a.done === (show === "done")) &&
      (!who || a.who === (who === NOBODY ? "" : who))) })).filter(g => g.actions.length);
  }
  // deux réunions du même jour : l'heure les distingue
  const fullName = m => m.title || tr("Réunion du {0}", when(m.ts));
  const extra = a => [a.who, a.due].filter(Boolean).join(" · ");
  function drawActions() {
    const every = A.list.flatMap(m => m.actions);
    const left = every.filter(a => !a.done).length;
    setText("actCount", every.length ? tr("{0} à faire sur {1}", left, every.length) : "");
    show("actFilters", every.length > 0);
    const groups = shownActions();
    $("actCopy").disabled = !groups.length;
    $("actList").replaceChildren(...groups.map(({ m, actions }) => {
      const box = el("section", "acts");
      const open = el("button", "link", fullName(m));
      open.addEventListener("click", () => openMeeting(m.id));
      const head = el("h2");
      head.append(open);
      const ul = el("ul", "list");
      ul.append(...actions.map(a => {
        const row = el("label", "act" + (a.done ? " done" : ""));
        const c = el("input");
        c.type = "checkbox";
        c.checked = a.done;
        c.addEventListener("change", () => tickAction(m, a, c, row));
        const t = el("span", "grow");
        t.append(el("span", "what", a.text));
        if (extra(a)) t.append(el("span", "sub", extra(a)));
        row.append(c, t);
        const li = el("li");
        li.append(row);
        return li;
      }));
      box.append(head, ul);
      return box;
    }));
    show("actEmpty", !groups.length);
    setText("actEmptyTitle", every.length ? tr("Rien dans cette liste") : tr("Aucune action pour l'instant"));
    setText("actEmptyText", every.length ? tr("Changez les choix ci-dessus.")
      : tr("Les tâches notées dans vos comptes-rendus apparaîtront ici."));
  }
  // La ligne reste en place jusqu'au prochain affichage : un clic de travers
  // se corrige sur le moment.
  async function tickAction(m, a, box, row) {
    const done = box.checked;
    box.disabled = true;
    const r = await call("tick", m.id, a.key, done);
    box.disabled = false;
    if (r !== "ok") {
      box.checked = !done;
      if (r) toast(tr(ERR[r] || ERR.io), "err");
      return r === "stale" || r === "missing" ? loadActions() : undefined;
    }
    a.done = done;
    row.classList.toggle("done", done);
    const every = A.list.flatMap(x => x.actions);
    setText("actCount", tr("{0} à faire sur {1}", every.filter(x => !x.done).length, every.length));
  }
  function copyActions() {
    const all = document.createDocumentFragment();
    const text = [];
    for (const { m, actions } of shownActions()) {
      const ul = el("ul");
      ul.append(...actions.map(a => el("li", "", (a.done ? "☑ " : "☐ ") + a.text + (extra(a) ? " (" + extra(a) + ")" : ""))));
      all.append(el("h3", "", fullName(m)), ul);
      text.push(fullName(m) + "\n" + [...ul.children].map(l => l.textContent).join("\n"));
    }
    copy(tr("Actions"), all, text.join("\n\n"), tr("Liste copiée"));
  }

  // ------------------------------------------------------------- réunion
  const ERR = {
    busy: "Cette réunion est en cours de traitement. Réessayez quand il sera terminé.",
    word: "Document non enregistré. S'il est ouvert dans Word, fermez-le puis réessayez.",
    pdf: "PDF non enregistré. S'il est ouvert dans une autre fenêtre, fermez-le puis réessayez.",
    trash: "La réunion n'a pas pu être supprimée. Fermez ses fichiers s'ils sont ouverts, puis réessayez.",
    stale: "La réunion a changé entre-temps : la page a été rechargée.",
    invalid: "Ce texte n'est pas accepté.",
    missing: "Cette réunion est introuvable.",
    io: "Impossible d'enregistrer sur le disque.",
  };
  const E = { text: false, summary: false };          // éditeurs ouverts
  const mmss = s => {
    s = Math.max(0, Math.floor(s || 0));
    const t = [Math.floor(s % 3600 / 60), s % 60].map(v => String(v).padStart(2, "0")).join(":");
    return s >= 3600 ? Math.floor(s / 3600) + ":" + t : t;
  };
  const busy = m => !m || m.status === "working" || m.status === "recording";

  // line : la ligne de la transcription à montrer
  async function openMeeting(id, line) {
    const m = await call("meeting", id);
    if (!m) { toast(tr("Cette réunion est introuvable."), "err"); return loadMeetings(); }
    if (!S.meeting || S.meeting.id !== m.id) E.text = E.summary = false;
    applyMeeting(m);
    if (S.page !== "meeting") go("meeting");
    const row = Number.isInteger(line) && $("mSegs").children[line];
    if (row) { row.classList.add("found"); row.scrollIntoView({ block: "center" }); }
  }
  function applyMeeting(m) {
    S.meeting = m;
    setText("mTitle", nameOf(m));
    setText("mSub", details(m) + (m.label ? " · " + m.label : ""));
    // un éditeur ouvert garde ce qui est en cours de saisie
    if (!E.summary) {
      // le compte-rendu en titres, listes et tableaux (textContent seulement)
      if (m.summary) $("mSummary").replaceChildren(Markdown.render(m.summary));
      else $("mSummary").textContent = tr("Pas encore de compte-rendu.");
      $("mSummary").classList.toggle("none", !m.summary);
    }
    if (!E.text) drawTranscript();
    drawReplies();
    drawSpeakers();
    drawMoments();
    drawNext();
    drawEditing();
    loadAudio(m);
  }
  // Questions sur la réunion ouverte. Les réponses restent tant que l'appli
  // est ouverte ; rien n'est enregistré.
  const Q = { wait: null, by: new Map() };
  async function sendQuestion() {
    const id = S.meeting.id, q = $("qText").value.trim();
    if (!q || S.phase !== "idle" || Q.wait) return;
    Q.wait = { id, q };
    S.last = id;
    drawReplies();
    if (await call("question", id, q)) return;
    Q.wait = null;
    drawReplies();
  }
  // Un texte tiré du compte-rendu (e-mail, traduction…), montré comme une réponse.
  async function makeText(kind) {
    const id = S.meeting.id;
    if (!kind || S.phase !== "idle" || Q.wait) return;
    Q.wait = { id };
    S.last = id;
    drawReplies();
    $("qWait").scrollIntoView({ block: "center" });
    if (await call("compose", id, kind)) return;
    Q.wait = null;
    drawReplies();
  }
  function gotReply(d) {
    Q.by.set(d.id, [d, ...(Q.by.get(d.id) || [])]);
    if (S.meeting && S.meeting.id === d.id && $("qText").value.trim() === d.question) $("qText").value = "";
    drawReplies();
  }
  // la ligne dite à cet instant, même si d'autres ont été retirées depuis
  function showAt(t) {
    const segs = S.meeting.segments || [];
    let i = segs.findIndex(g => g.start > t + 0.05);
    i = (i < 0 ? segs.length : i) - 1;
    const row = $("mSegs").children[Math.max(0, i)];
    if (!row) return;
    for (const r of document.querySelectorAll(".seg.found")) r.classList.remove("found");
    row.classList.add("found");
    row.scrollIntoView({ block: "center", behavior: "smooth" });
  }
  // [12] dans la réponse devient un lien : ce que rend link(12), ou rien
  function linkLines(box, link) {
    const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walk.nextNode()) nodes.push(walk.currentNode);
    for (const n of nodes) {
      const parts = n.data.split(/\[(\d+)\]/);
      if (parts.length < 2) continue;
      n.replaceWith(...parts.map((p, i) => {
        if (i % 2 === 0) return p;
        return link(p) || "[" + p + "]";
      }));
    }
  }
  // La carte d'une réponse : question, copier, retirer, texte.
  function replyBox(d, remove, links, note) {
    const box = el("article", "reply");
    const bar = el("div", "bar");
    const c = el("button", "link", tr("Copier"));
    c.setAttribute("aria-label", tr("Copier : {0}", d.question));
    c.addEventListener("click", () => copyReply(d));
    const x = el("button", "link", tr("Retirer"));
    x.setAttribute("aria-label", tr("Retirer la réponse : {0}", d.question));
    x.addEventListener("click", remove);
    bar.append(el("b", "", d.question), c, x);
    const t = el("div", "text md");
    t.append(Markdown.render(d.text));
    links(t);
    box.append(bar, t);
    if (d.truncated) box.append(el("p", "sub small", tr("Réponse peut-être incomplète.")));
    if (note) box.append(el("p", "sub small", note));
    return box;
  }
  function drawReplies() {
    const m = S.meeting;
    if (!m) return;
    const mine = Q.wait && Q.wait.id === m.id;
    show("qForm", m.segments.length > 0);
    $("qSend").disabled = S.phase !== "idle" || !!Q.wait;
    $("sMake").disabled = $("qSend").disabled;
    $("qText").readOnly = !!mine;
    show("qStop", !!mine);
    show("qWait", !!mine);
    if (!mine) show("qCard", false);
    if (mine) setText("qWait", $("workText").textContent);
    const link = (d, n) => {
      if (!(n in d.times)) return null;
      const b = el("button", "at", mmss(d.times[n]));
      b.setAttribute("aria-label", tr("Voir la transcription à {0}", mmss(d.times[n])));
      b.addEventListener("click", () => showAt(d.times[n]));
      return b;
    };
    $("qList").replaceChildren(...(Q.by.get(m.id) || []).map(d => replyBox(d,
      () => { Q.by.set(d.id, Q.by.get(d.id).filter(o => o !== d)); drawReplies(); },
      box => linkLines(box, n => link(d, n)),
      d.made ? tr("Relisez avant d'envoyer : une erreur est toujours possible.") : "")));
  }
  function fill(id, text, none) {
    $(id).textContent = text || none;
    $(id).classList.toggle("none", !text);
  }
  function drawNext() {
    const m = S.meeting;
    const can = m && m.next_stage && m.status !== "working" && m.status !== "recording"
      && !(m.has_minutes && m.status === "summarized");
    show("mNext", !!can);
    if (can) setText("mNext", m.next_stage === 3 ? tr("Rédiger le compte-rendu") : tr("Transcrire"));
    $("mNext").disabled = S.phase !== "idle" || E.text || E.summary;
  }
  const voice = (m, name) => "who s" + Math.max(0, m.speakers.indexOf(name)) % 4;
  function drawTranscript() {
    const m = S.meeting;
    const segs = m.segments || [];
    show("mText", !segs.length);
    fill("mText", "", tr("Pas encore de transcription."));
    $("mSegs").replaceChildren(...segs.map(g => {
      const li = el("li", "seg");
      const at = el("button", "at", mmss(g.start));
      at.setAttribute("aria-label", tr("Écouter à partir de {0}", mmss(g.start)));
      at.addEventListener("click", () => playAt(g.start));
      li.append(at, el("span", voice(m, g.speaker), g.speaker), el("span", "say", g.text));
      return li;
    }));
    P.now = -1;
    drawPlayable();
  }
  function drawSpeakers() {
    const m = S.meeting;
    show("mSpeakers", m.speakers.length > 0);
    $("mSpeakers").replaceChildren(el("span", "sub", tr("Intervenants")), ...m.speakers.map(n => {
      const b = el("button", "chip " + voice(m, n), n);
      b.append(icon("edit"));
      b.setAttribute("aria-label", tr("Renommer l'intervenant {0}", n));
      b.disabled = E.text || busy(m);
      b.addEventListener("click", () => askName(tr("Renommer l'intervenant"),
        tr("Nom affiché dans la transcription"), n, 40,
        tr("Remplace « {0} » partout. Un nom déjà présent réunit les deux.", n),
        async (v, keep) => {
          const r = await edit("rename_speaker", n, v, S.meeting.rev, keep);
          if (r) { applyMeeting(r); toast(tr("Intervenant renommé")); }
        }, (m.voices || []).includes(n)));
      return b;
    }));
  }
  function drawSpeaking() {
    const list = S.meeting.speaking.filter(x => x[1] > 0);
    const all = list.reduce((n, x) => n + x[1], 0);
    show("mSpeaking", list.length > 1);
    $("spList").replaceChildren(...list.map(([name, secs]) => {
      const part = Math.round(100 * secs / all);
      const li = el("li"), bar = el("div", "bar-track"), full = el("div", "bar-fill " + voice(S.meeting, name));
      full.style.width = part + "%";
      bar.append(full);
      li.append(el("span", "", name), bar, el("span", "sub", tr("{0} %", part) + " · " + mmss(secs)));
      return li;
    }));
  }
  function drawMoments() {
    const mo = S.meeting.moments || [];
    show("mMoments", mo.length > 0);
    $("mMoments").replaceChildren(el("span", "sub", tr("Moments marqués")), ...mo.map(t => {
      const b = el("button", "chip", mmss(t));
      b.prepend(icon("flag"));
      b.setAttribute("aria-label", tr("Écouter le moment marqué à {0}", mmss(t)));
      // quelques secondes avant : on entend ce qui a fait marquer l'instant
      b.addEventListener("click", () => playAt(t - 5));
      return b;
    }));
    drawChapters();
    drawSpeaking();
    drawPlayable();
  }
  // Les sujets de la réunion : un clic écoute, ou montre la ligne sans audio.
  function drawChapters() {
    const m = S.meeting;
    show("mChapters", m.chapters.length > 0);
    $("chList").replaceChildren(...m.chapters.map(([t, title]) => {
      const b = el("button", "link", title);
      b.addEventListener("click", () => { if (P.ready) playAt(t); else showAt(t); });
      const li = el("li");
      li.append(el("span", "at", mmss(t)), b);
      return li;
    }));
    P.chapter = -1;
    drawChapterButton();
  }
  function drawChapterButton() {
    const m = S.meeting;
    show("chMakeRow", !!m && m.segments.length > 1);
    if (!m) return;
    setText("chMake", m.chapters.length ? tr("Refaire les chapitres") : tr("Découper en chapitres"));
    $("chMake").disabled = S.phase !== "idle" || E.text || E.summary || busy(m);
  }
  function drawEditing() {
    const m = S.meeting;
    const locked = busy(m);
    show("mSummary", !E.summary);
    show("sArea", E.summary);
    show("sActs", E.summary);
    show("sEdit", !E.summary && !!m.summary);
    show("tEdit", !E.text && m.segments.length > 0);
    show("sCopy", !E.summary && !!m.summary);
    show("sMake", !E.summary && !!m.summary);
    show("tCopy", !E.text && m.segments.length > 0);
    show("mPdf", !E.summary && !E.text && (!!m.summary || m.segments.length > 0));
    show("mWord", !E.summary && !E.text && (!!m.summary || m.segments.length > 0));
    show("tAgain", !E.text && m.has_text && Object.keys(m.tracks).length > 0);
    $("tAgain").disabled = locked || S.phase !== "idle" || E.summary;
    show("tActs", E.text);
    show("tHint", E.text);
    $("sEdit").disabled = $("tEdit").disabled = $("mRename").disabled = $("mAbout").disabled = $("mDelete").disabled = locked;
    $("mSegs").classList.toggle("editing", E.text);
    for (const s of $("mSegs").querySelectorAll(".say")) {
      if (E.text) s.contentEditable = "plaintext-only";
      else s.removeAttribute("contenteditable");
    }
    for (const b of $("mSpeakers").querySelectorAll("button")) b.disabled = E.text || locked;
    drawNext();
    drawChapterButton();
  }
  function dirty() {
    if (!S.meeting) return false;
    const says = [...$("mSegs").querySelectorAll(".say")];
    return (E.summary && $("sArea").value !== S.meeting.summary)
      || (E.text && says.some((s, i) => s.textContent !== S.meeting.segments[i].text));
  }
  // Renvoie la réunion à jour, ou null après avoir dit pourquoi.
  async function edit(name, ...args) {
    const id = S.meeting.id;
    const r = await call(name, id, ...args);
    if (r && typeof r === "object") return r;
    if (typeof r === "string") {
      toast(tr(ERR[r] || ERR.io), "err");
      if (r === "stale") { E.text = E.summary = false; await openMeeting(id); }
      if (r === "missing") go("home", true);
    }
    return null;
  }
  function editSummary(on) {
    E.summary = on;
    if (on) $("sArea").value = S.meeting.summary;
    drawEditing();
    if (on) $("sArea").focus();
  }
  async function saveSummary() {
    const r = await edit("save_summary", $("sArea").value, S.meeting.rev);
    if (r) { E.summary = false; applyMeeting(r); toast(tr("Compte-rendu enregistré")); }
  }
  function editText(on) {
    E.text = on;
    if (!on) drawTranscript();
    drawEditing();
    const first = $("mSegs").querySelector(".say");
    if (on && first) first.focus();
  }
  async function saveText() {
    const texts = [...$("mSegs").querySelectorAll(".say")].map(s => s.textContent);
    const r = await edit("save_transcript", texts, S.meeting.rev);
    if (r) { E.text = false; applyMeeting(r); toast(tr("Transcription enregistrée")); }
  }

  // Copie avec la mise en forme (Word, Outlook) et en texte simple. Par
  // l'événement « copy » : sans autorisation à demander.
  function copy(title, nodes, text, done) {
    const box = el("div");
    if (title) box.append(el("h2", "", title));
    box.append(nodes);
    for (const t of box.querySelectorAll("table")) { t.border = "1"; t.style.borderCollapse = "collapse"; }
    let ok = false;
    const put = e => {
      e.preventDefault();
      e.stopImmediatePropagation();
      e.clipboardData.setData("text/plain", (title && title + "\n\n") + text);
      e.clipboardData.setData("text/html", box.innerHTML);
      ok = true;
    };
    document.addEventListener("copy", put, true);
    try { document.execCommand("copy"); } finally { document.removeEventListener("copy", put, true); }
    toast(ok ? done : tr("Copie impossible"), ok ? "" : "err");
  }
  function copySummary() {
    const m = S.meeting;
    copy(nameOf(m), Markdown.render(m.summary), Markdown.plain(m.summary), tr("Compte-rendu copié"));
  }
  // Sans titre au-dessus : le texte part tel quel dans un e-mail.
  function copyReply(d) {
    const text = d.text.replace(/\s*\[(\d+)\]/g, (all, n) => n in (d.times || d.cited) ? "" : all);
    copy("", Markdown.render(text), Markdown.plain(text), tr("Texte copié"));
  }
  function copyText() {
    const m = S.meeting;
    const all = document.createDocumentFragment();
    all.append(...m.segments.map(g => {
      const p = el("p", "", mmss(g.start) + "  ");
      p.append(el("strong", "", g.speaker + tr(" : ")), g.text);
      return p;
    }));
    const text = m.segments.map(g => "[" + mmss(g.start) + "] " + g.speaker + tr(" : ") + g.text).join("\n");
    copy(nameOf(m), all, text, tr("Transcription copiée"));
  }
  // Un fichier est dans la langue des comptes-rendus, pas dans celle de la page.
  const inMinutes = make => Lang.within(S.minutes, make);
  async function exportWord() {
    const m = S.meeting;
    const [name, date] = inMinutes(() => [nameOf(m), when(m.ts)]);
    const r = await edit("export_word", name, date, Markdown.parse(m.summary));
    if (r) toast(tr("Enregistré : {0}", r.file));
  }

  // Le PDF : la page met la réunion en forme dans #paper, l'appli l'imprime.
  async function exportPdf() {
    const m = S.meeting;
    const box = $("paper");
    const name = inMinutes(() => { layOut(m, box); return nameOf(m); });
    $("mPdf").disabled = true;
    const r = await edit("export_pdf", name);
    $("mPdf").disabled = false;
    box.replaceChildren();
    if (r) toast(tr("Enregistré : {0}", r.file));
  }
  function layOut(m, box) {
    box.replaceChildren(el("h1", "", nameOf(m)), el("p", "sub", when(m.ts)));
    if (m.participants) box.append(el("p", "sub", tr("Participants : {0}", m.participants)));
    if (m.summary) {
      const text = el("div", "text md");
      text.append(Markdown.render(m.summary));
      box.append(el("h2", "", tr("Compte-rendu")), text);
    }
    if (m.segments.length) box.append(el("h2", "", tr("Transcription")), ...m.segments.map(g => {
      const p = el("p", "line");
      p.append(el("span", "sub", mmss(g.start) + "  "), el("b", "", g.speaker + tr(" : ")), g.text);
      return p;
    }));
  }

  function deleteMeeting() {
    const m = S.meeting;
    ask(tr("Supprimer « {0} » ?", nameOf(m)),
      tr("L'audio, la transcription et le compte-rendu vont dans la Corbeille de Windows. Les fichiers déjà exportés dans le dossier des comptes-rendus restent, ainsi que les voix connues."),
      tr("Supprimer"), tr("Garder"), async yes => {
        if (!yes) return;
        dropAudio();
        const r = await call("delete_meeting", m.id);
        if (r === true) {
          E.text = E.summary = false;
          toast(tr("Réunion mise à la Corbeille"));
          go("home", true);
        } else {
          toast(tr(ERR[r] || ERR.io), "err");
          loadAudio(m);
        }
      });
  }

  function transcribeAgain() {
    const id = S.meeting.id;
    ask(tr("Transcrire à nouveau ?"),
      tr("La nouvelle transcription remplace celle-ci, puis le compte-rendu est refait selon vos réglages. Les noms donnés aux intervenants sont à redonner, sauf les voix connues. Un texte que vous avez corrigé reste dans le dossier de la réunion."),
      tr("Transcrire"), tr("Annuler"), async yes => {
        if (!yes) return;
        S.last = id;
        if (await call("transcribe_again", id)) go("record");
      });
  }

  // Participants et noms : pour le compte-rendu.
  // Les modèles de l'appli et ceux de l'utilisateur ; vide : celui des Réglages.
  // ceux de l'appli gardent leur nom français dans les fichiers
  const templateName = n => Lang.has(n) ? tr(n) : n;
  async function fillTemplates(id, value) {
    const set = await call("settings");
    if (!set) return;
    const names = [...set.presets, ...set.templates].map(p => p.name);
    // un modèle supprimé depuis reste celui de sa réunion
    if (value && !names.includes(value)) names.push(value);
    $(id).replaceChildren(...["", ...names].map(n => {
      const o = el("option", "", n ? templateName(n) : tr("Celui des Réglages")); o.value = n; return o;
    }));
    $(id).value = value;
  }
  async function openAbout() {
    const m = S.meeting;
    await fillTemplates("dTemplate", m.template);
    $("dLabel").value = m.label;
    $("dNotes").value = m.notes;
    // une entrée par ligne, plus lisible que « ; »
    $("dPeople").value = m.participants.split(" ; ").join("\n");
    $("dWords").value = m.words.split(" ; ").join("\n");
    show("dRewrite", !!m.summary && m.has_text);
    $("dRewrite").disabled = S.phase !== "idle" || E.text || E.summary;
    if (!$("aboutDlg").open) $("aboutDlg").showModal();
  }
  async function saveAbout(again) {
    const r = await edit("about", $("dPeople").value, $("dWords").value, $("dNotes").value, $("dTemplate").value, $("dLabel").value);
    if (!r) return;
    $("aboutDlg").close();
    applyMeeting(r);
    if (!again) return toast(tr("Détails enregistrés"));
    S.last = r.id;
    if (await call("rewrite", r.id)) go("record");
  }

  // Petite fenêtre pour un nom (réunion, intervenant).
  // voice : proposer aussi de reconnaître la voix plus tard
  function askName(title, label, value, max, hint, then, voice, yes) {
    setText("nameYes", yes || tr("Renommer"));
    show("nameKeepRow", !!voice);
    $("nameKeep").checked = !!voice;
    setText("nameTitle", title);
    setText("nameLabel", label);
    setText("nameHint", hint);
    $("nameInput").maxLength = max;
    $("nameInput").value = value;
    S.named = then;
    if (!$("nameDlg").open) $("nameDlg").showModal();
    $("nameInput").select();
  }
  function named(ok) {
    const then = S.named;
    S.named = null;
    if ($("nameDlg").open) $("nameDlg").close();
    if (ok && then) then($("nameInput").value, $("nameKeep").checked);
  }

  // -------------------------------------------------------------- lecteur
  // L'audio arrive par morceaux depuis le pont et reste en mémoire : la page
  // n'a accès à aucun fichier. Les deux pistes (« Moi » et « Autres ») sont
  // lues ensemble ; la plus longue mène, l'autre la suit.
  const P = { els: [], main: null, key: "", token: 0, urls: [], ready: false,
              now: -1, dragging: false };
  const dur = a => isFinite(a.duration) ? a.duration : 0;
  const playing = () => !!P.main && !P.main.paused;
  function dropAudio() {
    P.token++;
    for (const a of P.els) { a.pause(); a.removeAttribute("src"); a.load(); }
    for (const u of P.urls) URL.revokeObjectURL(u);
    Object.assign(P, { els: [], main: null, key: "", urls: [], ready: false });
    show("player", false);
    show("pLoad", false);
    drawPlayable();
  }
  async function fetchTrack(id, kind, info, token) {
    const parts = [];
    let off = 0;
    while (off < info.size) {
      const r = await call("audio", id, kind, off);
      if (token !== P.token || !r || !r.data) return null;
      const bin = atob(r.data);
      const b = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) b[i] = bin.charCodeAt(i);
      parts.push(b);
      off += b.length;
    }
    return new Blob(parts, { type: info.type });
  }
  const ready = a => new Promise(done => {
    a.addEventListener("loadedmetadata", () => done(true), { once: true });
    a.addEventListener("error", () => done(false), { once: true });
  });
  async function loadAudio(m) {
    const key = m.id + JSON.stringify(m.tracks);
    if (key === P.key) return;                  // déjà chargé
    dropAudio();
    P.key = key;
    const token = P.token;
    const kinds = Object.keys(m.tracks);
    if (!kinds.length) return;
    show("pLoad", true);
    const els = [];
    for (const k of kinds) {
      const blob = await fetchTrack(m.id, k, m.tracks[k], token);
      if (token !== P.token) return;
      if (!blob) continue;
      const url = URL.createObjectURL(blob);
      P.urls.push(url);
      const a = new Audio();
      a.preload = "auto";
      a.src = url;
      const ok = await ready(a);
      if (token !== P.token) return;
      if (ok) els.push(a);
    }
    show("pLoad", false);
    if (!els.length) { toast(tr("L'audio de cette réunion ne peut pas être lu."), "warn"); return; }
    P.els = els;
    P.main = els.reduce((x, y) => dur(y) > dur(x) ? y : x);
    P.main.addEventListener("timeupdate", tick);
    P.main.addEventListener("play", drawPlaying);
    P.main.addEventListener("pause", drawPlaying);
    P.main.addEventListener("ended", () => { for (const a of P.els) a.pause(); });
    $("pSeek").max = String(dur(P.main));
    setText("pDur", mmss(dur(P.main)));
    for (const a of els) a.playbackRate = +$("pRate").value;
    P.ready = true;
    show("player", true);
    drawPlayable();
    drawPlaying();
    tick();
  }
  function drawPlayable() {
    for (const b of document.querySelectorAll("#mSegs .at, #mMoments button")) b.disabled = !P.ready;
  }
  function drawPlaying() {
    const on = playing();
    $("pIcon").setAttribute("href", on ? "#i-pause" : "#i-play");
    $("pPlay").setAttribute("aria-label", on ? tr("Pause") : tr("Lire"));
  }
  function seekTo(t) {
    t = Math.max(0, Math.min(t, dur(P.main)));
    for (const a of P.els) a.currentTime = Math.min(t, dur(a));
    tick();
  }
  function play() {
    const t = P.main.currentTime;
    for (const a of P.els) {
      if (a !== P.main && t >= dur(a)) continue;   // piste plus courte, finie
      if (a !== P.main) a.currentTime = t;
      a.play().catch(() => {});
    }
  }
  function pauseAudio() { for (const a of P.els) a.pause(); }
  function playAt(t) {
    if (!P.ready) return;
    seekTo(t);
    play();
  }
  function toggle() {
    if (!P.ready) return;
    if (playing()) return pauseAudio();
    if (P.main.ended) seekTo(0);
    play();
  }
  function tick() {
    if (!P.main) return;
    const t = P.main.currentTime;
    setText("pTime", mmss(t));
    if (!P.dragging) $("pSeek").value = String(t);
    // garder les pistes ensemble (une dérive s'entend comme un écho)
    if (playing()) {
      for (const a of P.els) {
        if (a === P.main || t >= dur(a)) continue;
        if (Math.abs(a.currentTime - t) > 0.2) a.currentTime = t;
        if (a.paused) a.play().catch(() => {});
      }
    }
    highlight(t);
    const ch = S.meeting ? S.meeting.chapters.findLastIndex(c => c[0] <= t + 0.05) : -1;
    if (ch !== P.chapter) {
      P.chapter = ch;
      [...$("chList").children].forEach((li, i) => li.classList.toggle("now", i === ch));
    }
  }
  function highlight(t) {
    const segs = S.meeting ? S.meeting.segments : [];
    let i = -1;
    while (i + 1 < segs.length && segs[i + 1].start <= t + 0.05) i++;   // triés
    if (i === P.now) return;
    const rows = $("mSegs").children;
    if (rows[P.now]) rows[P.now].classList.remove("now");
    P.now = i;
    if (!rows[i]) return;
    rows[i].classList.add("now");
    if (playing() && !E.text) rows[i].scrollIntoView({ block: "nearest", behavior: "smooth" });
  }

  // ------------------------------------------------------ enregistrement
  function drawPhase(phase) {
    const before = S.phase;
    S.phase = phase;
    const live = phase === "recording" || phase === "starting";
    show("setup", phase === "idle");
    show("live", live);
    show("work", phase === "finishing" || phase === "busy");
    show("navLive", phase === "recording");
    $("start").disabled = $("import").disabled = $("restart").disabled = phase !== "idle";
    for (const id of ["pause", "mark", "stop", "cancel"]) $(id).disabled = phase !== "recording";
    $("pauseWork").disabled = phase !== "busy";
    $("startNext").disabled = !["busy", "finishing"].includes(phase);
    drawSetBusy();
    drawWiz();
    if (phase === "recording" && before !== "recording") {
      S.marks = 0; drawMarks();
      setNotes("");
      for (const k of ["mic", "spk"]) show("l-" + k, false);
      go("record");
    }
    // une question s'arrête aussi quand un enregistrement prend la place
    if (phase !== "busy") { Q.wait = null; H.wait = false; }
    drawAll();
    drawReplies();
    if (phase === "idle" && before !== "idle") finished();
    if (S.page === "home") loadMeetings();
    drawNext();
  }
  async function finished() {
    showGate(null);
    if (S.page === "record") {
      await loadMeetings();
      const last = S.meetings.find(m => m.status !== "interrupted") || S.meetings[0];
      const id = S.last || (last && last.id);
      if (id && S.meetings.some(m => m.id === id)) openMeeting(id); else go("home");
    } else if (S.page === "meeting" && S.meeting) openMeeting(S.meeting.id);
    else if (S.page === "actions") loadActions();
    else loadMeetings();
    S.last = null;
  }
  function drawUpdate(v) {
    show("update", !!v);
    if (v) setText("updTitle", tr("La version {0} est prête", v));
  }
  // Le calendrier (.ics) : titre et participants de la réunion choisie.
  const CAL = { events: [], filled: null };
  async function loadCalendar() {
    drawCalendar(await call("calendar"));
  }
  function drawCalendar(c) {
    if (!c) return;
    CAL.events = c.events;
    const day = at => new Date(at * 1000).toLocaleString(locale(),
      { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
    const none = Object.assign(el("option", "", tr("Choisir une réunion…")), { value: "" });
    $("cEvents").replaceChildren(none, ...c.events.map((e, i) =>
      Object.assign(el("option", "", (e.now ? tr("Maintenant") : day(e.start)) + " · " + (e.title || tr("Sans titre"))), { value: String(i) })));
    show("cEvents", c.events.length > 0);
    show("cForget", !!c.file);
    setText("cPick", c.file ? tr("Changer de fichier…") : tr("Choisir un fichier .ics…"));
    setText("cHint", !c.file ? tr("Le fichier est lu sur ce PC, jamais envoyé. Il ne suit pas les changements faits ensuite dans votre calendrier.")
      : !c.readable ? tr("Impossible de lire « {0} » : il a été déplacé, ou n'est plus un calendrier.", c.file)
      : c.events.length ? tr("D'après « {0} ».", c.file) : tr("Aucune réunion dans les deux semaines qui viennent dans « {0} ».", c.file));
    // la réunion en cours, sans remplacer ce qui est déjà tapé
    const i = c.events.findIndex(e => e.now);
    const typed = $("aTitle").value || $("aPeople").value;
    if (i >= 0 && (!typed || same(CAL.filled))) { $("cEvents").value = String(i); useEvent(c.events[i]); }
    else $("cEvents").value = String(c.events.findIndex(e => same(e)) + 1 ? c.events.findIndex(e => same(e)) : "");
  }
  const same = e => !!e && $("aTitle").value === e.title && $("aPeople").value === e.people;
  function useEvent(e) {
    if (!e) return;
    $("aTitle").value = e.title;
    $("aPeople").value = e.people;
    $("aboutBox").open = !!e.people;
    CAL.filled = e;
  }
  // Notes tapées pendant l'enregistrement : gardées au fil de la frappe.
  const NOTE = { timer: 0, saved: "" };
  async function saveNotes() {
    clearTimeout(NOTE.timer);
    const text = $("notes").value;
    if (S.phase !== "recording" || text === NOTE.saved) return;
    const ok = await call("note", text);
    if (ok) NOTE.saved = text;
    if (text === $("notes").value) setText("notesState", ok ? tr("Notes enregistrées") : tr("Notes non enregistrées"));
  }
  function setNotes(text) {
    $("notes").value = NOTE.saved = text;
    setText("notesState", "");
  }
  function drawMarks() {
    show("marks", S.marks > 0);
    setText("marks", String(S.marks));
  }
  function drawPaused(p) {
    S.paused = p;
    setText("pause", p ? tr("Reprendre") : tr("Pause"));
    setText("pauseWork", p ? tr("Reprendre") : tr("Pause"));
    setText("liveLabel", p ? tr("En pause") : tr("Enregistrement en cours"));
  }
  function drawStatus(s) {
    // « Interrompu après l'étape 1 » : la suite attend l'utilisateur
    const now = /^(Interrompu après|Stopped after)/.test(s.text) ? tr("En attente") : s.text;
    setText("status", now);
    $("dot").className = "dot " + s.kind;
    setText("workText", now);
    setText("qWait", now);
    setText("hWait", now);
  }
  function drawStage(stage, state) {
    S.stages[stage] = state;
    const li = document.querySelector('[data-stage="' + stage + '"]');
    if (li) li.className = state;
  }
  const history = { mic: [], spk: [] };
  function drawLevels(levels) {
    for (const k of ["mic", "spk"]) drawMeter("m-" + k, history[k], levels[k] || 0);
  }
  function drawMeter(id, h, level) {
    const v = Math.min(1, Math.sqrt(level) * 1.3);
    h.push(v);
    if (h.length > BARS) h.shift();
    const bars = $(id).children;
    for (let i = 0; i < bars.length; i++) {
      const x = h[h.length - bars.length + i] || 0;
      bars[i].style.height = Math.round(4 + x * 28) + "px";
      bars[i].className = x > 0.04 ? "on" : "";
    }
  }
  function options(id, values, current, label) {
    $(id).replaceChildren(...values.map(v => {
      const o = el("option", "", label ? label(v) : v);
      o.value = v;
      return o;
    }));
    if (!values.length) $(id).append(el("option", "", tr("Aucun périphérique détecté")));
    $(id).value = current;
  }
  const device = v => v.replace(/\s+·\S+(\s\(.*\))?$/, "");
  const devices = list => v =>
    list.filter(x => device(x) === device(v)).length > 1 ? v : device(v);
  const tongue = c => {
    if (c === "auto") return tr("Détection automatique");
    const n = new Intl.DisplayNames([Lang.code()], { type: "language" }).of(c);
    return n[0].toUpperCase() + n.slice(1);
  };

  // ------------------------------------------------------------ réglages
  const SET = { saved: null, presets: [], own: [], apps: [], models: {}, limits: {} };
  const mb = n => n / 1e6 >= 1000 ? tr("{0} Go", comma((n / 1e9).toFixed(1))) : tr("{0} Mo", Math.round(n / 1e6));
  const pct = (a, b) => Math.floor(a * 100 / Math.max(1, b));

  async function openSettings() {
    const [st, set, models] = await Promise.all([call("state"), call("settings"), call("models")]);
    if (!st || !set) return;
    M.seen = {};
    drawVoices();
    loadBackup();
    SET.own = set.templates;
    SET.apps = set.presets;
    SET.limits = set.limits;
    options("sLanguage", st.languages, st.language, tongue);
    fillPresets();
    $("sNameMe").maxLength = $("sNameOthers").maxLength = set.limits.name;
    $("sPrompt").maxLength = set.limits.prompt;
    $("sWords").maxLength = set.limits.words;
    $("sAutostop").max = set.limits.autostop;
    SET.saved = { ui_language: st.ui_language, minutes_language: st.minutes_language, name_me: set.name_me, name_others: set.name_others, prompt: set.prompt, words: set.words,
                  autostop_min: set.autostop_min, warn_same_device: set.warn_same_device,
                  transcribe_ahead: set.transcribe_ahead, audio_days: set.audio_days,
                  separate_voices: set.separate_voices,
                  remember_voices: set.remember_voices,
                  notifications: set.notifications,
                  call_reminder: set.call_reminder,
                  shortcuts: set.shortcuts,
                  keep_in_tray: set.keep_in_tray,
                  open_with_windows: set.open_with_windows,
                  language: st.language, mode: st.mode };
    fillSettings(SET.saved);
    drawKeys(set.shortcut_keys);
    setText("sRecDir", set.record_dir);
    setText("sOutDir", set.output_dir);
    if (models) drawModels(models);
    drawSetBusy();
  }
  // Une combinaison déjà prise par un autre logiciel est remplacée ou absente.
  function drawKeys([rec, mark]) {
    const does = [rec && tr("{0} commence ou termine", rec), mark && tr("{0} marque un moment", mark)].filter(Boolean);
    setText("keysText", does.length ? tr("Raccourcis partout dans Windows : {0}", does.join(", ")) : tr("Raccourcis partout dans Windows"));
    show("keysTaken", does.length < 2);
    setText("keysTaken", does.length ? tr("D'autres logiciels occupent une combinaison de touches. Utilisez l'icône près de l'horloge.")
      : tr("D'autres logiciels occupent ces combinaisons de touches. Utilisez l'icône près de l'horloge."));
  }
  function fillSettings(v) {
    $("sUi").value = v.ui_language;
    $("sMinutes").value = v.minutes_language;
    $("sNameMe").value = v.name_me;
    $("sNameOthers").value = v.name_others;
    $("sPrompt").value = v.prompt;
    $("sWords").value = v.words;
    $("sAutostop").value = String(v.autostop_min);
    $("sAudioDays").value = String(v.audio_days);
    $("sWarn").checked = v.warn_same_device;
    $("sAhead").checked = v.transcribe_ahead;
    $("sVoices").checked = v.separate_voices;
    $("sRemember").checked = v.remember_voices;
    $("sNotify").checked = v.notifications;
    $("sCalls").checked = v.call_reminder;
    $("sKeys").checked = v.shortcuts;
    $("sTray").checked = v.keep_in_tray;
    // seulement pour l'appli installée
    for (const n of document.querySelectorAll(".boot")) n.hidden = v.open_with_windows === null;
    $("sBoot").checked = v.open_with_windows === true;
    $("sLanguage").value = v.language;
    $("sMode").value = v.mode;
    syncPreset();
    setError(null);
  }
  function readSettings() {
    const n = $("sAutostop").value.trim();
    return { ui_language: $("sUi").value, minutes_language: $("sMinutes").value, name_me: $("sNameMe").value.trim(), name_others: $("sNameOthers").value.trim(),
             prompt: $("sPrompt").value.trim(),
             words: $("sWords").value.split("\n").map(l => l.trim().replace(/\s+/g, " ")).filter(Boolean).join(" ; "),
             autostop_min: /^\d+$/.test(n) ? Number(n) : NaN,
             audio_days: Number($("sAudioDays").value),
             warn_same_device: $("sWarn").checked,
             transcribe_ahead: $("sAhead").checked,
             separate_voices: $("sVoices").checked,
             remember_voices: $("sRemember").checked,
             notifications: $("sNotify").checked,
             call_reminder: $("sCalls").checked,
             shortcuts: $("sKeys").checked,
             keep_in_tray: $("sTray").checked,
             open_with_windows: SET.saved.open_with_windows === null ? null : $("sBoot").checked,
             language: $("sLanguage").value, mode: $("sMode").value };
  }
  function setDirty() {
    if (!SET.saved) return false;
    const now = readSettings();
    return Object.keys(SET.saved).some(k => now[k] !== SET.saved[k]);
  }
  function fillPresets() {
    SET.presets = [...SET.apps, ...SET.own];
    $("sPreset").replaceChildren(...SET.presets.map((p, i) => {
      const o = el("option", "", templateName(p.name)); o.value = String(i); return o;
    }), Object.assign(el("option", "", tr("Personnalisée")), { value: "custom" }));
  }
  // Les modèles sont enregistrés tout de suite, à part du reste des réglages.
  async function saveTemplates(own, done) {
    const r = await call("save_settings", { templates: own });
    if (!r || !r.ok) {
      return toast(r && r.error === "busy" ? tr("Un enregistrement ou un traitement est en cours : réessayez ensuite.")
        : tr("Modèle non enregistré : choisissez un autre nom, et une consigne non vide."), "err");
    }
    SET.own = own;
    fillPresets();
    syncPreset();
    toast(done);
  }
  function keepTemplate() {
    const text = $("sPrompt").value.trim();
    if (!text) return setError("prompt");
    const cur = SET.own.find(o => o.text === text);
    askName(tr("Garder comme modèle"), tr("Nom du modèle"), cur ? cur.name : "", 60,
      tr("Vous pourrez le choisir pour chaque réunion. Un modèle du même nom est remplacé."), name => {
        name = name.trim().replace(/\s+/g, " ");
        if (!name) return;
        const others = SET.own.filter(o => o.name.toLowerCase() !== name.toLowerCase() && o !== cur);
        saveTemplates([...others, { name, text }], tr("Modèle « {0} » enregistré", name));
      }, false, tr("Garder"));
  }
  function dropTemplate() {
    const old = SET.presets[+$("sPreset").value];
    ask(tr("Supprimer le modèle « {0} » ?", old.name),
      tr("Les réunions qui l'utilisent le gardent. La consigne reste affichée."), tr("Supprimer"), tr("Garder"),
      ok => { if (ok) saveTemplates(SET.own.filter(o => o !== old), tr("Modèle supprimé")); });
  }
  function syncPreset() {
    const i = SET.presets.findIndex(p => p.text === $("sPrompt").value.trim());
    $("sPreset").value = i >= 0 ? String(i) : "custom";
    show("tplDelete", i >= SET.apps.length);
  }
  const FIELDS = { name_me: ["sNameMe", "Le nom de votre piste doit faire 1 à {0} caractères."],
                   name_others: ["sNameOthers", "Le nom du son du PC doit faire 1 à {0} caractères, différent du vôtre."],
                   prompt: ["sPrompt", "La consigne ne peut pas être vide."],
                   words: ["sWords", "La liste de noms et de mots est trop longue."],
                   autostop_min: ["sAutostop", "L'arrêt automatique est un nombre de minutes entre 0 et {1}."],
                   language: ["sLanguage", "Langue inconnue."], mode: ["sMode", "Choix inconnu."],
                   audio_days: ["sAudioDays", "Choix inconnu."],
                   warn_same_device: ["sWarn", "Valeur invalide."],
                   transcribe_ahead: ["sAhead", "Valeur invalide."],
                   separate_voices: ["sVoices", "Valeur invalide."],
                   remember_voices: ["sRemember", "Valeur invalide."],
                   notifications: ["sNotify", "Valeur invalide."],
                   call_reminder: ["sCalls", "Valeur invalide."],
                   shortcuts: ["sKeys", "Valeur invalide."],
                   keep_in_tray: ["sTray", "Valeur invalide."],
                   open_with_windows: ["sBoot", "Windows a refusé ce changement."] };
  function setError(key) {
    for (const k of Object.keys(FIELDS)) $(FIELDS[k][0]).classList.toggle("bad", k === key);
    if (!key) { show("setErr", false); return; }
    const msg = key === "busy" ? tr("Un enregistrement ou un traitement est en cours : réessayez ensuite.")
      : FIELDS[key] ? tr(FIELDS[key][1], SET.limits.name, SET.limits.autostop)
      : tr("Ces réglages n'ont pas pu être enregistrés.");
    $("setErr").textContent = msg;
    show("setErr", true);
    if (FIELDS[key]) $(FIELDS[key][0]).focus();
  }
  async function saveSettings() {
    const v = readSettings();
    const changed = {};
    for (const k of Object.keys(SET.saved)) if (v[k] !== SET.saved[k]) changed[k] = v[k];
    if (!Object.keys(changed).length) { setError(null); toast(tr("Rien à enregistrer")); return; }
    // vérifications de la page ; le moteur revérifie tout
    const L = SET.limits;
    if (!v.name_me || v.name_me.length > L.name) return setError("name_me");
    if (!v.name_others || v.name_others.length > L.name
        || v.name_others.toLowerCase() === v.name_me.toLowerCase()) return setError("name_others");
    if (!v.prompt) return setError("prompt");
    if (!(v.autostop_min >= 0 && v.autostop_min <= L.autostop)) return setError("autostop_min");
    $("setSave").disabled = true;
    const r = await call("save_settings", changed);
    $("setSave").disabled = S.phase !== "idle";
    if (!r) return;
    if (!r.ok) return setError(r.error);
    if (changed.ui_language) return newLanguage("settings");
    S.minutes = v.minutes_language;
    SET.saved = v;
    fillSettings(v);
    // les noms et la consigne ont pu suivre la langue
    if (changed.minutes_language) await openSettings();
    toast(tr("Réglages enregistrés"));
    drawVoiceButtons();
    // la page Enregistrer montre aussi la langue et le choix d'après réunion
    options("language", [...$("sLanguage").options].map(o => o.value), v.language, tongue);
    $("mode").value = v.mode;
  }
  // Une autre langue : la page repart de zéro et revient au même endroit.
  function newLanguage(page) {
    sessionStorage.setItem("page", page);
    location.reload();
  }
  function drawSetBusy() {
    const busy = S.phase !== "idle";
    show("setBusy", busy);
    for (const n of $("setForm").querySelectorAll("input, select, textarea, button")) n.disabled = busy;
    for (const id of ["sRecPick", "sOutPick"]) $(id).disabled = busy;
    drawBackupButtons();
    drawModelButtons();
    drawVoiceButtons();
  }

  // sauvegarde
  const B = { on: false, state: { dir: null } };
  async function loadBackup() {
    const s = await call("backup");
    if (s) drawBackup(s);
  }
  function drawBackup(s) {
    B.state = s;
    setText("bDir", s.dir || tr("Aucun dossier choisi"));
    setText("bState", !s.dir ? "" : !s.reachable ? tr("Dossier introuvable : branchez le disque, puis revenez sur cette page.")
      : (s.last ? tr("Dernière sauvegarde : {0}.", when(s.last)) : tr("Pas encore de sauvegarde dans ce dossier."))
        + (s.same_disk ? tr(" Attention : il est sur le même disque que vos réunions, une panne ferait perdre les deux.") : ""));
    drawBackupButtons();
  }
  function drawBackupButtons() {
    if (S.phase === "idle") B.on = false;
    $("bPick").disabled = S.phase !== "idle";
    $("bNow").disabled = $("bBack").disabled = S.phase !== "idle" || !B.state.dir || !B.state.reachable;
    show("bStop", B.on);
  }
  async function startBackup(what) {
    if (!await call("backup", what)) return;
    B.on = S.phase !== "idle";
    drawBackupButtons();
  }
  function gotBackup(d) {
    const r = d.report;
    const p = [r.copied ? many(r.copied, "{0} réunion copiée", "{0} réunions copiées") : tr("rien de nouveau à copier")];
    if (d.back && r.same) p.push(tr("{0} déjà ici", r.same));
    if (r.busy) p.push(many(r.busy, "{0} en cours d'utilisation, non copiée", "{0} en cours d'utilisation, non copiées"));
    if (r.others) p.push(many(r.others, "{0} dossier qui n'est pas une réunion, laissé de côté", "{0} dossiers qui ne sont pas des réunions, laissés de côté"));
    if (r.failed) p.push(many(r.failed, "{0} fichier en échec", "{0} fichiers en échec"));
    toast(tr(d.back ? "Restauration terminée : {0}" : "Sauvegarde terminée : {0}", p.join(", ")), r.failed || r.busy ? "warn" : "ok");
    loadBackup();
    if (d.back) loadMeetings();
  }

  // voix connues
  const VO = { on: false, hist: [], known: false };
  async function drawVoices() {
    const list = await call("voices");
    if (!list) return;
    VO.known = list.some(v => v.me);
    $("vList").replaceChildren(...list.map(v => {
      const name = v.me ? SET.saved ? SET.saved.name_me : v.name : v.name;
      const b = el("button", "link", tr("Supprimer"));
      b.setAttribute("aria-label", tr("Supprimer la voix de {0}", name));
      b.addEventListener("click", () => ask(tr("Supprimer la voix de « {0} » ?", name),
        tr("Cette personne ne sera plus reconnue dans les prochaines réunions."), tr("Supprimer"), tr("Garder"),
        async yes => {
          if (!yes) return;
          if (await call("forget_voice", v.name, v.me)) toast(tr("Voix supprimée"));
          drawVoices();
        }));
      const li = el("li");
      li.append(el("strong", "", name), el("span", "sub", v.me ? tr("votre voix")
        : many(Math.max(1, v.recordings), "{0} réunion", "{0} réunions")), b);
      return li;
    }));
    if (!list.length) $("vList").append(el("li", "sub", tr("Aucune pour l'instant. Renommez un intervenant dans une réunion, ou enregistrez votre voix.")));
    drawVoiceButtons();
  }
  function drawVoiceButtons() {
    const on = SET.saved && SET.saved.separate_voices && SET.saved.remember_voices;
    $("vMe").disabled = S.phase !== "idle" || !on;
    show("vMe", !VO.on);
    show("vStop", VO.on);
    show("vMeterRow", VO.on);
    setText("vMe", VO.known ? tr("Enregistrer ma voix à nouveau") : tr("Enregistrer ma voix"));
    setText("vHint", VO.on ? tr("Parlez normalement, seul, sans vous arrêter, pendant 16 secondes : lisez un texte à voix haute, par exemple.")
      : on ? "" : tr("La reconnaissance des voix est désactivée dans les réglages ci-dessus."));
  }
  async function recordMe() {
    VO.on = true;
    VO.hist = [];
    drawMeter("vMeter", VO.hist, 0);
    drawVoiceButtons();
    if (!await call("learn_me")) { VO.on = false; drawVoiceButtons(); }
  }
  function meDone(d) {
    VO.on = false;
    if (d.ok) toast(tr("Votre voix sera reconnue"));
    else if (!d.cancelled) toast(d.error || tr("Votre voix n'a pas été enregistrée."), "err");
    drawVoices();
  }
  async function pickFolder(which, out) {
    const p = await call("pick_folder", which);
    if (p) { setText(out, p); toast(tr("Dossier changé")); }
  }

  // modèles : pour chaque tâche, celui en service (used) et celui que
  // montrent les réglages (seen), choisi dans le menu
  const TASKS = ["asr", "llm"];
  const M = { seen: {}, errors: {}, adding: null };
  const byId = (key, id) => SET.models[key] && SET.models[key].models.find(m => m.id === id);
  const used = key => byId(key, SET.models[key] && SET.models[key].active);
  const seen = key => byId(key, M.seen[key]) || used(key);
  const inUse = () => TASKS.map(used).filter(Boolean);
  const working = () => !!M.adding || Object.values(SET.models).some(t => t.busy || t.models.some(m => m.downloading));
  function drawModels(list) {
    for (const t of list) SET.models[t.key] = t;
    TASKS.forEach(drawModel);
  }
  function stateOf(m) {
    if (m.downloading) return [tr("Téléchargement : {0} % ({1} sur {2})", pct(m.have, m.total), mb(m.have), mb(m.total)), ""];
    if (m.present) return [tr("Installé ({0})", mb(m.total)), "ok"];
    if (M.errors[m.id]) return [M.errors[m.id], "err"];
    if (m.have > 0) return [tr("Interrompu à {0} % : il reprendra où il s'est arrêté ({1}).", pct(m.have, m.total), mb(m.total)), ""];
    return [tr("Non installé : {0} à télécharger.", mb(m.total)), ""];
  }
  // le même état dans les réglages (m) et dans l'assistant (w)
  function drawState(m, state, bar, fill) {
    const [text, cls] = stateOf(m);
    setText(state, text);
    $(state).className = "mstate " + cls;
    show(bar, m.downloading || (!m.present && m.have > 0));
    $(fill).style.width = pct(m.have, m.total) + "%";
  }
  // la langue des réunions n'est pas une de celles du modèle
  const stranger = m => {
    const l = $("sLanguage").value;
    return m.codes.length > 0 && !!l && l !== "auto" && !m.codes.includes(l);
  };
  function drawModel(key) {
    const t = SET.models[key], m = seen(key), now = used(key);
    if (!m) return;
    const label = x => x.name + (x.own ? tr(" (votre fichier)") : x.best ? tr(" (recommandé)") : "") + (x.present ? "" : tr(", à télécharger"));
    options("mp-" + key, t.models.map(x => x.id), m.id, id => label(byId(key, id)));
    const lang = Lang.code();
    setText("mn-" + key, m.own ? tr("Fichier que vous avez ajouté. Il n'a pas été essayé avec cette appli : relisez bien le résultat.") : m.note[lang]);
    setText("mi-" + key, [tr("Mémoire graphique : {0} Go", comma((m.needs / 2 ** 30).toFixed(1))),
      !m.own && tr("Langues : {0}", m.languages[lang]), !m.own && tr("Licence : {0}", m.licence)].filter(Boolean).join(" · "));
    const warn = m.too_big ? tr("Trop gros pour la carte graphique de ce PC : il sera très lent, ou ne démarrera pas.")
      : m.no_vad ? tr("La détection de la voix manque : du texte peut être inventé pendant les silences. Ajoutez aussi le fichier ggml-silero-v5.1.2.bin.")
      : stranger(m) ? tr("Ce modèle ne connaît pas la langue parlée choisie : {0}. Choisissez un autre modèle ou une autre langue.", tongue($("sLanguage").value)) : "";
    setText("mw-" + key, warn);
    show("mw-" + key, !!warn);
    drawState(m, "ms-" + key, "mb-" + key, "mf-" + key);
    show("mu-" + key, !m.present && now !== m && now.present);
    setText("mu-" + key, tr("Il sera utilisé une fois installé. En attendant : {0}.", now.name));
    $("md-" + key).textContent = m.have > 0 && !m.present ? tr("Reprendre") : tr("Télécharger");
    drawState(now, "wms-" + key, "wmb-" + key, "wmf-" + key);
    drawModelButtons();
  }
  function drawModelButtons() {
    const busy = working() || S.phase !== "idle";
    for (const key of TASKS) {
      const m = seen(key);
      if (!m) continue;
      show("md-" + key, !m.present && !m.downloading);
      show("mx-" + key, m.downloading);
      show("mr-" + key, m.present || (!m.downloading && m.have > 0));
      $("md-" + key).disabled = $("mr-" + key).disabled = $("mp-" + key).disabled = busy;
    }
    const a = M.adding;
    $("mAdd").disabled = $("wAdd").disabled = busy;
    show("mAdd", !a);
    show("wAdd", !a);
    show("mAddStop", !!a);
    show("mAddBar", !!a);
    show("wAddText", !!a);
    if (a) {
      const text = !a.total ? tr("Choisissez les fichiers…") : a.done < a.total ? tr("Copie de {0} : {1} %", a.name, pct(a.done, a.total)) : tr("Vérification de {0}…", a.name);
      setText("mAddText", text);
      setText("wAddText", text);
      $("mAddFill").style.width = pct(a.done, a.total) + "%";
    } else {
      setText("mAddText", tr("Pour un PC sans accès à Hugging Face : copiez les fichiers sur une clé USB, puis choisissez-les ici."));
    }
    drawWizModels();
  }
  async function refreshModels() {
    const list = await call("models");
    if (list) drawModels(list);
  }
  // un modèle installé sert tout de suite ; un autre, une fois téléchargé
  async function pickModel(key) {
    const m = byId(key, $("mp-" + key).value);
    M.seen[key] = m.id;
    if (!m.present) return drawModel(key);
    const r = await call("choose_model", key, m.id);
    if (r === true) toast(tr("{0} servira à partir de maintenant", m.name));
    else {
      M.seen[key] = null;
      if (r === "busy") toast(tr("Un autre téléchargement ou un traitement est en cours."), "warn");
    }
    refreshModels();
  }
  async function download(key, m) {
    if (!m) return;
    delete M.errors[m.id];
    const r = await call("download_model", key, m.id);
    if (r === true) { m.downloading = true; drawModel(key); }
    else if (r === "busy") toast(tr("Un autre téléchargement ou un traitement est en cours."), "warn");
    else refreshModels();
  }
  function removeModel(key) {
    const m = seen(key);
    ask(tr("Supprimer {0} ?", m.name),
      m.own ? tr("La copie faite par l'appli sera supprimée. Pour l'utiliser de nouveau, il faudra rajouter le fichier.")
        : tr("Il faudra le télécharger de nouveau pour l'utiliser."),
      tr("Supprimer"), tr("Garder"), async ok => {
        if (!ok) return;
        const r = await call("delete_model", key, m.id);
        if (r === "busy") toast(tr("Le modèle est utilisé en ce moment : réessayez ensuite."), "warn");
        else if (r === "io") toast(tr("Le modèle n'a pas pu être supprimé entièrement."), "err");
        M.seen[key] = null;
        refreshModels();
      });
  }
  function modelProgress(d) {
    const m = byId(d.key, d.id);
    if (!m) return;
    m.downloading = true; m.have = d.done; m.total = d.total;
    drawModel(d.key);
  }
  async function modelDone(d) {
    const chained = W.chain && d.ok;
    W.chain = chained;
    if (d.ok) toast(d.key === "asr" ? tr("Modèle de transcription installé") : tr("Modèle de compte-rendu installé"));
    else if (d.cancelled) toast(tr("Téléchargement annulé : il reprendra où il s'est arrêté."));
    else {
      toast(d.error || tr("Le téléchargement a échoué."), "err");
      M.errors[d.id] = d.error;
    }
    await refreshModels();
    if (chained) downloadNext();
  }
  async function addModels() {
    M.adding = { done: 0, total: 0, name: "" };
    drawModelButtons();
    const r = await call("add_models");
    if (r === true) return;
    M.adding = null;
    if (r === "busy") toast(tr("Un autre téléchargement ou un traitement est en cours."), "warn");
    drawModelButtons();
  }
  function added(d) {
    M.adding = null;
    if (d.names.length) toast(tr("Ajouté : {0}", d.names.join(", ")));
    else if (d.same.length) toast(tr("Déjà sur ce PC : {0}", d.same.join(", ")));
    if (d.cancelled) toast(tr("Copie annulée"));
    else if (!d.ok) toast(d.error || tr("Le fichier n'a pas été ajouté."), "err");
    refreshModels();
  }

  // --------------------------------------------------- premier lancement
  // L'assistant s'ouvre au démarrage tant qu'un modèle manque.
  const W = { step: 1, chain: false, trying: false, hist: { mic: [], spk: [] } };
  const STEPS = 4;
  function wizStep(n) {
    W.step = n;
    for (const d of document.querySelectorAll(".wstep")) d.hidden = +d.dataset.step !== n;
    setText("wCount", tr("Étape {0} sur {1}", n, STEPS));
    setText("wHead", [tr("Bienvenue dans Meeting AI"), tr("Vos périphériques"), tr("Les modèles d'IA"), tr("Un essai de 8 secondes")][n - 1]);
    if (n === 3) refreshModels();
    if (n === 4 && !W.trying) resetTrial();
    drawWiz();
  }
  function drawWiz() {
    const idle = S.phase === "idle";
    for (const id of ["wMic", "wSpeaker", "wRefresh", "wGo2"]) $(id).disabled = !idle;
    show("wTry", !W.trying);
    show("wTryStop", W.trying);
    $("wTry").disabled = !idle || working();
    $("wBack4").disabled = W.trying;
    drawWizModels();
  }
  function drawWizModels() {
    const list = inUse();
    if (!list.length) return;
    const busy = working();
    const missing = list.filter(m => !m.present);
    const asr = used("asr");
    show("wDl", missing.length > 0 && !busy);
    show("wDlStop", busy && S.phase === "idle");
    setText("wDl", missing.some(m => m.have > 0) ? tr("Reprendre le téléchargement") : missing.length > 1 ? tr("Tout télécharger") : tr("Télécharger"));
    $("wDl").disabled = S.phase !== "idle";
    // l'essai a besoin de la transcription ; le compte-rendu peut attendre
    show("wGo3", !!asr && asr.present && !busy);
    $("wGo3").classList.toggle("primary", !missing.length);
    $("wDl").classList.toggle("primary", true);
    const total = list.filter(m => !m.present).reduce((a, m) => a + m.total - m.have, 0);
    setText("wTotal", total ? tr("{0} à télécharger", mb(total)) : tr("déjà installés"));
  }
  function downloadNext() {
    const next = TASKS.find(k => used(k) && !used(k).present);
    if (!next) { W.chain = false; return; }
    W.chain = true;
    download(next, used(next));
  }
  function resetTrial() {
    show("wResult", false);
    setText("wTry", tr("Essayer"));
    show("wDone", false);
    W.hist = { mic: [], spk: [] };
    drawMeter("wm-mic", W.hist.mic, 0);
    drawMeter("wm-spk", W.hist.spk, 0);
  }
  async function startTrial() {
    resetTrial();
    W.trying = true;
    drawWiz();
    if (!await call("trial")) { W.trying = false; drawWiz(); }
  }
  function trialLevel(d) {
    drawMeter("wm-mic", W.hist.mic, d.me || 0);
    drawMeter("wm-spk", W.hist.spk, d.others || 0);
  }
  // ce que l'essai a entendu, piste par piste
  const HEARD = 0.02;
  function trialDone(d) {
    W.trying = false;
    if (d.cancelled) { resetTrial(); drawWiz(); return; }
    if (!d.ok) { toast(d.error || tr("L'essai a échoué."), "err"); resetTrial(); drawWiz(); return; }
    const verdict = (k, level, words, quiet, good) => {
      const ok = level >= HEARD;
      setText("wv-" + k, ok ? good : quiet);
      $("wv-" + k).className = "wverdict " + (ok ? "ok" : "warn");
      setText("wh-" + k, words ? tr("« {0} »", words) : tr("Aucune parole reconnue."));
      show("wh-" + k, ok);
    };
    if (d.levels.me === null) {
      setText("wv-mic", tr("Pas de micro : seul le son du PC sera enregistré."));
      $("wv-mic").className = "wverdict warn";
      show("wh-mic", false);
    } else {
      verdict("mic", d.levels.me, d.text.me,
        tr("Votre micro n'a presque rien entendu : vérifiez qu'il est branché, choisi et pas coupé."),
        tr("Votre micro fonctionne. Il a entendu :"));
    }
    verdict("spk", d.levels.others, d.text.others,
      tr("Aucun son du PC entendu : vérifiez la sortie choisie et que le son n'est pas coupé."),
      tr("Le son du PC est bien enregistré. Il a entendu :"));
    show("wResult", true);
    setText("wTry", tr("Recommencer"));
    show("wDone", true);
    drawWiz();
  }
  async function openWizardIfNeeded() {
    const list = await call("models");
    if (!list) return;
    drawModels(list);
    if (inUse().some(m => !m.present) && S.phase === "idle") { W.step = 1; go("welcome"); }
  }

  // ---------------------------------------------------------- événements
  const ON = {
    status: drawStatus,
    stage: d => drawStage(d.stage, d.state),
    phase: d => drawPhase(d.phase),
    paused: d => drawPaused(d.paused),
    // les succès sont déjà dits par l'état ; seuls les problèmes interrompent
    toast: d => { if (d.kind === "err" || d.kind === "warn") toast(d.msg, d.kind); },
    gate: d => showGate(d.question),
    reply: gotReply,
    reply_all: gotAll,
    backup: gotBackup,
    chapters: d => { if (S.page === "meeting" && S.meeting && S.meeting.id === d.id && !dirty()) openMeeting(d.id); },
    card: d => { for (const c of ["card", "qCard", "hCard"]) { setText(c + "Text", d.text || ""); show(c, !!d.text); } },
    conflict: d => { show("conflict", d.same); show("wConflict", d.same); },
    devices: d => {
      options("speaker", d.speakers, d.speaker, devices(d.speakers));
      options("mic", d.mics, d.mic, devices(d.mics));
      // pas de micro : seul le son du PC est enregistré
      const none = !d.mics.length;
      for (const id of ["mic", "micLabel", "t-mic"]) show(id, !none);
      show("noMic", none);
      // l'assistant montre les mêmes choix
      options("wSpeaker", d.speakers, d.speaker, devices(d.speakers));
      options("wMic", d.mics, d.mic, devices(d.mics));
      for (const id of ["wMic", "wMicLabel", "wt-mic"]) show(id, !none);
      show("wNoMic", none);
    },
    track_lost: d => show("l-" + d.track, true),
    track_back: d => show("l-" + d.track, false),
    llm: d => show("noLlm", d.ok === false),
    model_progress: modelProgress,
    model_done: modelDone,
    models: refreshModels,
    adding: d => { M.adding = d; drawModelButtons(); },
    added,
    update: d => drawUpdate(d.version),
    marks: d => { S.marks = d.count; drawMarks(); },
    shortcuts: d => drawKeys(d.keys),
    // un clic sur une notification ; une saisie en cours n'est pas perdue
    open_meeting: d => { if (!E.text && !E.summary && S.page !== "settings") openMeeting(d.id); },
    device_refused: () => { if (S.page === "welcome") show("wConflict", true); else go("record"); },
    trial_level: trialLevel,
    trial_done: trialDone,
    me_level: d => drawMeter("vMeter", VO.hist, d.me || 0),
    me_done: meDone,
    confirm_close: d => ask(
      d.phase === "recording" ? tr("Un enregistrement est en cours") : tr("Un traitement est en cours"),
      tr("Si vous fermez, le travail s'arrête. Vous pourrez le reprendre à la prochaine ouverture."),
      tr("Fermer quand même"), tr("Continuer"), ok => {
        if (ok) call("close_window");
        else if (S.gate !== null) { const q = S.gate; S.gate = null; showGate(q); }
      }),
  };

  async function reload() {
    const s = await call("state");
    if (!s) return false;
    S.minutes = s.minutes_language;
    $("wUi").value = s.ui_language;
    ON.devices(s);
    options("language", s.languages, s.language, tongue);
    $("mode").value = s.mode;
    show("conflict", s.conflict);
    show("wConflict", s.conflict);
    for (const k of Object.keys(s.stages)) drawStage(k, s.stages[k]);
    drawStatus(s.status);
    drawPhase(s.phase);
    drawPaused(s.paused);
    S.marks = s.marks; drawMarks();
    setNotes(s.notes);
    for (const k of s.lost) show("l-" + k, true);
    showGate(s.gate);
    setText("version", s.version ? tr("Version {0}", s.version) : "");
    setText("aVersion", s.version ? tr("version {0}", s.version) : "");
    drawUpdate(s.update);
    ON.llm({ ok: s.llm });
    ON.card({ text: s.card });
    return true;
  }
  async function loop() {
    for (;;) {
      const p = await call("poll");
      if (p) {
        for (const e of p.events) {
          // un événement mal formé n'arrête pas la boucle
          try { if (ON[e.name]) ON[e.name](e.data); } catch (x) { console.error(e.name, x); }
        }
        if (p.phase === "recording") {
          setText("time", clock(p.elapsed));
          drawLevels(S.paused ? {} : p.levels);
        }
      }
      await new Promise(r => setTimeout(r, S.phase === "recording" ? 100 : 250));
    }
  }

  function wire() {
    for (const id of ["m-mic", "m-spk", "wm-mic", "wm-spk", "vMeter"])
      for (let i = 0; i < BARS; i++) $(id).append(el("i"));
    for (const b of document.querySelectorAll("[data-go]"))
      b.addEventListener("click", () => go(b.dataset.go));
    const on = (id, f) => $(id).addEventListener("click", f);
    on("start", () => { $("start").disabled = true;
      call("start", $("aPeople").value, $("aWords").value, $("rTemplate").value, $("rLabel").value, $("aTitle").value).then(ok => {
        if (!ok) { $("start").disabled = S.phase !== "idle"; return; }
        // la réunion suivante a ses propres participants
        $("aPeople").value = $("aWords").value = $("rLabel").value = $("aTitle").value = "";
        CAL.filled = null;
        $("rTemplate").value = "";
        $("aboutBox").open = false;
      }); });
    on("stop", async () => { $("stop").disabled = true; await saveNotes(); call("stop"); });
    $("notes").addEventListener("input", () => {
      setText("notesState", "");
      clearTimeout(NOTE.timer);
      NOTE.timer = setTimeout(saveNotes, 700);
    });
    on("pause", () => call("pause"));
    on("pauseWork", () => call("pause"));
    on("cPick", async () => {
      const c = await call("calendar", "pick");
      if (c === "invalid") toast(tr("Ce fichier n'est pas un calendrier .ics."), "err");
      else if (c) drawCalendar(c);
    });
    on("cForget", async () => drawCalendar(await call("calendar", "forget")));
    $("cEvents").addEventListener("change", () => useEvent(CAL.events[$("cEvents").value]));
    on("cancelWork", () => call("cancel"));
    on("startNext", async () => {
      $("startNext").disabled = true;
      showGate(null);
      if (!await call("start")) $("startNext").disabled = !["busy", "finishing"].includes(S.phase);
    });
    on("cancel", () => ask(tr("Annuler l'enregistrement ?"),
      tr("La capture s'arrête et rien n'est lancé. L'audio déjà enregistré est conservé."),
      tr("Arrêter"), tr("Continuer"), ok => { if (ok) call("cancel"); }));
    on("mark", async () => {
      const at = await call("mark");
      if (at !== null) { toast(tr("Moment marqué à {0}", clock(at))); }
    });
    on("import", async () => { if (await call("import_audio")) go("record"); });
    on("refresh", () => call("refresh_devices"));
    on("pPlay", toggle);
    $("pSeek").addEventListener("input", () => { P.dragging = true; setText("pTime", mmss(+$("pSeek").value)); });
    $("pSeek").addEventListener("change", () => { P.dragging = false; if (P.ready) seekTo(+$("pSeek").value); });
    $("pRate").addEventListener("change", () => { for (const a of P.els) a.playbackRate = +$("pRate").value; });
    on("sEdit", () => editSummary(true));
    on("sCancel", () => editSummary(false));
    on("sSave", saveSummary);
    on("tEdit", () => editText(true));
    on("tCancel", () => editText(false));
    on("tSave", saveText);
    // Entrée passe à la ligne suivante au lieu de couper la phrase
    $("mSegs").addEventListener("keydown", e => {
      if (e.key !== "Enter" || !E.text || !e.target.classList.contains("say")) return;
      e.preventDefault();
      const next = e.target.parentElement.nextElementSibling;
      if (next) next.querySelector(".say").focus();
    });
    on("mRename", () => askName(tr("Renommer la réunion"), tr("Titre"), S.meeting.title, 120,
      tr("Laissez vide pour revenir à la date."), async v => {
        const r = await edit("rename", v);
        if (r) { applyMeeting(r); toast(tr("Réunion renommée")); }
      }));
    on("mAbout", openAbout);
    on("actCopy", copyActions);
    $("sMake").addEventListener("change", () => { const k = $("sMake").value; $("sMake").value = ""; makeText(k); });
    for (const id of ["actShow", "actWho"]) $(id).addEventListener("change", drawActions);
    on("tAgain", transcribeAgain);
    $("qForm").addEventListener("submit", e => { e.preventDefault(); sendQuestion(); });
    on("qStop", () => call("cancel"));
    on("mDelete", deleteMeeting);
    on("sCopy", copySummary);
    on("tCopy", copyText);
    on("mWord", exportWord);
    on("mPdf", exportPdf);
    on("bPick", async () => {
      const r = await call("backup", "pick");
      if (r === "inside") toast(tr("Choisissez un dossier en dehors de celui des enregistrements"), "err");
      else if (r) drawBackup(r);
    });
    on("bNow", () => startBackup("now"));
    for (const b of $("aLinks").children) {
      b.onclick = async () => { if (await call("open", b.dataset.open) === false) toast(tr("Ouverture impossible."), "err"); };
    }
    on("bBack", () => ask(tr("Restaurer les réunions ?"),
      tr("Les réunions de la sauvegarde qui ne sont plus sur ce PC reviennent, y compris celles que vous avez supprimées. Celles qui sont ici ne changent pas."), tr("Restaurer"), tr("Annuler"), yes => { if (yes) startBackup("restore"); }));
    on("bStop", () => call("cancel"));
    on("dCancel", () => $("aboutDlg").close());
    on("dSave", () => saveAbout(false));
    on("dRewrite", () => saveAbout(true));
    on("vMe", recordMe);
    on("vStop", () => call("cancel"));
    on("nameYes", () => named(true));
    on("nameNo", () => named(false));
    $("nameInput").addEventListener("keydown", e => { if (e.key === "Enter") { e.preventDefault(); named(true); } });
    $("nameDlg").addEventListener("cancel", e => { e.preventDefault(); named(false); });
    on("mNext", () => { S.last = S.meeting.id; resume(S.meeting.id); });
    on("restart", () => call("restart"));
    on("checkLlm", () => go("settings"));
    on("mAdd", addModels);
    on("wAdd", addModels);
    on("mAddStop", () => call("cancel_download"));
    $("sLanguage").addEventListener("change", () => { if (SET.models.asr) drawModel("asr"); });
    for (const k of TASKS) {
      $("mp-" + k).addEventListener("change", () => pickModel(k));
      on("md-" + k, () => download(k, seen(k)));
      on("mx-" + k, () => call("cancel_download"));
      on("mr-" + k, () => removeModel(k));
    }
    $("setForm").addEventListener("submit", e => { e.preventDefault(); saveSettings(); });
    on("setUndo", () => { if (SET.saved) fillSettings(SET.saved); });
    $("sPreset").addEventListener("change", () => {
      const i = $("sPreset").value;
      if (i !== "custom") $("sPrompt").value = SET.presets[+i].text;
      show("tplDelete", i !== "custom" && +i >= SET.apps.length);
    });
    $("sPrompt").addEventListener("input", syncPreset);
    on("tplSave", keepTemplate);
    on("tplDelete", dropTemplate);
    $("hForm").addEventListener("submit", e => { e.preventDefault(); askAll(); });
    on("hStop", () => call("cancel"));
    on("prep", prepareNext);
    on("chMake", async () => {
      const id = S.meeting.id;
      $("chMake").disabled = true;
      if (await call("chapters", id)) toast(tr("Découpage en cours : quelques secondes"));
      else drawChapterButton();
    });
    $("label").addEventListener("change", () => { drawMeetings(); drawAll(); });
    on("sRecPick", () => pickFolder("record_dir", "sRecDir"));
    on("sOutPick", () => pickFolder("output_dir", "sOutDir"));
    on("askYes", () => answered(true));
    on("askNo", () => answered(false));
    $("ask").addEventListener("cancel", e => { e.preventDefault(); answered(false); });
    for (const id of ["mic", "speaker", "language", "mode"])
      $(id).addEventListener("change", async () => {
        if (!await call("set_option", id, $(id).value)) reload();
      });
    for (const [id, key] of [["wMic", "mic"], ["wSpeaker", "speaker"]])
      $(id).addEventListener("change", async () => {
        if (!await call("set_option", key, $(id).value)) reload();
      });
    // l'assistant
    on("wLater", () => go("home"));
    on("wGo1", () => wizStep(2));
    on("wBack2", () => wizStep(1));
    on("wRefresh", () => call("refresh_devices"));
    on("wGo2", () => wizStep(3));
    on("wBack3", () => wizStep(2));
    on("wDl", downloadNext);
    on("wDlStop", () => { W.chain = false; call("cancel_download"); });
    on("wGo3", () => wizStep(4));
    on("wBack4", () => wizStep(3));
    on("wTry", startTrial);
    on("wTryStop", () => call("cancel"));
    on("wDone", () => { toast(tr("Tout est prêt")); go("home"); });
    $("wUi").addEventListener("change", async () => {
      const l = $("wUi").value;
      const next = { ui_language: l, minutes_language: l };
      // comme au premier lancement sur un Windows anglais (config::first) :
      // Whisper réglé sur le français traduirait à moitié l'anglais
      if (["fr", "auto"].includes($("language").value)) next.language = l === "fr" ? "fr" : "auto";
      const r = await call("save_settings", next);
      if (r && r.ok) newLanguage("welcome"); else reload();
    });
    on("sWizard", () => { W.step = 2; go("welcome"); });
    $("q").addEventListener("input", () => { searchSoon(200); drawMeetings(); });
    // un fichier déposé ne doit pas remplacer la page
    for (const n of ["dragover", "drop"])
      document.addEventListener(n, e => e.preventDefault());
  }

  async function boot() {
    api = window.pywebview.api;
    wire();
    // la langue d'abord : rien ne s'affiche avant (.wait)
    const s = await call("state");
    if (s) Lang.set(s.ui_language);
    Lang.page(document);
    document.documentElement.classList.remove("wait");
    const back = sessionStorage.getItem("page");
    sessionStorage.removeItem("page");
    go(back || "home");
    while (!await reload()) await new Promise(r => setTimeout(r, 500));
    loop();
    openWizardIfNeeded();
  }
  if (window.pywebview && window.pywebview.api && window.pywebview.api.poll) boot();
  else window.addEventListener("pywebviewready", boot, { once: true });
})();

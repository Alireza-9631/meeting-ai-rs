//! Planning, streaming, cancel and saving, with a fake model.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use meetingai_core::session::MINUTES;
use meetingai_core::Session;
use serde_json::{json, Value};
use summary::{summarize, summarize_session, Event, Generation, Llm, Options, Stop, MAP_PROMPT, MERGE_PROMPT};

/// One token per word. Answers "Résumé de N mots." (plus a thinking block
/// if asked), streamed word by word.
struct Fake {
    limit: usize,
    prompts: Vec<String>,
    think: bool,
    stop: Stop,
    answer: Option<String>,
    cancel_on_call: Option<(usize, Arc<AtomicBool>)>,
}

impl Fake {
    fn new(limit: usize) -> Self {
        Self { limit, prompts: Vec::new(), think: false, stop: Stop::End, answer: None, cancel_on_call: None }
    }
}

impl Llm for Fake {
    fn name(&self) -> String {
        "fake-7b".into()
    }
    fn context_limit(&self) -> usize {
        self.limit
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> anyhow::Result<Generation> {
        assert!(
            self.count_tokens(prompt) + max_tokens <= self.limit,
            "prompt too big for the model: {}",
            self.count_tokens(prompt)
        );
        self.prompts.push(prompt.to_string());
        if let Some((n, flag)) = &self.cancel_on_call {
            if self.prompts.len() == *n {
                flag.store(true, Ordering::SeqCst);
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return Ok(Generation { text: String::new(), stop: Stop::Cancelled });
        }
        let body = self.answer.clone().unwrap_or_else(|| format!("Résumé de {} mots.", self.count_tokens(prompt)));
        let raw = if self.think { format!("<think>je réfléchis</think>\n{body}") } else { body };
        let mut v = summary::Visible::default();
        for w in raw.split_inclusive(' ') {
            if let Some(p) = v.push(w.as_bytes()) {
                on_text(&p);
            }
        }
        Ok(Generation { text: raw, stop: self.stop })
    }
}

fn transcript(lines: usize) -> String {
    (0..lines).map(|i| format!("[{:02}:{:02}] Moi: phrase numéro {i} de la réunion\n", i / 60, i % 60)).collect()
}

fn run(llm: &mut Fake, text: &str) -> (anyhow::Result<summary::Minutes>, Vec<Event>) {
    let mut events = Vec::new();
    let r = summarize(llm, text, "", &Options::default(), &AtomicBool::new(false), &mut |e| events.push(e));
    (r, events)
}

#[test]
fn short_meeting_is_one_streamed_call_with_the_default_prompt() {
    let mut llm = Fake::new(8192);
    let (r, events) = run(&mut llm, &transcript(20));
    let m = r.unwrap();
    assert_eq!((m.calls, m.truncated), (1, false));
    assert!(llm.prompts[0].starts_with("Analyse ce dialogue de réunion"));
    assert!(llm.prompts[0].contains("\"\"\"\n[00:00] Moi: phrase numéro 0"));
    assert_eq!(events[0], Event::Writing);
    let streamed: String =
        events.iter().filter_map(|e| if let Event::Text(t) = e { Some(t.as_str()) } else { None }).collect();
    assert_eq!(streamed, m.text);
    assert!(m.text.starts_with("Résumé de"));
}

#[test]
fn long_meeting_is_summarised_in_parts_that_fit_then_merged() {
    // 400 lines × 9 words = 3600 tokens; the model holds 3000
    let mut llm = Fake::new(3000);
    let (r, events) = run(&mut llm, &transcript(400));
    let m = r.unwrap();
    let parts = events.iter().filter(|e| matches!(e, Event::Part(..))).count();
    assert!(parts >= 2, "{events:?}");
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Part(_, n) if *n == parts)).count(), parts);
    for p in &llm.prompts[..parts] {
        assert!(p.starts_with(MAP_PROMPT));
    }
    let last = llm.prompts.last().unwrap();
    assert!(last.starts_with("Analyse ce dialogue") && last.contains(MERGE_PROMPT), "{last}");
    assert!(last.contains("--- Extrait 1 ---") && last.contains(&format!("--- Extrait {parts} ---")));
    // every line of the meeting went into exactly one part
    for i in [0, 199, 399] {
        let needle = format!("phrase numéro {i} de");
        assert_eq!(llm.prompts[..parts].iter().filter(|p| p.contains(&needle)).count(), 1, "line {i}");
    }
    assert_eq!(m.calls, parts + 1);
    assert!(events.contains(&Event::Merging));
}

#[test]
fn very_long_meeting_merges_in_rounds() {
    // the parts' summaries are too long together: merged in groups first
    let mut llm = Fake::new(3000);
    llm.answer = Some("mot ".repeat(700));
    let (r, events) = run(&mut llm, &transcript(1500));
    r.unwrap();
    let merges = llm.prompts.iter().filter(|p| p.starts_with(MERGE_PROMPT)).count();
    assert!(merges >= 1, "no intermediate merge: {} calls", llm.prompts.len());
    assert!(events.iter().filter(|e| **e == Event::Merging).count() >= 2);
}

#[test]
fn a_model_that_will_not_shorten_gets_three_rounds_then_a_cut() {
    // each merge answer is ~45 % of a group: rounds only halve the count, and even one
    // summary is longer than the final call's room
    let mut llm = Fake::new(3000);
    llm.answer = Some("mot ".repeat(900));
    let (r, events) = run(&mut llm, &transcript(10_500));
    let m = r.unwrap();
    assert_eq!(events.iter().filter(|e| **e == Event::Merging).count(), 4, "3 rounds + the final call");
    assert!(m.truncated, "the cut must be visible");
}

#[test]
fn merging_stops_when_the_model_does_not_shorten() {
    let mut llm = Fake::new(3000);
    llm.answer = Some("mot ".repeat(1500)); // a group of one summary gives as long a summary
    let (r, events) = run(&mut llm, &transcript(1500));
    assert!(r.unwrap().truncated);
    assert_eq!(
        events.iter().filter(|e| **e == Event::Merging).count(),
        3,
        "round 1 only drops the part headers, round 2 changes nothing: stop"
    );
}

#[test]
fn thinking_never_reaches_the_minutes_or_the_page() {
    let mut llm = Fake::new(8192);
    llm.think = true;
    let (r, events) = run(&mut llm, &transcript(5));
    assert!(r.unwrap().text.starts_with("Résumé"));
    assert!(!events.iter().any(|e| matches!(e, Event::Text(t) if t.contains("réfléchis") || t.contains('<'))));
}

#[test]
fn a_cut_answer_is_kept_but_flagged() {
    let mut llm = Fake::new(8192);
    llm.stop = Stop::Length;
    assert!(run(&mut llm, &transcript(5)).0.unwrap().truncated);
}

#[test]
fn an_empty_answer_is_an_error() {
    let mut llm = Fake::new(8192);
    llm.answer = Some("<think>rien</think>  ".into());
    let e = run(&mut llm, &transcript(5)).0.unwrap_err().to_string();
    assert!(e.contains("Réponse vide"), "{e}");
}

#[test]
fn cancel_stops_between_parts() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut llm = Fake::new(3000);
    llm.cancel_on_call = Some((1, flag.clone()));
    let r = summarize(&mut llm, &transcript(400), "", &Options::default(), &flag, &mut |_| {});
    assert!(r.unwrap_err().is::<summary::Cancelled>());
    assert_eq!(llm.prompts.len(), 1, "no call after the cancel");
}

#[test]
fn nothing_to_summarise_and_tiny_models_are_refused() {
    assert!(run(&mut Fake::new(8192), "  \n ").0.unwrap_err().to_string().contains("Aucun texte"));
    assert!(run(&mut Fake::new(1000), "x").0.unwrap_err().to_string().contains("trop petit"));
    // 2048 answer + 64 margin leaves 200: too little room for any transcript
    assert!(run(&mut Fake::new(2312), "x").0.unwrap_err().to_string().contains("trop petit"));
}

#[test]
fn split_keeps_every_line_once_and_cuts_giant_lines() {
    let llm = Fake::new(1000);
    let text = format!("a b\n{}\nc d\n", "x ".repeat(50));
    let parts = summary::split(&llm, &text, 10);
    assert_eq!(parts.concat().split_whitespace().count(), text.split_whitespace().count());
    assert!(parts.iter().all(|p| llm.count_tokens(p) <= 10), "{parts:?}");
    // every line length around the budget
    let text: String = (1..=25).map(|n| format!("{}\n", "y ".repeat(n))).collect();
    let parts = summary::split(&llm, &text, 10);
    assert!(parts.iter().all(|p| llm.count_tokens(p) <= 10), "{parts:?}");
    assert_eq!(parts.concat().split_whitespace().count(), text.split_whitespace().count());
}

#[test]
fn only_minutes_edited_by_hand_are_set_aside() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    std::fs::write(s.folder.join(MINUTES), r#"{"text": "Ancien\n", "truncated": false, "edited": false}"#).unwrap();
    let saved = summarize_session(
        &mut s,
        &mut Fake::new(8192),
        "",
        "",
        &Options::default(),
        None,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(saved.kept_edit, None);
}

// ---------------------------------------------------------------- session

fn session(dir: &std::path::Path) -> Session {
    let mut s = Session::create(dir, "meeting", "2026-01-02_03-04-05").unwrap();
    s.save_transcript("[00:01] Moi: Bonjour\n[00:03] Autres: Salut\n", &json!([]));
    s.update([("state", json!("transcribed")), ("active", Value::Null)]);
    s
}

fn manifest(s: &Session) -> Value {
    serde_json::from_slice(&std::fs::read(s.folder.join("session.json")).unwrap()).unwrap()
}

#[test]
fn session_gets_its_minutes_and_exports() {
    let d = tempfile::tempdir().unwrap();
    let out = d.path().join("Comptes-rendus");
    let mut s = session(d.path());
    let saved = summarize_session(
        &mut s,
        &mut Fake::new(8192),
        "Résume.",
        "",
        &Options::default(),
        Some((&out, "meeting", true)),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(s.minutes_text().unwrap(), format!("{}\n", saved.minutes.text));
    let m = manifest(&s);
    assert_eq!((m["state"].as_str(), &m["active"]), (Some("summarized"), &Value::Null));
    let names: Vec<_> = saved.exports.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["meeting_2026-01-02_03-04-05_minutes.txt", "meeting_2026-01-02_03-04-05_minutes.md"]);
    let md = std::fs::read_to_string(&saved.exports[1]).unwrap();
    assert!(md.contains("**LLM :** fake-7b") && md.contains("[00:03] Autres: Salut"));
    assert_eq!(saved.kept_edit, None);
}

#[test]
fn regenerating_never_loses_minutes_edited_by_hand() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    std::fs::write(s.folder.join(MINUTES), r#"{"text": "Corrigé à la main\n", "truncated": false, "edited": true}"#)
        .unwrap();
    for round in 1..=2 {
        let saved = summarize_session(
            &mut s,
            &mut Fake::new(8192),
            "",
            "",
            &Options::default(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        if round == 1 {
            let kept = saved.kept_edit.unwrap();
            assert!(std::fs::read_to_string(kept).unwrap().contains("Corrigé à la main"));
        } else {
            assert_eq!(saved.kept_edit, None, "the new minutes were not edited: nothing to keep");
        }
    }
    assert!(s.minutes_text().unwrap().starts_with("Résumé"));
}

#[test]
fn truncated_flag_reaches_the_file() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    let mut llm = Fake::new(8192);
    llm.stop = Stop::Length;
    summarize_session(&mut s, &mut llm, "", "", &Options::default(), None, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    let v: Value = serde_json::from_slice(&std::fs::read(s.folder.join(MINUTES)).unwrap()).unwrap();
    assert_eq!(v["truncated"], true);
}

#[test]
fn failure_is_offered_again_but_cancel_is_not() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    let mut llm = Fake::new(8192);
    llm.answer = Some(" ".into());
    assert!(summarize_session(
        &mut s,
        &mut llm,
        "",
        "",
        &Options::default(),
        None,
        &AtomicBool::new(false),
        &mut |_| {}
    )
    .is_err());
    assert_eq!(manifest(&s)["active"], "llm");
    assert!(!s.folder.join(MINUTES).exists());
    let mut llm = Fake::new(8192);
    let r = summarize_session(&mut s, &mut llm, "", "", &Options::default(), None, &AtomicBool::new(true), &mut |_| {});
    assert!(r.unwrap_err().is::<summary::Cancelled>());
    assert!(llm.prompts.is_empty(), "the model was called after the cancel");
    assert_eq!(manifest(&s)["active"], Value::Null);
    assert_eq!(manifest(&s)["state"], "transcribed");
}

#[test]
fn what_is_known_goes_to_every_part_and_above_the_minutes() {
    let about = summary::About {
        facts: String::new(),
        block: "CONNU".into(),
        header: "**Participants :** Joséphine\n\n".into(),
        names: "Joséphine".into(),
        notes: "\n\nNOTES".into(),
    };
    let opts = Options { about, ..Default::default() };
    for (lines, limit) in [(5, 8192), (400, 4096)] {
        let mut llm = Fake::new(limit);
        llm.answer = Some("Josphine valide.".into());
        let mut events = Vec::new();
        let m = summarize(&mut llm, &transcript(lines), "MA CONSIGNE", &opts, &AtomicBool::new(false), &mut |e| {
            events.push(e)
        })
        .unwrap();
        assert_eq!(m.text, "**Participants :** Joséphine\n\nJoséphine valide.");
        let head = events.iter().position(|e| *e == Event::Writing).unwrap() + 1;
        assert_eq!(events[head], Event::Text("**Participants :** Joséphine\n\n".into()));
        assert_eq!(events.iter().filter(|e| matches!(e, Event::Text(t) if t.starts_with("**Part"))).count(), 1);
        assert!(llm.prompts[0].contains("\n\nCONNU"));
        assert!(llm.prompts.last().unwrap().starts_with("MA CONSIGNE\n\nCONNU\n\nNOTES"));
        assert_eq!(llm.prompts.iter().filter(|p| p.contains("NOTES")).count(), 1);
        assert_eq!(llm.prompts.len() > 1, lines == 400);
    }
}

#[test]
fn the_template_of_the_meeting_comes_before_the_usual_one() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    let (o, c) = (Options::default(), AtomicBool::new(false));
    for (own, want) in [("", "USUEL"), ("LE SIEN", "LE SIEN")] {
        s.update([("template_text", json!(own))]);
        let mut llm = Fake::new(8192);
        summarize_session(&mut s, &mut llm, "USUEL", "", &o, None, &c, &mut |_| {}).unwrap();
        assert!(llm.prompts[0].starts_with(want), "{}", llm.prompts[0]);
    }
}

#[test]
fn the_meeting_and_the_usual_words_are_told() {
    let d = tempfile::tempdir().unwrap();
    let mut s = session(d.path());
    s.update([("participants", json!("Marc, DRH"))]);
    let mut llm = Fake::new(8192);
    let (o, c) = (Options::default(), AtomicBool::new(false));
    summarize_session(&mut s, &mut llm, "", "Lerian", &o, None, &c, &mut |_| {}).unwrap();
    assert!(llm.prompts[0].contains("- Participants : Marc, DRH\n") && llm.prompts[0].contains(" : Lerian\n"));
    assert!(s.minutes_text().unwrap().starts_with("**Participants :** Marc, DRH\n\n"));
}

/// Answers in order; "boom" fails, "cut:" runs out of room, "stop" cancels.
/// Keeps each prompt with its draw and the room for its answer.
struct Script {
    limit: usize,
    answers: Vec<&'static str>,
    seed: u32,
    asked: Vec<(String, u32, usize)>,
    slow: u64,
}

impl Llm for Script {
    fn name(&self) -> String {
        "script".into()
    }
    fn context_limit(&self) -> usize {
        self.limit
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
    fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }
    fn generate(
        &mut self,
        prompt: &str,
        max: usize,
        _cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> anyhow::Result<Generation> {
        assert!(self.count_tokens(prompt) + max + 64 <= self.limit, "prompt too big");
        std::thread::sleep(std::time::Duration::from_millis(self.slow));
        let a = self.answers[self.asked.len()];
        self.asked.push((prompt.to_string(), self.seed, max));
        let (text, stop) = match a {
            "boom" => anyhow::bail!("plus de mémoire GPU"),
            "stop" => ("", Stop::Cancelled),
            _ => a.strip_prefix("cut:").map_or((a, Stop::End), |t| (t, Stop::Length)),
        };
        on_text(text);
        Ok(Generation { text: text.into(), stop })
    }
}

type Ran = (anyhow::Result<summary::Minutes>, Vec<Event>, Vec<(String, u32, usize)>);

fn twice_with(answers: &[&'static str], limit: usize, slow: u64, opts: Options) -> Ran {
    let mut llm = Script { limit, answers: answers.to_vec(), seed: 0, asked: Vec::new(), slow };
    let mut events = Vec::new();
    let r = summarize(&mut llm, &transcript(20), "Résume en anglais.", &opts, &AtomicBool::new(false), &mut |e| {
        events.push(e)
    });
    (r, events, llm.asked)
}

fn twice(answers: &[&'static str]) -> Ran {
    twice_with(answers, 8192, 0, Options { two_drafts: true, ..Options::default() })
}

#[test]
fn two_drafts_with_two_draws_become_one_text() {
    let opts = Options {
        two_drafts: true,
        about: summary::About { header: "**Participants :** Zoé\n\n".into(), ..Default::default() },
        ..Options::default()
    };
    let (r, events, asked) = twice_with(&["Premier jet", "Second jet", "Les deux"], 8192, 0, opts);
    let m = r.unwrap();
    assert_eq!((m.text.as_str(), m.calls, m.truncated), ("**Participants :** Zoé\n\nLes deux", 3, false));
    assert_eq!(asked[0].0, asked[1].0, "the same request twice");
    assert_eq!([asked[0].1, asked[1].1], [summary::SEED, summary::SEED + 100], "two draws");
    // the user's own instruction decides the language and the form
    let last = &asked[2].0;
    assert!(last.contains("Résume en anglais.") && last.contains("Premier jet") && last.contains("Second jet"));
    assert!(!last.contains("phrase numéro"), "the transcript is not read a third time");
    assert_eq!(asked[2].2, 3072, "both together may be longer");
    // the drafts are not shown: only the header and the final text
    let want = [
        Event::Draft(1),
        Event::Draft(2),
        Event::Combining,
        Event::Writing,
        Event::Text("**Participants :** Zoé\n\n".into()),
        Event::Text("Les deux".into()),
    ];
    assert_eq!(events, want);
}

#[test]
fn whatever_goes_wrong_after_the_first_draft_it_is_kept() {
    let all: [(&[&'static str], usize); 6] = [
        (&["Premier jet", "boom"], 2),
        (&["Premier jet", ""], 2),
        (&["Premier jet", "cut:Second"], 2),
        (&["Premier jet", "Second jet", "boom"], 3),
        (&["Premier jet", "Second jet", ""], 3),
        (&["Premier jet", "Second jet", "cut:Les d"], 3),
    ];
    for (answers, calls) in all {
        let (r, events, _) = twice(answers);
        let m = r.unwrap();
        assert_eq!((m.text.as_str(), m.calls, m.truncated), ("Premier jet", calls, false), "{answers:?}");
        assert_eq!(events.last(), Some(&Event::Text("Premier jet".into())), "{answers:?}");
    }
    // the first one itself: cut is said, a failure is an error
    let m = twice(&["cut:Premier"]).0.unwrap();
    assert_eq!((m.text.as_str(), m.calls, m.truncated), ("Premier", 1, true));
    assert!(twice(&["boom"]).0.unwrap_err().to_string().contains("mémoire"));
}

#[test]
fn cancel_during_any_of_the_three_leaves_no_minutes() {
    for answers in [&["stop"][..], &["Un", "stop"], &["Un", "Deux", "stop"]] {
        let (r, events, _) = twice(answers);
        assert!(r.unwrap_err().is::<summary::Cancelled>(), "{answers:?}");
        assert!(!events.contains(&Event::Writing), "{answers:?}");
    }
}

#[test]
fn a_slow_card_or_a_small_context_keeps_one_draft() {
    let opts = Options { two_drafts: true, draft_max: std::time::Duration::from_millis(5), ..Options::default() };
    let m = twice_with(&["Premier jet"], 8192, 30, opts).0.unwrap();
    assert_eq!((m.text.as_str(), m.calls), ("Premier jet", 1));
    // the transcript fits, but not both texts with a longer answer
    let long: &'static str = Box::leak("mot ".repeat(400).trim().to_string().into_boxed_str());
    let opts = Options { two_drafts: true, max_tokens: 1000, ..Options::default() };
    let m = twice_with(&[long, long], 2200, 0, opts).0.unwrap();
    assert_eq!((m.text.as_str(), m.calls, m.truncated), (long, 2, false));
}

#[test]
fn a_meeting_in_parts_is_written_once() {
    let mut llm = Fake::new(2600);
    let opts = Options { two_drafts: true, ..Options::default() };
    let mut events = Vec::new();
    summarize(&mut llm, &transcript(600), "", &opts, &AtomicBool::new(false), &mut |e| events.push(e)).unwrap();
    assert!(events.contains(&Event::Merging) && !events.iter().any(|e| matches!(e, Event::Draft(_))));
}

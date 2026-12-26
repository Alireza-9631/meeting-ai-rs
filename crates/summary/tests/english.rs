//! Minutes written in English: no French instruction reaches the model,
//! which would answer in French. One language for the whole program: this
//! file has its own.

use std::sync::atomic::AtomicBool;

use meetingai_core::text::Segment;
use meetingai_core::{lang, Session};
use summary::compose::{compose, Kind};
use summary::{about::About, across::Source, chapters::chapters, prepare::prepare};
use summary::{summarize, Generation, Llm, Options, Stop};

struct Fake {
    limit: usize,
    prompts: Vec<String>,
}

impl Llm for Fake {
    fn name(&self) -> String {
        "fake".into()
    }
    fn context_limit(&self) -> usize {
        self.limit
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
    fn generate(&mut self, p: &str, _: usize, _: &AtomicBool, _: &mut dyn FnMut(&str)) -> anyhow::Result<Generation> {
        self.prompts.push(p.into());
        Ok(Generation { text: "[1] First subject\n[40] Second subject".into(), stop: Stop::End })
    }
}

#[test]
fn the_model_is_asked_in_english() {
    lang::set("fr", "en");
    let no = AtomicBool::new(false);
    let mut llm = Fake { limit: 6000, prompts: vec![] };
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::create(dir.path(), "a", "2026-12-22_14-00-59").unwrap();
    s.update([
        ("title", "Budget".into()),
        ("participants", "Mark, chair".into()),
        ("words", "Lerian".into()),
        ("notes", "Delivery on Monday".into()),
    ]);
    let about = About::of(&s, "");
    assert!(about.block.contains("- Date of the recording : Tuesday 22 December 2026"), "{}", about.block);
    assert_eq!(about.header, "**Participants:** Mark, chair\n\n");

    // short (two drafts), then long (parts and merging)
    let opts = Options { two_drafts: true, about, ..Options::default() };
    let text: String = (0..60).map(|i| format!("[00:{i:02}] Me: sentence number {i}\n")).collect();
    summarize(&mut llm, &text, "", &opts, &no, &mut |_| {}).unwrap();
    assert_eq!(llm.prompts.len(), 3);
    assert!(llm.prompts[2].contains("Merge them into ONE text"));
    summarize(&mut llm, &text.repeat(40), "", &opts, &no, &mut |_| {}).unwrap();
    assert!(
        llm.prompts.iter().any(|p| p.starts_with("Here is a PART"))
            && llm.prompts.last().unwrap().contains("--- Extract 1 ---")
    );

    let segs: Vec<Segment> = (0..60)
        .map(|i| Segment {
            start: f64::from(i) * 10.0,
            end: f64::from(i) * 10.0 + 9.0,
            speaker: "Me".into(),
            text: "word".into(),
        })
        .collect();
    chapters(&mut llm, &segs, &no, &mut |_, _| {}).unwrap();
    for k in [Kind::Mail, Kind::Short] {
        compose(&mut llm, k, "## Decisions\n- Yes", "", &no, &mut |_, _| {}).unwrap();
    }
    let list = [Source { id: "a".into(), name: "Budget".into(), minutes: "Yes".into(), segs: vec![] }];
    let r = prepare(&mut llm, &list, &[(0, "Send it".into())], &no).unwrap();
    assert!(r.text.contains("### Tasks still open\n- Send it [1]"), "{}", r.text);
    assert!(prepare(&mut llm, &list, &[], &no).unwrap().text.ends_with("### Tasks still open\nNone.\n"));

    let many: Vec<(usize, String)> = (0..200).map(|i| (0, format!("task {i}"))).collect();
    let long = prepare(&mut llm, &list, &many, &no).unwrap().text;
    assert!(long.contains("\nAnd ") && long.ends_with(" more, on the Actions page.\n"), "{long}");

    for p in &llm.prompts {
        assert!(!p.chars().any(|c| "éèêàçùôî«»".contains(c)), "{p}");
        assert!(p.contains("English") || p.starts_with("Here are the summaries"), "{p}");
    }

    // a translation into French is still possible, and the screen is French
    compose(&mut llm, Kind::French, "## Decisions\n- Yes", "", &no, &mut |_, _| {}).unwrap();
    assert!(llm.prompts.last().unwrap().contains("en français"));
    assert_eq!(Kind::French.title(), "Compte-rendu en français");
}

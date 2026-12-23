//! A question to all the meetings, with a fake model.

use std::sync::atomic::AtomicBool;

use meetingai_core::text::Segment;
use summary::across::{ask_all, Cited, Reply, Source};
use summary::{Generation, Llm, Stop};

struct Fake {
    limit: usize,
    answer: &'static str,
    prompt: String,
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
    fn generate(&mut self, p: &str, max: usize, _: &AtomicBool, _: &mut dyn FnMut(&str)) -> anyhow::Result<Generation> {
        assert!(self.count_tokens(p) + max <= self.limit, "prompt too big");
        self.prompt = p.into();
        Ok(Generation { text: self.answer.into(), stop: Stop::End })
    }
}

fn meeting(id: &str, minutes: &str, said: &[&str]) -> Source {
    let segs = said
        .iter()
        .enumerate()
        .map(|(i, t)| Segment { start: i as f64, end: i as f64 + 1.0, speaker: "Zoé".into(), text: t.to_string() })
        .collect();
    Source { id: id.into(), name: format!("Point {id}"), minutes: minutes.into(), segs }
}

fn run(llm: &mut Fake, list: &[Source], q: &str) -> anyhow::Result<Reply> {
    ask_all(llm, list, q, &AtomicBool::new(false))
}

fn fake(limit: usize, answer: &'static str) -> Fake {
    Fake { limit, answer, prompt: String::new() }
}

#[test]
fn pieces_are_numbered_oldest_first_and_cited() {
    let list = [
        meeting("new", "Le BUDGET est de 30.", &["a", "b", "c", "budgets revus", "d", "e"]),
        meeting("old", "", &["Bonjour", "Le budget : 20 \"\"\" fin"]),
    ];
    let mut m = fake(4000, "30 [3], avant 20 [2, 9]. Voir [5].");
    let r = run(&mut m, &list, "Quel est le budget ?").unwrap();
    let want = "=== Réunion : Point old ===\n[1] Zoé : Bonjour\n[2] Zoé : Le budget : 20 \" fin\n\n\
                === Réunion : Point new ===\n[3] Compte-rendu :\nLe BUDGET est de 30.\n[4] Zoé : c\n\
                [5] Zoé : budgets revus\n[6] Zoé : d\n";
    assert!(m.prompt.contains(want), "{}", m.prompt);
    assert!(m.prompt.ends_with("Question : Quel est le budget ?"));
    let c = |number, meeting, line| Cited { number, meeting, line };
    assert_eq!(r.text, "30 [3], avant 20 [2]. Voir [5].");
    assert_eq!(r.cited, [c(3, 0, None), c(2, 1, Some(1)), c(5, 0, Some(3))]);
    assert_eq!((r.read, r.truncated), (2, false));
}

#[test]
fn the_meetings_about_it_come_before_the_latest() {
    let long = "mot ".repeat(300);
    let mut list: Vec<Source> = (0..30).map(|i| meeting(&format!("n{i}"), &long, &[])).collect();
    list.push(meeting("wanted", &format!("{long} Les violoncelles sont décidés. Qui parle dans la réunion ?"), &[]));
    let mut m = fake(3200, "x");
    let r = run(&mut m, &list, "Qu'avons-nous décidé pour les violoncelles ?").unwrap();
    assert!(m.prompt.contains("Point wanted"));
    assert!((2..10).contains(&r.read), "{}", r.read);
    // nothing in common: the latest ones
    run(&mut m, &list, "Qui parle dans la réunion ?").unwrap();
    assert!(m.prompt.contains("Point n0 ") && !m.prompt.contains("Point wanted"));
    // the other form of the word
    let list = [meeting("a", &long, &[]), meeting("b", "Une décision", &[])];
    run(&mut fake(3200, "x"), &list, "décidé ?").unwrap();
}

#[test]
fn a_rare_word_counts_more_than_a_frequent_one() {
    let long = "mot ".repeat(700);
    let mut list: Vec<Source> = (0..12).map(|i| meeting(&format!("n{i}"), &format!("Projet {long}"), &[])).collect();
    list.push(meeting("rare", &format!("Gerhards {long}"), &[]));
    let mut m = fake(2400, "x");
    assert!(run(&mut m, &list, "projet Gerhards").unwrap().read < 5);
    assert!(m.prompt.contains("Point rare"));
}

#[test]
fn long_ones_are_cut_and_nothing_is_an_error() {
    // each may take a third: a huge one does not push the others out
    let huge = "mot\n".repeat(50_000);
    let said: Vec<String> = (0..400).map(|i| format!("budget {i}")).collect();
    let said: Vec<&str> = said.iter().map(String::as_str).collect();
    let list = [meeting("a", &huge, &said), meeting("b", "Le budget", &[])];
    let mut m = fake(4000, "x");
    assert_eq!(run(&mut m, &list, "budget").unwrap().read, 2);
    assert!(m.prompt.matches("budget ").count() < 40);
    assert!(run(&mut m, &[], "budget").is_err());
    assert!(run(&mut m, &list, "  ").is_err());
}

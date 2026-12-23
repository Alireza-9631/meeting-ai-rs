//! Questions about a meeting, with a fake model.

use std::sync::atomic::{AtomicBool, Ordering};

use meetingai_core::text::Segment;
use summary::ask::{ask, Reply, MAX_QUESTION, NOTHING};
use summary::{Cancelled, Generation, Llm, Stop};

/// One token per word; gives `answers` in turn, the last one again and again.
struct Fake {
    limit: usize,
    answers: Vec<(&'static str, Stop)>,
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
    fn generate(
        &mut self,
        prompt: &str,
        max: usize,
        cancel: &AtomicBool,
        _: &mut dyn FnMut(&str),
    ) -> anyhow::Result<Generation> {
        assert!(self.count_tokens(prompt) + max <= self.limit, "prompt too big: {}", self.count_tokens(prompt));
        self.prompts.push(prompt.into());
        if cancel.load(Ordering::SeqCst) {
            return Ok(Generation { text: String::new(), stop: Stop::Cancelled });
        }
        let (text, stop) = self.answers[(self.prompts.len() - 1).min(self.answers.len() - 1)];
        Ok(Generation { text: text.into(), stop })
    }
}

fn fake(limit: usize, answers: &[&'static str]) -> Fake {
    Fake { limit, answers: answers.iter().map(|a| (*a, Stop::End)).collect(), prompts: vec![] }
}

fn lines(n: usize) -> Vec<Segment> {
    (0..n)
        .map(|i| Segment {
            start: i as f64,
            end: i as f64 + 1.0,
            speaker: "Zoé".into(),
            text: format!("mot{i}\n \"\"\" fin"),
        })
        .collect()
}

fn run(llm: &mut Fake, segs: &[Segment], q: &str) -> anyhow::Result<Reply> {
    ask(llm, segs, q, "FAITS", &AtomicBool::new(false), &mut |_, _| {})
}

#[test]
fn a_short_meeting_is_one_call() {
    let mut m = fake(8000, &["<think>hum</think>Douze [2, 9]."]);
    let r = run(&mut m, &lines(3), " Combien\nde violons ? ").unwrap();
    assert_eq!(r, Reply { text: "Douze [2].".into(), lines: vec![2], truncated: false });
    assert_eq!(m.prompts.len(), 1);
    let p = &m.prompts[0];
    // numbered from 1, one line each, and the text cannot close its quotes
    assert!(p.contains("\n[1] Zoé : mot0 \" fin\n[2] Zoé : mot1 \" fin\n[3] "), "{p}");
    assert_eq!(p.matches("\"\"\"").count(), 2);
    assert!(p.contains("FAITS") && p.ends_with("Question : Combien de violons ?"));
}

#[test]
fn a_long_meeting_is_read_in_parts() {
    let segs = lines(1200);
    let mut m = fake(3300, &["RIEN.", "Le prix [700].", "**RIEN**", "Il coûte cher [700]."]);
    let mut seen = Vec::new();
    let r = ask(&mut m, &segs, "Quel prix ?", "", &AtomicBool::new(false), &mut |i, n| seen.push((i, n))).unwrap();
    assert_eq!((r.text.as_str(), r.lines.clone(), r.truncated), ("Il coûte cher [700].", vec![700], false));
    assert_eq!(seen, [(1, 3), (2, 3), (3, 3)]);
    // every line was read once, and the last call sees only the useful notes
    let read: String = m.prompts[..3].concat();
    assert!((1..=1200).all(|i| read.matches(&format!("\n[{i}] ")).count() == 1));
    assert!(m.prompts[3].contains("\"\"\"\nLe prix [700].\n\"\"\"") && !m.prompts[3].contains("RIEN"));
    // nothing anywhere: said without another call
    let mut m = fake(3300, &["RIEN"]);
    let r = run(&mut m, &segs, "Quel prix ?").unwrap();
    assert_eq!((r.text.as_str(), m.prompts.len()), (NOTHING, 3));
}

#[test]
fn a_cut_answer_says_so() {
    let mut m = Fake { limit: 8000, answers: vec![("Douze", Stop::Length)], prompts: vec![] };
    assert!(run(&mut m, &lines(3), "Combien ?").unwrap().truncated);
}

#[test]
fn what_cannot_be_answered_is_refused() {
    let mut m = fake(8000, &["Oui."]);
    assert!(run(&mut m, &lines(3), " \n ").is_err());
    assert!(run(&mut m, &lines(3), &"x".repeat(MAX_QUESTION + 1)).is_err());
    assert!(run(&mut m, &[], "Combien ?").is_err());
    assert!(m.prompts.is_empty());
    let e = ask(&mut m, &lines(3), "Combien ?", "", &AtomicBool::new(true), &mut |_, _| {}).unwrap_err();
    assert!(e.is::<Cancelled>());
}

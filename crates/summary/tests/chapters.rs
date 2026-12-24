//! Chapters from the answers of a fake model.

use std::sync::atomic::AtomicBool;

use meetingai_core::text::Segment;
use summary::chapters::{chapters, Chapter};
use summary::{Generation, Llm, Stop};

/// Gives its answers one after the other, then the last one again.
struct Fake {
    limit: usize,
    answers: Vec<&'static str>,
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
    fn generate(&mut self, p: &str, max: usize, _: &AtomicBool, _: &mut dyn FnMut(&str)) -> anyhow::Result<Generation> {
        assert!(self.count_tokens(p) + max <= self.limit, "prompt too big");
        let a = self.answers[self.prompts.len().min(self.answers.len() - 1)];
        self.prompts.push(p.into());
        Ok(Generation { text: a.into(), stop: Stop::End })
    }
}

/// `n` lines of 10 seconds, from the 5th second.
fn segs(n: usize) -> Vec<Segment> {
    (0..n)
        .map(|i| {
            let start = 5.0 + i as f64 * 10.0;
            Segment { start, end: start + 10.0, speaker: "Zoé".into(), text: format!("On parle ici du sujet {i}") }
        })
        .collect()
}

fn run(limit: usize, answers: &[&'static str], n: usize) -> (Result<Vec<Chapter>, String>, Vec<String>) {
    let mut m = Fake { limit, answers: answers.to_vec(), prompts: vec![] };
    let r = chapters(&mut m, &segs(n), &AtomicBool::new(false), &mut |_, _| {});
    (r.map_err(|e| e.to_string()), m.prompts)
}

fn list(answer: &'static str) -> Vec<(f64, String)> {
    run(9000, &[answer], 60).0.unwrap_or_default().into_iter().map(|c| (c.start, c.title)).collect()
}

fn want(l: &[(f64, &str)]) -> Vec<(f64, String)> {
    l.iter().map(|c| (c.0, c.1.to_string())).collect()
}

#[test]
fn answers_are_put_in_order_and_cleaned() {
    let got =
        list("Voici :\n- **[31] « Budget »**\n[4] : Ouverture.\n[99] Ailleurs\n[0] Rien\n[40]\n[45] budget\n[50] Fin");
    assert_eq!(got, want(&[(5.0, "Ouverture"), (305.0, "Budget"), (495.0, "Fin")]));
    // too close to the one before
    assert_eq!(list("[1] A b\n[3] C d\n[4] E f"), want(&[(5.0, "A b"), (35.0, "E f")]));
}

#[test]
fn a_line_copied_is_not_a_title() {
    let got = list("[1] Début\n[10] On parle ici du\n[20] Zoé : autre\n[30] Sujet 29");
    assert_eq!(got, want(&[(5.0, "Début"), (295.0, "Sujet 29")]));
}

#[test]
fn a_long_meeting_is_read_in_parts() {
    let (r, prompts) = run(1700, &["[1] Un\n[20] Deux", "[150] Trois"], 200);
    assert!(prompts.len() >= 2 && prompts[0].contains("une PARTIE"));
    assert!(prompts.iter().any(|p| p.contains("[200] Zoé")));
    let titles: Vec<_> = r.unwrap().into_iter().map(|c| c.title).collect();
    assert_eq!(titles, ["Un", "Deux", "Trois"]);
    let (_, prompts) = run(9000, &["x"], 200);
    assert!(prompts.len() == 1 && prompts[0].contains("- 11 chapitres"), "one for three minutes");
}

#[test]
fn one_subject_or_too_little_is_an_error() {
    assert!(run(9000, &["[1] Tout"], 60).0.unwrap_err().contains("Un seul sujet"));
    let (r, prompts) = run(9000, &["[1] Tout"], 1);
    assert!(r.unwrap_err().contains("trop courte") && prompts.is_empty());
}

#[test]
fn two_hours_are_not_read_at_once_even_if_they_fit() {
    let (_, prompts) = run(100_000, &["[1] Un"], 2000);
    assert!(prompts.len() >= 2 && prompts.iter().all(|p| p.split_whitespace().count() < 10_500));
    // each part is asked for its share: 111 chapters for 333 minutes
    let asked = |p: &String| p.split("- ").find_map(|x| x.split(" chapitres environ").next()?.parse::<usize>().ok());
    let total: usize = prompts.iter().filter_map(asked).sum();
    assert!((111..=111 + prompts.len()).contains(&total), "{total}");
}

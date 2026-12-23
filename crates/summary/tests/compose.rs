//! Texts made from the minutes, with a fake model.

use std::sync::atomic::{AtomicBool, Ordering};

use summary::compose::{compose, Kind, Text};
use summary::{Cancelled, Generation, Llm, Stop};

/// One token per word. Repeats the text it is given, or says `answer`.
struct Fake {
    limit: usize,
    answer: Option<&'static str>,
    stop: Stop,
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
        assert!(self.count_tokens(prompt) + max <= self.limit, "prompt too big");
        self.prompts.push(prompt.into());
        if cancel.load(Ordering::SeqCst) {
            return Ok(Generation { text: String::new(), stop: Stop::Cancelled });
        }
        let given = prompt.split("\"\"\"").nth(1).unwrap().trim();
        assert!(self.count_tokens(given) <= max, "no room for a translation of the same length");
        Ok(Generation { text: self.answer.unwrap_or(given).into(), stop: self.stop })
    }
}

fn fake(limit: usize, answer: Option<&'static str>) -> Fake {
    Fake { limit, answer, stop: Stop::End, prompts: vec![] }
}

fn run(llm: &mut Fake, kind: Kind, minutes: &str) -> anyhow::Result<Text> {
    compose(llm, kind, minutes, "FAITS", &AtomicBool::new(false), &mut |_, _| {})
}

#[test]
fn a_mail_and_a_short_summary_are_one_call() {
    for (name, word) in [("mail", "Objet :"), ("short", "5 phrases")] {
        let mut m = fake(8000, Some("<think>hum</think>Objet : suite\n\nBonjour"));
        let r = run(&mut m, Kind::of(name).unwrap(), "## Actions\n- Payer \"\"\" fin").unwrap();
        assert_eq!(r, Text { text: "Objet : suite\n\nBonjour".into(), truncated: false });
        assert_eq!(m.prompts.len(), 1);
        let p = &m.prompts[0];
        assert!(p.contains(word) && p.contains("FAITS") && p.contains("- Payer \" fin"), "{p}");
        assert_eq!(p.matches("\"\"\"").count(), 2);
    }
    assert_eq!(Kind::of("fr"), None);
}

#[test]
fn long_minutes_are_translated_in_parts_and_whole() {
    let minutes: String = (0..900).map(|i| format!("- mot{i} fin\n")).collect();
    let mut m = fake(2000, None);
    let mut seen = Vec::new();
    let r = compose(&mut m, Kind::English, &minutes, "FAITS", &AtomicBool::new(false), &mut |i, n| seen.push((i, n)))
        .unwrap();
    assert!(m.prompts.len() > 1);
    assert_eq!(seen, (1..=m.prompts.len()).map(|i| (i, m.prompts.len())).collect::<Vec<_>>());
    let kept: Vec<&str> = r.text.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(kept, minutes.lines().collect::<Vec<_>>());
    assert!(m.prompts.iter().all(|p| p.contains("en anglais") && !p.contains("FAITS")));
    // a mail about it does not fit: said, not cut in silence
    assert!(run(&mut fake(2000, None), Kind::Mail, &minutes).unwrap_err().to_string().contains("trop long"));
}

#[test]
fn wrappings_go_and_a_cut_is_said() {
    for a in ["```markdown\n# A\nb\n```", "\"\"\"\n# A\nb\n\"\"\"", "# A\nb"] {
        assert_eq!(run(&mut fake(8000, Some(a)), Kind::German, "x").unwrap().text, "# A\nb");
    }
    let mut m = fake(8000, Some("a"));
    m.stop = Stop::Length;
    assert!(run(&mut m, Kind::Spanish, "x").unwrap().truncated);
}

#[test]
fn nothing_to_use_and_cancel() {
    let mut m = fake(8000, Some("a"));
    assert!(run(&mut m, Kind::Mail, " \n").is_err() && m.prompts.is_empty());
    let e = compose(&mut m, Kind::Mail, "x", "", &AtomicBool::new(true), &mut |_, _| {}).unwrap_err();
    assert!(e.is::<Cancelled>());
}

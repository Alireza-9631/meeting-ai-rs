//! What the next meeting must know.

use std::sync::atomic::AtomicBool;

use summary::across::{Cited, Reply, Source};
use summary::prepare::prepare;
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

fn meeting(name: &str, minutes: &str) -> Source {
    Source { id: name.into(), name: name.into(), minutes: minutes.into(), segs: vec![] }
}

fn run(m: &mut Fake, list: &[Source], tasks: &[(usize, String)]) -> anyhow::Result<Reply> {
    prepare(m, list, tasks, &AtomicBool::new(false))
}

fn fake(limit: usize, answer: &'static str) -> Fake {
    Fake { limit, answer, prompt: String::new() }
}

#[test]
fn the_latest_minutes_are_read_and_the_tasks_are_copied() {
    let mut list: Vec<Source> = (0..7).map(|i| meeting(&format!("M{i}"), &format!("texte {i}"))).collect();
    list[1].minutes = " ".into(); // no minutes: not read, not counted
    let mut m = fake(4000, "### Dernières décisions\n- Oui [5]. Non [6].");
    let tasks = [(0, "Appeler\nMarc (Zoé)".to_string()), (6, "Vieille".to_string())];
    let r = run(&mut m, &list, &tasks).unwrap();
    let want = "=== Réunion : M5 ===\n[1] Compte-rendu :\ntexte 5\n\n=== Réunion : M4 ===\n[2]";
    assert!(m.prompt.contains(want), "{}", m.prompt);
    assert!(m.prompt.contains("=== Réunion : M0 ===\n[5]") && !m.prompt.contains("texte 6"));
    assert!(!m.prompt.contains("Vieille"), "the model does not see the tasks");
    assert_eq!(
        r.text,
        "### Dernières décisions\n- Oui [5]. Non.\n\n### Tâches encore ouvertes\n- Appeler Marc (Zoé) [5]\n- Vieille [6]\n"
    );
    let c = |number, meeting| Cited { number, meeting, line: None };
    assert_eq!((r.cited, r.read), (vec![c(5, 0), c(6, 6)], 5));
}

#[test]
fn long_minutes_leave_room_and_nothing_is_an_error() {
    let list = [meeting("a", &"mot\n".repeat(9000)), meeting("b", "court"), meeting("c", &"mot\n".repeat(9000))];
    let r = run(&mut fake(3000, "x"), &list, &[]).unwrap();
    assert!(r.read >= 2, "{}", r.read);
    assert!(r.text.ends_with("### Tâches encore ouvertes\nAucune.\n"));
    let many: Vec<_> = (0..33).map(|i| (0, format!("t{i}"))).collect();
    let r = run(&mut fake(3000, "x"), &list, &many).unwrap();
    assert!(r.text.contains("- t29 [") && !r.text.contains("- t30 "));
    assert!(r.text.ends_with("Et 3 autres, sur la page Actions.\n"));
    assert!(run(&mut fake(3000, "x"), &[meeting("a", "")], &[]).is_err());
    assert!(run(&mut fake(300, "x"), &list, &[]).is_err());
}

//! Demo backends: two tone "devices", a fake Whisper and a fake summary
//! model that writes word by word. Used by the API tests and by the
//! `page` example (the real page in a browser, without models).
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use engine::models::Models;
use engine::{Backends, DeviceInfo, DeviceList, Settings};
use meetingai_core::card::Memory;
use meetingai_core::lang::{w, writes_english};
use recorder::device::Tone;
use recorder::{Clock, Device, RealClock};
use summary::{Generation, Llm, Stop};
use transcribe::voices::{Block, Group, Listen, Voices};
use transcribe::{Asr, Piece};

pub struct Demo {
    pub clock: Arc<dyn Clock>,
    /// Pause between two words of the minutes (0 in tests).
    pub word_ms: u64,
    pub llm_ready: Arc<AtomicBool>,
    /// False: the PC has no microphone at all.
    pub has_mic: Arc<AtomicBool>,
    /// If set, the summary model is ready when the one in use is installed.
    pub models: Option<Arc<Models>>,
    /// GB free on a 16 GB graphics card.
    pub card_free: Option<u64>,
    /// Whisper hears no words.
    pub deaf: Arc<AtomicBool>,
    /// The voice models are there (see [`DemoVoices`]).
    pub voices: Arc<AtomicBool>,
    /// The Recycle Bin: a folder (None: it refuses).
    pub bin: Option<std::path::PathBuf>,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            clock: Arc::new(RealClock::default()),
            word_ms: 0,
            llm_ready: Arc::new(AtomicBool::new(true)),
            has_mic: Arc::new(AtomicBool::new(true)),
            models: None,
            card_free: None,
            deaf: Arc::new(AtomicBool::new(false)),
            voices: Arc::new(AtomicBool::new(false)),
            bin: None,
        }
    }
}

fn dev(label: &str, name: &str) -> DeviceInfo {
    DeviceInfo { label: label.into(), name: name.into() }
}

impl Backends for Demo {
    fn devices(&self) -> Result<DeviceList> {
        let mic = self.has_mic.load(Ordering::SeqCst);
        Ok(DeviceList {
            outputs: vec![dev("Haut-parleurs   ·a1b2c3", "Haut-parleurs"), dev("Casque   ·d4e5f6", "Casque")],
            mics: if mic {
                vec![dev("Micro interne   ·0a0b0c (mono)", "Micro interne"), dev("Casque   ·1a1b1c (mono)", "Casque")]
            } else {
                vec![]
            },
            default_output: Some("Haut-parleurs   ·a1b2c3".into()),
            default_mic: mic.then(|| "Micro interne   ·0a0b0c (mono)".into()),
        })
    }
    fn open(&self, _output: &str, mic: Option<&str>) -> (Box<dyn Device>, Option<Box<dyn Device>>) {
        let mic = mic.map(|_| Box::new(Tone { hz: 440.0, amp: 0.2, clock: self.clock.clone() }) as Box<dyn Device>);
        (Box::new(Tone { hz: 330.0, amp: 0.3, clock: self.clock.clone() }), mic)
    }
    fn clock(&self) -> Arc<dyn Clock> {
        self.clock.clone()
    }
    fn card(&self) -> Option<Memory> {
        self.card_free.map(|f| Memory { free: f << 30, total: 16 << 30 })
    }
    fn load_asr(&self, _s: &Settings, _warn: &mut dyn FnMut(String)) -> Result<engine::AsrPair> {
        Ok((Box::new(DemoAsr(0, self.deaf.load(Ordering::SeqCst))), None))
    }
    fn voices(&self) -> Option<Box<dyn Voices>> {
        self.voices.load(Ordering::SeqCst).then(|| Box::new(DemoVoices) as _)
    }
    /// A file that says so does not load.
    fn check_model(&self, _: &str, file: &std::path::Path) -> Result<()> {
        anyhow::ensure!(!std::fs::read(file)?.ends_with(b"broken"), "no");
        Ok(())
    }
    fn recycle(&self, paths: &[std::path::PathBuf]) -> std::io::Result<()> {
        let bin = self.bin.as_ref().ok_or(std::io::ErrorKind::PermissionDenied)?;
        std::fs::create_dir_all(bin)?;
        paths.iter().try_for_each(|p| std::fs::rename(p, bin.join(p.file_name().unwrap())))
    }
    fn load_llm(&self, _s: &Settings) -> Result<Box<dyn Llm>> {
        Ok(Box::new(DemoLlm(self.word_ms)))
    }
    fn llm_ready(&self, s: &Settings) -> bool {
        match &self.models {
            Some(m) => m.active("llm", s).is_some_and(|m| m.present()),
            None => self.llm_ready.load(Ordering::SeqCst),
        }
    }
}

/// The models of a test or of the demo page: `(id, name, files)`, the files
/// as (name, content, address, whether the fingerprint is right).
pub type DemoFile = (&'static str, Vec<u8>, String, bool);

pub fn entry(key: &str, id: &str, needs_mb: u64, files: &[DemoFile]) -> serde_json::Value {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    let sha = |b: &[u8]| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
    json!({
        "id": id, "task": key, "engine": if key == "asr" { "whisper.cpp" } else { "llama.cpp" },
        "name": format!("Modèle {id}"),
        "note": {"fr": "Pour essayer la page.", "en": "To try the page."},
        "languages": {"fr": "français et anglais", "en": "English and French"},
        "licence": "MIT", "needs_mb": needs_mb,
        "files": files.iter().map(|(name, body, url, good)| json!({
            "name": name, "url": url, "size": body.len(),
            "sha256": if *good { sha(body) } else { "0".repeat(64) },
        })).collect::<Vec<_>>(),
    })
}

pub fn list(number: u64, models: &[serde_json::Value]) -> String {
    serde_json::json!({"format": 1, "number": number, "models": models}).to_string()
}

/// The demo microphone (a quiet tone) is one person, always the same. Any
/// other sound is two: one until 28 s, another after.
pub struct DemoVoices;

impl Voices for DemoVoices {
    fn open(&self) -> Result<Box<dyn Listen>> {
        Ok(Box::new(Self))
    }
}

impl Listen for DemoVoices {
    fn listen(&mut self, pcm: &[f32], _: &dyn Fn() -> bool) -> Result<Block> {
        let end = pcm.len() as f64 / 16_000.0;
        let person = |p: usize| Group { seconds: 12.0, print: (0..3).map(|i| f32::from(u8::from(i == p))).collect() };
        let peak = pcm.iter().fold(0f32, |m, x| m.max(x.abs()));
        Ok(if peak < 0.25 {
            Block { groups: vec![person(0)], turns: vec![(0.0, end, 0)] }
        } else if end <= 28.0 {
            Block { groups: vec![person(1)], turns: vec![(0.0, end, 0)] }
        } else {
            Block { groups: vec![person(1), person(2)], turns: vec![(0.0, 28.0, 0), (28.0, end, 1)] }
        })
    }
}

struct DemoAsr(usize, bool);

impl Asr for DemoAsr {
    fn name(&self) -> String {
        "demo".into()
    }
    fn transcribe(&mut self, pcm: &[f32], _o: &transcribe::Options) -> Result<Vec<Piece>> {
        self.0 += 1;
        let end = pcm.len() as f64 / 16_000.0;
        if self.1 {
            return Ok(vec![]);
        }
        Ok(vec![Piece {
            start: 0.0,
            end,
            text: format!("{} {}.", w("Bonjour, ceci est la phrase", "Hello, this is sentence"), self.0),
        }])
    }
}

fn english(prompt: &str) -> &'static str {
    if prompt.contains("Question :") {
        "The budget is **€20,000** [1]:\n- approved by everyone [1, 2]\n- to be reviewed in March [99]."
    } else if prompt.contains("into chapters") {
        "[1] Budget for the year\n[2] Launch date"
    } else if prompt.contains("Prepare the next meeting") {
        "### Latest decisions\n- The budget is approved [1].\n\n### Open points\n- Choose the supplier [1].\n\n### To discuss\n- Which quote do we keep? [1]"
    } else {
        "## Decisions\n- The budget of **€20,000** is approved.\n- The launch is set for *3 March*.\n\n\
         ## Action items\n| Task | Owner | Deadline |\n| --- | --- | --- |\n\
         | Send the minutes | Mark | Friday |\n| Book the room | Julie | not specified |\n\n\
         ## Open points\n1. Choose the supplier\n   - two quotes received\n2. Review the schedule\n\n\
         > Next meeting: Thursday at 10."
    }
}

struct DemoLlm(u64);

impl Llm for DemoLlm {
    fn name(&self) -> String {
        "demo-llm".into()
    }
    fn context_limit(&self) -> usize {
        8192
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4 + 1
    }
    fn generate(
        &mut self,
        prompt: &str,
        _max: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation> {
        let mut text = String::new();
        let words = "## Décisions\n- Le budget de **20 000 €** est validé.\n- Le lancement est fixé au *3 mars*.\n\n\
                     ## Actions\n| Tâche | Responsable | Échéance |\n| --- | --- | --- |\n\
                     | Envoyer le compte-rendu | Marc | vendredi |\n| Réserver la salle | Julie | non précisé |\n\n\
                     ## Points ouverts\n1. Choisir le prestataire\n   - deux devis reçus\n2. Revoir le planning\n\n\
                     > Prochaine réunion : jeudi 10 h.";
        let words = if writes_english() {
            english(prompt)
        } else if prompt.contains("Question :") {
            "Le budget est de **20 000 €** [1] :\n- validé par tous [1, 2]\n- à revoir en mars [99]."
        } else if prompt.contains("en chapitres") {
            "[1] Budget de l'année\n[2] Date du lancement"
        } else if prompt.contains("Prépare la prochaine") {
            "### Dernières décisions\n- Le budget est validé [1].\n\n### Points en suspens\n- Choisir le prestataire [1].\n\n### À aborder\n- Quel devis retenir ? [1]"
        } else {
            words
        };
        for w in words.split_inclusive(' ') {
            if cancel.load(Ordering::SeqCst) {
                return Ok(Generation { text, stop: Stop::Cancelled });
            }
            on_text(w);
            text.push_str(w);
            std::thread::sleep(Duration::from_millis(self.0));
        }
        Ok(Generation { text, stop: Stop::End })
    }
}

//! Demo backends: two tone "devices", a fake Whisper and a fake summary
//! model that writes word by word. Used by the API tests and by the
//! `page` example (the real page in a browser, without models).
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use engine::{Backends, DeviceInfo, DeviceList, Settings};
use meetingai_core::card::Memory;
use recorder::device::Tone;
use recorder::{Clock, Device, RealClock};
use summary::{Generation, Llm, Stop};
use transcribe::{Asr, Piece};

pub struct Demo {
    pub clock: Arc<dyn Clock>,
    /// Pause between two words of the minutes (0 in tests).
    pub word_ms: u64,
    pub llm_ready: Arc<AtomicBool>,
    /// False: the PC has no microphone at all.
    pub has_mic: Arc<AtomicBool>,
    /// If set, the summary model is ready when this file is there.
    pub llm_file: Option<std::path::PathBuf>,
    /// GB free on a 16 GB graphics card.
    pub card_free: Option<u64>,
    /// Whisper hears no words.
    pub deaf: Arc<AtomicBool>,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            clock: Arc::new(RealClock::default()),
            word_ms: 0,
            llm_ready: Arc::new(AtomicBool::new(true)),
            has_mic: Arc::new(AtomicBool::new(true)),
            llm_file: None,
            card_free: None,
            deaf: Arc::new(AtomicBool::new(false)),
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
    fn load_llm(&self, _s: &Settings) -> Result<Box<dyn Llm>> {
        Ok(Box::new(DemoLlm(self.word_ms)))
    }
    fn llm_ready(&self) -> bool {
        match &self.llm_file {
            Some(f) => f.is_file(),
            None => self.llm_ready.load(Ordering::SeqCst),
        }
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
        Ok(vec![Piece { start: 0.0, end, text: format!("Bonjour, ceci est la phrase {}.", self.0) }])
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
        _p: &str,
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

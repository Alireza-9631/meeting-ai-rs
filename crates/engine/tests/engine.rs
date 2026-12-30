//! The engine with fake devices (tones on the real clock: real recordings)
//! and fake models: phases, run modes, the gate, cancel, pause, resume,
//! import, closing.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use engine::{Backends, DeviceInfo, DeviceList, Engine, Phase, Settings};
use meetingai_core::card::Memory;
use meetingai_core::{config, library, Session};
use recorder::device::Tone;
use recorder::{Clock, Device, RealClock};
use serde_json::{json, Value};
use summary::{Generation, Llm, Stop};
use transcribe::ahead::Ahead;
use transcribe::voices::{Block, Group, Listen, Voices};
use transcribe::{Asr, Piece};

// ------------------------------------------------------------------ fakes

#[derive(Default)]
struct Knobs {
    prompts: Mutex<Vec<String>>,
    asr_fails: AtomicBool,
    no_devices: AtomicBool,
    /// Outputs but no microphone at all.
    no_mics: AtomicBool,
    /// The mic label each recording was opened with.
    opened_mic: Mutex<Vec<Option<String>>>,
    /// The summary model writes slowly until cancelled.
    llm_slow: AtomicBool,
    /// Helpers started during a recording, and ended.
    ahead: Mutex<Vec<PathBuf>>,
    ahead_ended: AtomicUsize,
    ahead_hears: AtomicBool,
    /// The voice models are there: they hear someone else after 28 s.
    voices: AtomicBool,
    /// Free memory of the 16 GB card at each check, the last one repeated.
    card: Mutex<Vec<f64>>,
    /// The summary model runs on a graphics card.
    gpu: AtomicBool,
    asr_loads: AtomicUsize,
    llm_loads: AtomicUsize,
}

struct Fakes {
    clock: Arc<dyn Clock>,
    knobs: Arc<Knobs>,
}

fn dev(label: &str, name: &str) -> DeviceInfo {
    DeviceInfo { label: label.into(), name: name.into() }
}

impl Backends for Fakes {
    fn devices(&self) -> Result<DeviceList> {
        if self.knobs.no_devices.load(Ordering::SeqCst) {
            return Ok(DeviceList::default());
        }
        Ok(DeviceList {
            outputs: vec![dev("Haut-parleurs   ·a1", "Haut-parleurs"), dev("Casque   ·b2", "Casque")],
            mics: if self.knobs.no_mics.load(Ordering::SeqCst) {
                vec![]
            } else {
                vec![dev("Micro interne   ·c3 (mono)", "Micro interne"), dev("Casque   ·d4 (mono)", "Casque")]
            },
            // not the first one: the default must be picked by name
            default_output: Some("Casque   ·b2".into()),
            default_mic: (!self.knobs.no_mics.load(Ordering::SeqCst)).then(|| "Micro interne   ·c3 (mono)".into()),
        })
    }
    fn open(&self, _output: &str, mic: Option<&str>) -> (Box<dyn Device>, Option<Box<dyn Device>>) {
        self.knobs.opened_mic.lock().unwrap().push(mic.map(String::from));
        let mic = mic.map(|_| Box::new(Tone { hz: 440.0, amp: 0.3, clock: self.clock.clone() }) as Box<dyn Device>);
        (Box::new(Tone { hz: 330.0, amp: 0.3, clock: self.clock.clone() }), mic)
    }
    fn clock(&self) -> Arc<dyn Clock> {
        self.clock.clone()
    }
    fn load_asr(&self, _s: &Settings, warn: &mut dyn FnMut(String)) -> Result<engine::AsrPair> {
        self.knobs.asr_loads.fetch_add(1, Ordering::SeqCst);
        if self.knobs.asr_fails.load(Ordering::SeqCst) {
            bail!("Modèle de transcription introuvable.");
        }
        warn("GPU indisponible (test). Repli CPU.".into());
        Ok((Box::new(FakeAsr(0)), None))
    }
    fn card(&self) -> Option<Memory> {
        let mut c = self.knobs.card.lock().unwrap();
        let free = if c.len() > 1 { c.remove(0) } else { *c.first()? };
        Some(Memory { free: (free * 1073741824.0) as u64, total: 16 << 30 })
    }
    /// A helper that, told to stop, says it heard the whole PC sound.
    fn ahead(&self, folder: &Path, s: &Settings) -> Option<Ahead> {
        self.knobs.ahead.lock().unwrap().push(folder.into());
        let (mut from_app, to_helper) = std::io::pipe().unwrap();
        let (from_helper, mut to_app) = std::io::pipe().unwrap();
        let (k, folder, opts) = (self.knobs.clone(), folder.to_path_buf(), transcribe::Options::from_config(s));
        std::thread::spawn(move || {
            from_app.read_to_end(&mut Vec::new()).unwrap();
            let pc = Session::load(&folder).unwrap().audio().spk.filter(|_| k.ahead_hears.load(Ordering::SeqCst));
            if let Some(pcm) = pc.and_then(|p| audio::decode_16k_mono(&p).ok()) {
                let key = transcribe::ahead::key(&pcm, &opts);
                let said = json!({"key": key, "pieces": [[0.0, 0.5, "Entendu pendant."]]});
                let _ = writeln!(to_app, "{}\n{said}", json!({"asr": "fake"}));
            }
            k.ahead_ended.fetch_add(1, Ordering::SeqCst);
        });
        Ahead::connect(Box::new(to_helper), Box::new(from_helper), &json!({})).ok()
    }
    fn voices(&self) -> Option<Box<dyn Voices>> {
        self.knobs.voices.load(Ordering::SeqCst).then(|| Box::new(TwoPeople) as _)
    }
    fn recycle(&self, _: &[PathBuf]) -> std::io::Result<()> {
        panic!("nothing is deleted here")
    }
    fn load_llm(&self, _s: &Settings) -> Result<Box<dyn Llm>> {
        self.knobs.llm_loads.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeLlm(self.knobs.clone())))
    }
    fn llm_ready(&self, _: &Settings) -> bool {
        true
    }
}

struct TwoPeople;

impl Voices for TwoPeople {
    fn open(&self) -> Result<Box<dyn Listen>> {
        Ok(Box::new(Self))
    }
}

impl Listen for TwoPeople {
    fn listen(&mut self, _: &[f32], _: &dyn Fn() -> bool) -> Result<Block> {
        std::thread::sleep(Duration::from_millis(500)); // after Whisper
        let group = |seconds, x, y| Group { seconds, print: vec![x, y] };
        let groups = vec![group(28.0, 1.0, 0.0), group(12.0, 0.0, 1.0)];
        Ok(Block { groups, turns: vec![(0.0, 28.0, 0), (28.0, 40.0, 1)] })
    }
}

struct FakeAsr(usize);

impl Asr for FakeAsr {
    fn name(&self) -> String {
        "fake".into()
    }
    fn transcribe(&mut self, pcm: &[f32], _o: &transcribe::Options) -> Result<Vec<Piece>> {
        self.0 += 1;
        let end = pcm.len() as f64 / 16_000.0;
        Ok(vec![Piece { start: 0.0, end, text: format!("Phrase {}.", self.0) }])
    }
}

struct FakeLlm(Arc<Knobs>);

impl Llm for FakeLlm {
    fn name(&self) -> String {
        "fake-llm".into()
    }
    fn on_gpu(&self) -> bool {
        self.0.gpu.load(Ordering::SeqCst)
    }
    fn context_limit(&self) -> usize {
        8192
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4 + 1
    }
    fn generate(
        &mut self,
        p: &str,
        _max: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation> {
        let mut text = String::new();
        self.0.prompts.lock().unwrap().push(p.to_string());
        for w in ["## Décisions", "\n- Tout est validé."] {
            on_text(w);
            text.push_str(w);
        }
        if self.0.llm_slow.load(Ordering::SeqCst) {
            while !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let stop = if cancel.load(Ordering::SeqCst) { Stop::Cancelled } else { Stop::End };
        Ok(Generation { text, stop })
    }
}

// ------------------------------------------------------------------ rig

struct Rig {
    e: Engine,
    knobs: Arc<Knobs>,
    events: Vec<Value>,
    dir: tempfile::TempDir,
}

fn rig(mode: &str) -> Rig {
    rig_with(mode, |_| {})
}

fn rig_with(mode: &str, change: impl FnOnce(&mut Settings)) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    let value = engine::MODES.iter().find(|m| m.0 == mode).unwrap().1;
    s.insert("run_mode".into(), json!(value));
    change(&mut s);
    let knobs = Arc::new(Knobs::default());
    let back = Fakes { clock: Arc::new(RealClock::default()), knobs: knobs.clone() };
    let e = Engine::new(Box::new(back), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    Rig { e, knobs, events: Vec::new(), dir }
}

impl Rig {
    fn poll(&mut self) {
        let p = self.e.poll();
        self.events.extend(p["events"].as_array().unwrap().iter().cloned());
    }

    fn names(&mut self) -> Vec<String> {
        self.poll();
        self.events.iter().map(|e| e["name"].as_str().unwrap().to_string()).collect()
    }

    fn has(&mut self, name: &str, data: Value) -> bool {
        self.poll();
        self.events
            .iter()
            .any(|e| e["name"] == name && data.as_object().unwrap().iter().all(|(k, v)| &e["data"][k] == v))
    }

    fn wait(&mut self, what: &str, mut f: impl FnMut(&mut Self) -> bool) {
        let t = Instant::now();
        while !f(self) {
            assert!(t.elapsed() < Duration::from_secs(20), "timed out waiting for {what}; events: {:?}", self.names());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_event(&mut self, name: &str, data: Value) {
        let d = data.clone();
        self.wait(&format!("{name} {d}"), |r| r.has(name, data.clone()));
    }

    fn wait_idle(&mut self) {
        assert!(self.e.wait_idle(Duration::from_secs(20)), "still {:?}; events: {:?}", self.e.phase(), self.names());
        self.poll();
    }

    /// Records for `secs` then stops.
    fn record(&mut self, secs: f64) {
        assert!(self.e.start(), "start refused: {:?}", self.names());
        assert_eq!(self.e.phase(), Phase::Recording);
        std::thread::sleep(Duration::from_secs_f64(secs));
        self.e.stop();
    }

    fn meeting(&self) -> Session {
        let m = library::meetings(&self.root());
        assert_eq!(m.len(), 1, "one meeting expected");
        library::find(&self.root(), &m[0].id).unwrap()
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("rec")
    }

    fn status(&self) -> String {
        self.e.state()["status"]["text"].as_str().unwrap().to_string()
    }
}

/// 16-bit mono 16 kHz WAV.
fn write_wav(path: &Path, pcm: &[f32]) {
    let data: Vec<u8> = pcm.iter().flat_map(|x| ((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&16_000u32.to_le_bytes());
    b.extend_from_slice(&32_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    std::fs::write(path, b).unwrap();
}

fn active(s: &Session) -> Value {
    s.active().cloned().unwrap_or(Value::Null)
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

// ------------------------------------------------------------------ tests

#[test]
fn auto_mode_records_transcribes_and_summarises() {
    let mut r = rig("auto");
    r.record(1.0);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("summarized", Value::Null));
    let (text, segs) = s.transcript().unwrap();
    assert!(text.contains("Autres: Phrase") && text.contains("Moi: Phrase"), "{text}");
    assert_eq!(segs.as_array().unwrap().len(), 2);
    assert!(s.minutes_text().unwrap().contains("Tout est validé."));
    // the phases in order, no question asked
    let phases: Vec<Value> =
        r.events.iter().filter(|e| e["name"] == "phase").map(|e| e["data"]["phase"].clone()).collect();
    assert_eq!(phases, [json!("starting"), json!("recording"), json!("finishing"), json!("busy"), json!("idle")]);
    assert!(!r.names().contains(&"gate".to_string()));
    // the page sees the minutes being written, then the steps done
    assert!(r.has("minutes_text", json!({"text": "## Décisions"})));
    for st in ["rec", "asr", "llm"] {
        assert!(r.has("stage", json!({"stage": st, "state": "done"})), "{st}");
    }
    assert!(r.has("toast", json!({"msg": "GPU indisponible (test). Repli CPU.", "kind": "warn"})));
    assert_eq!(r.status(), "Terminé");
    // Python's exports: transcript text and minutes in the output folder
    let out = files(&r.dir.path().join("out"));
    assert!(out.iter().any(|f| f.ends_with("_transcript.txt")), "{out:?}");
    assert!(out.iter().any(|f| f.ends_with("_minutes.txt")), "{out:?}");
    // the settings were saved when the recording started
    assert!(r.dir.path().join("config.json").exists());
    // each model loaded once, the lock released
    assert_eq!((r.knobs.asr_loads.load(Ordering::SeqCst), r.knobs.llm_loads.load(Ordering::SeqCst)), (1, 1));
    assert!(r.meeting().is_free());
}

#[test]
fn ask_mode_waits_for_each_answer() {
    let mut r = rig("ask");
    r.record(0.6);
    r.wait_event("gate", json!({"question": "① Enregistrement terminé. Passer à ② la transcription ?"}));
    assert_eq!(r.e.phase(), Phase::Finishing);
    assert!(r.e.state()["gate"].is_string(), "the page redrawn from scratch shows the question");
    assert_eq!(r.status(), "En attente de votre confirmation…");
    assert_eq!(active(&r.meeting()), json!("asr"), "the transcription is due while we wait");
    r.e.answer(true);
    r.wait_event("gate", json!({"question": "② Transcription terminée. Générer ③ le compte-rendu ?"}));
    assert_eq!(r.e.phase(), Phase::Busy);
    r.e.answer(false);
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("transcribed", Value::Null));
    assert_eq!(r.status(), "Interrompu après l'étape 2");
    assert!(r.has("gate", json!({"question": null})));
    assert!(r.e.state()["gate"].is_null());
    assert_eq!(r.knobs.llm_loads.load(Ordering::SeqCst), 0);
}

#[test]
fn a_no_after_the_recording_leaves_nothing_due() {
    let mut r = rig("ask");
    r.record(0.6);
    r.wait_event("gate", json!({}));
    r.e.answer(false);
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("recorded", Value::Null));
    assert_eq!(r.status(), "Interrompu après l'étape 1");
    assert_eq!(r.knobs.asr_loads.load(Ordering::SeqCst), 0);
}

#[test]
fn manual_mode_stops_after_each_step() {
    let mut r = rig("manual");
    r.record(0.6);
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("recorded", Value::Null));
    assert_eq!(r.status(), "Prêt — lancez l'étape 2 quand vous voulez");
    // the next step by hand: transcription only
    let id = s.id();
    assert!(r.e.resume(&id));
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("transcribed", Value::Null));
    assert_eq!(r.status(), "Transcription terminée");
    assert!(r.e.resume(&id));
    r.wait_idle();
    assert_eq!(r.meeting().state(), "summarized");
    assert!(!r.names().contains(&"gate".to_string()));
}

#[test]
fn one_job_at_a_time() {
    let mut r = rig("manual");
    assert!(r.e.start());
    assert!(!r.e.start(), "a second recording");
    assert!(!r.e.resume("anything"), "a resume during a recording");
    assert!(r.has("toast", json!({"msg": "Un traitement est déjà en cours", "kind": "warn"})));
    std::thread::sleep(Duration::from_millis(400)); // some audio, so the meeting is listed
    r.e.stop();
    r.e.stop(); // a second stop is harmless
    r.wait_idle();
    assert_eq!(library::meetings(&r.root()).len(), 1);
}

#[test]
fn the_same_headset_for_both_is_refused() {
    let mut r = rig("manual");
    assert!(r.e.set_option("speaker", "Casque   ·b2"));
    assert!(r.has("conflict", json!({"same": false})), "the mic is still the built-in one");
    assert!(r.e.set_option("mic", "Casque   ·d4 (mono)"));
    assert!(r.has("conflict", json!({"same": true})));
    assert_eq!(r.e.state()["conflict"], json!(true));
    assert!(!r.e.start());
    assert!(r.has("device_refused", json!({})));
    assert_eq!(r.e.phase(), Phase::Idle);
    assert!(library::meetings(&r.root()).is_empty());
    // allowed when the warning is off
    let mut r = rig_with("manual", |s| {
        s.insert("warn_same_device".into(), json!(false));
        s.insert("speaker_label".into(), json!("Casque   ·b2"));
        s.insert("mic_label".into(), json!("Casque   ·d4 (mono)"));
    });
    r.record(0.3);
    r.wait_idle();
    assert_eq!(library::meetings(&r.root()).len(), 1);
}

#[test]
fn no_device_no_recording() {
    let mut r = rig("auto");
    r.knobs.no_devices.store(true, Ordering::SeqCst);
    assert!(!r.e.start());
    assert!(r.has("toast", json!({"msg": "Périphériques invalides", "kind": "err"})));
    assert_eq!(r.e.phase(), Phase::Idle);
    assert!(library::meetings(&r.root()).is_empty());
}

#[test]
fn without_a_mic_the_pc_sound_alone_is_recorded_and_transcribed() {
    let mut r = rig("auto");
    r.knobs.no_mics.store(true, Ordering::SeqCst);
    r.e.refresh_devices();
    let st = r.e.state();
    assert_eq!(st["mics"], json!([]));
    assert_eq!(st["mic"], json!("Micro interne   ·c3 (mono)"), "the saved mic is kept for when it comes back");
    r.record(1.0);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    assert_eq!(*r.knobs.opened_mic.lock().unwrap(), [None]);
    let s = r.meeting();
    assert_eq!(s.state(), "summarized");
    let (text, segs) = s.transcript().unwrap();
    assert!(text.contains("Autres: Phrase") && !text.contains("Moi:"), "{text}");
    assert_eq!(segs.as_array().unwrap().len(), 1);
    let audio = files(&s.folder);
    assert!(audio.iter().any(|f| f.ends_with("_speaker.opus")), "{audio:?}");
    assert!(!audio.iter().any(|f| f.contains("_mic.")), "{audio:?}");
    assert!(!r.names().contains(&"track_lost".to_string()));
    // the mic comes back: both tracks again, with the saved mic
    r.knobs.no_mics.store(false, Ordering::SeqCst);
    r.record(0.3);
    r.wait_idle();
    assert_eq!(r.knobs.opened_mic.lock().unwrap()[1].as_deref(), Some("Micro interne   ·c3 (mono)"));
}

#[test]
fn without_a_mic_the_headset_check_does_not_block() {
    let mut r = rig_with("manual", |s| {
        s.insert("speaker_label".into(), json!("Casque   ·b2"));
        s.insert("mic_label".into(), json!("Casque   ·d4 (mono)"));
    });
    assert_eq!(r.e.state()["conflict"], json!(true));
    r.knobs.no_mics.store(true, Ordering::SeqCst);
    r.record(0.3);
    r.wait_idle();
    assert!(!r.names().contains(&"device_refused".to_string()));
    assert_eq!(library::meetings(&r.root()).len(), 1);
}

#[test]
fn options_are_checked_and_saved() {
    let r = rig("ask");
    assert!(!r.e.set_option("speaker", "Pas un périphérique"));
    assert!(!r.e.set_option("mode", "turbo"));
    assert!(!r.e.set_option("language", "xx"));
    assert!(!r.e.set_option("record_dir", "C:\\"), "only the page's four settings");
    assert!(r.e.set_option("mode", "auto"));
    assert!(r.e.set_option("language", "en"));
    let st = r.e.state();
    assert_eq!((st["mode"].clone(), st["language"].clone()), (json!("auto"), json!("en")));
    let (saved, _) = config::load(&r.dir.path().join("config.json"));
    assert_eq!(saved["run_mode"], json!("Chaîne automatique"), "the Python app's value");
    assert_eq!(saved["language"], json!("en"));
}

#[test]
fn a_missing_device_is_replaced_by_the_default() {
    let r = rig_with("ask", |s| {
        s.insert("speaker_label".into(), json!("Débranché   ·zz"));
        s.insert("mic_label".into(), json!("Casque   ·d4 (mono)"));
    });
    let st = r.e.state();
    assert_eq!(st["speaker"], json!("Casque   ·b2"), "the system's default");
    assert_eq!(st["mic"], json!("Casque   ·d4 (mono)"), "a device still there is kept");
    assert_eq!(st["speakers"].as_array().unwrap().len(), 2);
}

#[test]
fn cancel_while_recording_keeps_the_audio() {
    let mut r = rig("auto");
    assert!(r.e.start());
    std::thread::sleep(Duration::from_millis(600));
    r.e.cancel();
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("recorded", Value::Null));
    assert!(s.transcript().is_none());
    assert!(r.has("phase", json!({"phase": "finishing", "cancellable": false})));
    assert!(r.has("toast", json!({"msg": "Annulé — audio conservé", "kind": "warn"})));
    assert_eq!(r.knobs.asr_loads.load(Ordering::SeqCst), 0);
    // the cancel is over: the next meeting goes through
    std::thread::sleep(Duration::from_millis(1100)); // a new second: a new folder
    r.record(0.6);
    r.wait_idle();
    let states: Vec<String> = library::meetings(&r.root()).iter().map(|m| m.status.clone()).collect();
    assert!(states.contains(&"summarized".to_string()), "{states:?}");
}

#[test]
fn cancel_answers_the_question() {
    let mut r = rig("ask");
    r.record(0.6);
    r.wait_event("gate", json!({}));
    r.e.cancel();
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("recorded", Value::Null));
    assert_eq!(r.status(), "Annulé");
    assert!(r.e.state()["gate"].is_null());
}

#[test]
fn cancel_stops_the_minutes_at_once() {
    let mut r = rig("auto");
    r.knobs.llm_slow.store(true, Ordering::SeqCst);
    r.record(0.6);
    r.wait_event("stage", json!({"stage": "llm", "state": "running"}));
    r.wait_event("minutes_text", json!({}));
    let t = Instant::now();
    r.e.cancel();
    r.wait_idle();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("transcribed", Value::Null), "a cancel leaves nothing due");
    assert!(s.minutes_text().is_none());
    assert_eq!(r.e.state()["stages"]["llm"], json!("idle"), "not left running");
    assert_eq!(r.status(), "Annulé");
    // a cancel does not stick to the next job
    r.knobs.llm_slow.store(false, Ordering::SeqCst);
    assert!(r.e.resume(&s.id()));
    r.wait_idle();
    assert_eq!(r.meeting().state(), "summarized");
}

#[test]
fn closing_during_the_work_keeps_the_meeting_due() {
    let mut r = rig("auto");
    r.knobs.llm_slow.store(true, Ordering::SeqCst);
    r.record(0.6);
    r.wait_event("minutes_text", json!({}));
    r.e.close();
    r.wait_idle();
    assert_eq!(active(&r.meeting()), json!("llm"), "offered at the next start");
}

#[test]
fn a_cancelled_resumed_meeting_stays_offered() {
    let mut r = rig("manual");
    r.record(0.6);
    r.wait_idle();
    let id = r.meeting().id();
    // interrupted later: the minutes are due
    let mut s = r.meeting();
    s.update([("state", json!("transcribed")), ("active", json!("llm"))]);
    s.save_transcript(
        "[00:00] Autres: Bonjour.",
        &json!([{"start": 0.0, "end": 1.0, "speaker": "Autres", "text": "Bonjour."}]),
    );
    r.e.set_option("mode", "auto");
    r.knobs.llm_slow.store(true, Ordering::SeqCst);
    assert!(r.e.resume(&id));
    r.wait_event("minutes_text", json!({}));
    assert_eq!(r.e.state()["stages"]["asr"], json!("done"), "only the minutes are left");
    r.e.cancel();
    r.wait_idle();
    assert_eq!(active(&r.meeting()), json!("llm"));
    assert_eq!(meetingai_core::session::find_interrupted(&r.root()).len(), 1);
}

#[test]
fn a_failed_step_leaves_the_meeting_due() {
    let mut r = rig("auto");
    r.knobs.asr_fails.store(true, Ordering::SeqCst);
    r.record(0.6);
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("recorded", json!("asr")));
    assert!(r.has("stage", json!({"stage": "asr", "state": "error"})));
    assert!(r.has("toast", json!({"msg": "Modèle de transcription introuvable.", "kind": "err"})));
    assert_eq!(r.status(), "Erreur");
    assert!(r.meeting().is_free(), "the lock is released after an error");
    // offered again, and it works once the model is there
    r.knobs.asr_fails.store(false, Ordering::SeqCst);
    assert!(r.e.resume(&s.id()));
    r.wait_idle();
    assert_eq!(r.meeting().state(), "summarized");
}

#[test]
fn pause_and_marks_while_recording() {
    let mut r = rig("manual");
    assert!(r.e.start());
    std::thread::sleep(Duration::from_millis(1100));
    assert!(r.e.poll()["elapsed"].as_u64().unwrap() >= 1, "the clock runs");
    assert!(r.e.mark().is_some());
    assert_eq!(r.e.state()["marks"], json!(1));
    r.e.pause();
    assert!(r.has("paused", json!({"paused": true})));
    assert!(r.has("stage", json!({"stage": "rec", "state": "paused"})));
    assert_eq!(r.e.state()["paused"], json!(true));
    let at = r.e.poll()["elapsed"].clone();
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(r.e.poll()["elapsed"], at, "the clock stops in pause");
    r.e.pause();
    assert!(r.has("paused", json!({"paused": false})));
    assert_eq!(r.status(), "Enregistrement en cours");
    std::thread::sleep(Duration::from_millis(300)); // sound since the resume
    let p = r.e.poll();
    assert!(p["levels"]["mic"].as_f64().unwrap() > 0.0, "{p}");
    r.e.stop();
    r.wait_idle();
    assert_eq!(r.meeting().data["marks"].as_array().unwrap().len(), 1);
    assert_eq!(r.e.mark(), None, "no mark outside a recording");
    assert_eq!(r.e.state()["marks"], json!(0));
}

#[test]
fn pause_holds_the_work_between_steps() {
    let mut r = rig("ask");
    r.record(0.6);
    r.wait_event("gate", json!({}));
    r.e.answer(true);
    r.wait_event("gate", json!({"question": "② Transcription terminée. Générer ③ le compte-rendu ?"}));
    r.e.pause();
    assert!(r.has("paused", json!({"paused": true})));
    r.e.answer(true);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.knobs.llm_loads.load(Ordering::SeqCst), 0, "held before the minutes");
    r.e.pause();
    r.wait_idle();
    assert_eq!(r.meeting().state(), "summarized");
}

#[test]
fn import_makes_a_meeting_and_processes_it() {
    let mut r = rig("auto");
    let src = r.dir.path().join("Point équipe.wav");
    let tone: Vec<f32> = (0..16_000).map(|i| 0.3 * (i as f32 * 0.17).sin()).collect();
    write_wav(&src, &tone);
    assert!(r.e.import(&src));
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), s.title()), ("summarized", "Point équipe"));
    assert!(src.exists(), "the original stays");
    // not an audio file: refused, nothing left behind
    let bad = r.dir.path().join("notes.txt");
    std::fs::write(&bad, "x").unwrap();
    assert!(r.e.import(&bad));
    r.wait_idle();
    assert!(r.has("toast", json!({"msg": "Format audio non pris en charge : .txt", "kind": "err"})));
    assert_eq!(library::meetings(&r.root()).len(), 1);
}

#[test]
fn voices_are_told_apart_unless_turned_off() {
    let tone: Vec<f32> = (0..40 * 16_000).map(|i| 0.3 * (i as f32 * 0.17).sin()).collect();
    let go = |on: bool| {
        let mut r = rig_with("auto", |s| {
            s.insert("separate_voices".into(), json!(on));
        });
        r.knobs.voices.store(true, Ordering::SeqCst);
        let src = r.dir.path().join("Appel.wav");
        write_wav(&src, &tone);
        assert!(r.e.import(&src));
        r.wait_idle();
        let said = r.events.iter().any(|e| e.to_string().contains("Reconnaissance des voix"));
        (r.meeting().transcript().unwrap().0, said)
    };
    assert_eq!(go(true), ("[00:00] Intervenant 1: Phrase 1.\n[00:28] Intervenant 2: Phrase 2.\n".into(), true));
    assert_eq!(go(false), ("[00:00] Autres: Phrase 1.\n[00:28] Autres: Phrase 2.\n".into(), false));
}

#[test]
fn transcribing_again_without_the_model_keeps_the_old_text() {
    let mut r = rig("auto");
    r.record(0.6);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    let (id, before) = (r.meeting().id(), r.meeting().transcript().unwrap());
    r.knobs.asr_fails.store(true, Ordering::SeqCst);
    assert!(r.e.transcribe_again(&id));
    r.wait_idle();
    assert!(r.has("toast", json!({"kind": "err", "msg": "Modèle de transcription introuvable."})));
    let s = r.meeting();
    assert_eq!((s.transcript().unwrap(), s.state(), active(&s)), (before, "summarized", Value::Null));
    assert!(s.minutes_text().is_some());
}

#[test]
fn a_cancelled_import_stays_offered() {
    let mut r = rig("auto");
    let src = r.dir.path().join("Réunion.wav");
    write_wav(&src, &(0..16_000).map(|i| 0.3 * (i as f32 * 0.17).sin()).collect::<Vec<_>>());
    r.knobs.llm_slow.store(true, Ordering::SeqCst);
    assert!(r.e.import(&src));
    r.wait_event("minutes_text", json!({}));
    r.e.cancel();
    r.wait_idle();
    assert_eq!(active(&r.meeting()), json!("llm"));
}

#[test]
fn dismiss_hides_a_meeting_from_resumption() {
    let mut r = rig("ask");
    r.record(0.6);
    r.wait_event("gate", json!({}));
    r.e.close(); // closing during the question keeps the meeting due
    r.wait_idle();
    let root = r.root();
    assert_eq!(meetingai_core::session::find_interrupted(&root).len(), 1);
    let id = r.meeting().id();
    let r2 = rig("ask");
    let e2 = Engine::new(
        Box::new(Fakes { clock: Arc::new(RealClock::default()), knobs: r2.knobs.clone() }),
        {
            let mut s = config::defaults();
            s.insert("record_dir".into(), json!(root.to_string_lossy()));
            s
        },
        None,
    );
    assert!(e2.dismiss(&id));
    assert!(meetingai_core::session::find_interrupted(&root).is_empty());
    assert!(!e2.dismiss("missing"));
}

#[test]
fn closing_while_recording_leaves_it_to_resume() {
    let mut r = rig("auto");
    assert!(r.e.start());
    std::thread::sleep(Duration::from_millis(500));
    r.e.close();
    let s = r.meeting();
    assert_eq!(active(&s), json!("rec"));
    assert!(s.audio().any(), "the audio so far is on disk");
    assert!(!r.e.start(), "nothing new starts once closing");
    let _ = r.names();
}

#[test]
fn the_participants_given_before_the_recording_reach_the_minutes() {
    let mut r = rig_with("auto", |s| {
        s.insert("initial_prompt".into(), json!("Lerian"));
    });
    assert!(r.e.start_with("Marc, secrétaire", "Gerhards"));
    // already in the folder: a crash does not lose them
    let s = r.meeting();
    assert_eq!((s.participants(), s.words()), ("Marc, secrétaire", "Gerhards"));
    std::thread::sleep(Duration::from_millis(400));
    r.e.stop();
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.participants(), s.words()), ("Marc, secrétaire", "Gerhards"));
    assert!(s.minutes_text().unwrap().starts_with("**Participants :** Marc, secrétaire\n\n## Décisions"));
    let prompt = r.knobs.prompts.lock().unwrap()[0].clone();
    assert!(prompt.contains("Gerhards ; Lerian"), "{prompt}");
    // nothing typed: nothing written
    assert!(r.e.start());
    let all = library::meetings(&r.root());
    let new = all.iter().map(|m| library::find(&r.root(), &m.id).unwrap()).find(|n| n.id() != s.id()).unwrap();
    assert!(!new.data.contains_key("participants") && !new.data.contains_key("words"));
    r.e.stop();
    r.wait_idle();
}

#[test]
fn minutes_can_be_written_again() {
    let mut r = rig("auto");
    r.record(0.4);
    r.wait_idle();
    let mut s = r.meeting();
    let (id, before) = (s.id(), s.transcript().unwrap().0);
    s.update([("participants", json!("Julie"))]);
    drop(s);
    assert!(r.e.rewrite(&id));
    r.wait_idle();
    let s = r.meeting();
    assert!(s.minutes_text().unwrap().starts_with("**Participants :** Julie"));
    assert_eq!((s.state(), active(&s)), ("summarized", Value::Null));
    assert_eq!(s.transcript().unwrap().0, before);
    assert_eq!(r.knobs.asr_loads.load(Ordering::SeqCst), 1, "not transcribed again");
    assert!(!r.e.rewrite("meeting_inconnue"));
    assert_eq!(r.e.phase(), Phase::Idle);
    // used elsewhere, then without a transcript
    let mut other = r.meeting();
    assert!(other.claim());
    assert!(!r.e.rewrite(&id));
    other.release();
    std::fs::remove_file(other.folder.join("transcript.json")).unwrap();
    assert!(!r.e.rewrite(&id));
    assert_eq!(r.e.phase(), Phase::Idle);
}

#[test]
fn cancelling_a_rewrite_keeps_the_old_minutes() {
    let mut r = rig("auto");
    r.record(0.4);
    r.wait_idle();
    let id = r.meeting().id();
    let old = r.meeting().minutes_text().unwrap();
    r.knobs.llm_slow.store(true, Ordering::SeqCst);
    assert!(r.e.rewrite(&id));
    r.wait("the second model load", |r| r.knobs.prompts.lock().unwrap().len() == 2);
    r.e.cancel();
    r.wait_idle();
    let s = r.meeting();
    assert_eq!((s.state(), active(&s)), ("summarized", Value::Null));
    assert_eq!(s.minutes_text().unwrap(), old);
}

#[test]
fn a_graphics_card_writes_twice_and_combines_the_cpu_writes_once() {
    for (gpu, calls) in [(false, 1), (true, 3)] {
        let mut r = rig("auto");
        r.knobs.gpu.store(gpu, Ordering::SeqCst);
        r.record(1.0);
        r.wait_event("finished", json!({}));
        r.wait_idle();
        assert_eq!(r.knobs.prompts.lock().unwrap().len(), calls, "gpu: {gpu}");
        assert!(r.meeting().minutes_text().unwrap().contains("Tout est validé."));
        // the page says where it is
        for t in ["Rédaction du compte-rendu (1 sur 2)…", "Rédaction du compte-rendu (2 sur 2)…"] {
            assert_eq!(r.has("status", json!({"text": t})), gpu, "{t}");
        }
        assert_eq!(r.has("status", json!({"text": "Relecture et mise au propre du compte-rendu…"})), gpu);
    }
}

#[test]
fn what_was_heard_during_the_recording_is_not_transcribed_again() {
    let mut r = rig("auto");
    r.knobs.ahead_hears.store(true, Ordering::SeqCst);
    r.knobs.no_mics.store(true, Ordering::SeqCst);
    r.record(1.0);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    let s = r.meeting();
    assert_eq!(r.knobs.ahead.lock().unwrap().as_slice(), std::slice::from_ref(&s.folder));
    let (text, _) = s.transcript().unwrap();
    assert!(text.contains("Entendu pendant.") && !text.contains("Phrase"), "{text}");
}

#[test]
fn no_helper_when_nothing_follows_or_when_turned_off() {
    let mut r = rig("manual");
    r.record(0.5);
    r.wait_idle();
    assert!(r.knobs.ahead.lock().unwrap().is_empty());
    let mut r = rig_with("auto", |s| {
        s.insert("transcribe_ahead".into(), json!(false));
    });
    r.record(1.0);
    r.wait_event("finished", json!({}));
    assert!(r.knobs.ahead.lock().unwrap().is_empty());
    assert!(r.meeting().transcript().unwrap().0.contains("Phrase"));
}

#[test]
fn the_helper_ends_with_a_cancelled_recording_and_with_the_app() {
    let mut r = rig("auto");
    assert!(r.e.start());
    std::thread::sleep(Duration::from_millis(500));
    r.e.cancel();
    r.wait_idle();
    r.wait("the helper's end", |r| r.knobs.ahead_ended.load(Ordering::SeqCst) == 1);
    let r = &mut rig("auto");
    assert!(r.e.start());
    std::thread::sleep(Duration::from_millis(500));
    r.e.close();
    r.wait("the helper's end", |r| r.knobs.ahead_ended.load(Ordering::SeqCst) == 1);
}

/// What the page was told about the graphics card, in order.
fn cards(r: &Rig) -> Vec<Option<String>> {
    let of = |e: &&Value| e["name"] == "card";
    r.events.iter().filter(of).map(|e| e["data"]["text"].as_str().map(String::from)).collect()
}

#[test]
fn a_card_filled_by_another_program_is_said_until_it_does_not_matter() {
    // room for Whisper, not for the summary model
    let mut r = rig("auto");
    *r.knobs.card.lock().unwrap() = vec![3.4];
    r.record(0.5);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    let said = cards(&r);
    assert_eq!(said.len(), 2, "{said:?}");
    let text = said[0].as_deref().unwrap();
    assert!(text.contains("3,4 Go libres sur 16,0") && text.contains("le compte-rendu peut"), "{text}");
    assert_eq!(said[1], None, "gone at the end");
    assert_eq!(r.e.state()["card"], json!(null));
    // full from the start, the game closed before the minutes
    let mut r = rig("auto");
    *r.knobs.card.lock().unwrap() = vec![1.0, 14.0];
    r.record(0.5);
    r.wait_event("finished", json!({}));
    r.wait_idle();
    let said = cards(&r);
    assert!(said[0].as_deref().unwrap().contains("la transcription peut"), "{said:?}");
    assert_eq!(said[1..], [None]);
    // enough room, or no card: nothing
    for free in [vec![14.0], vec![]] {
        let mut r = rig("auto");
        *r.knobs.card.lock().unwrap() = free;
        r.record(0.5);
        r.wait_event("finished", json!({}));
        r.wait_idle();
        assert!(cards(&r).is_empty());
    }
}

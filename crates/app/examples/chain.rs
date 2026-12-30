//! The whole chain with the real models and the real helpers, only the
//! sound card is replaced: audio files "played" at real speed.
//!
//!   chain <audio> <start s> <length s> <folder of meetingai-llm> <empty folder> [--off]
//!
//! --off: without transcribing during the recording. Models: the app's.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use engine::{AsrPair, Backends, DeviceInfo, DeviceList, Engine, Phase, Settings};
use meetingai::backends::Real;
use meetingai_core::card::Memory;
use meetingai_core::{config, library};
use recorder::{Device, Stream};
use serde_json::json;
use summary::Llm;
use transcribe::ahead::{Ahead, ARG};

struct Played(Vec<f32>);

impl Device for Played {
    fn name(&self) -> String {
        "file".into()
    }
    fn open(&mut self) -> Result<Box<dyn Stream>> {
        Ok(Box::new(Playing(self.0.clone(), 0, Instant::now())))
    }
}

struct Playing(Vec<f32>, usize, Instant);

impl Stream for Playing {
    fn read(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let to = ((self.2.elapsed().as_secs_f64() * 16e3) as usize).min(self.0.len());
        out.extend_from_slice(&self.0[self.1..to]);
        self.1 = to;
        Ok(())
    }
}

struct Files(Real, Vec<f32>);

impl Backends for Files {
    fn recycle(&self, _: &[PathBuf]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn devices(&self) -> Result<DeviceList> {
        let d = |n: &str| DeviceInfo { label: n.into(), name: n.into() };
        Ok(DeviceList {
            outputs: vec![d("PC")],
            mics: vec![d("Micro")],
            default_output: Some("PC".into()),
            default_mic: Some("Micro".into()),
        })
    }
    fn open(&self, _: &str, _: Option<&str>) -> (Box<dyn Device>, Option<Box<dyn Device>>) {
        // the mic: the second half of the talk, and an echo of the first
        let half = self.1.len() / 2;
        let mic = (0..half).map(|i| 0.6 * self.1[half + i] + if i >= 800 { 0.15 * self.1[i - 800] } else { 0.0 });
        (Box::new(Played(self.1[..half].to_vec())), Some(Box::new(Played(mic.collect()))))
    }
    fn load_asr(&self, s: &Settings, w: &mut dyn FnMut(String)) -> Result<AsrPair> {
        self.0.load_asr(s, w)
    }
    fn card(&self) -> Option<Memory> {
        self.0.card()
    }
    fn ahead(&self, f: &Path, s: &Settings) -> Option<Ahead> {
        self.0.ahead(f, s)
    }
    fn voices(&self) -> Option<Box<dyn transcribe::voices::Voices>> {
        self.0.voices()
    }
    fn load_llm(&self, s: &Settings) -> Result<Box<dyn Llm>> {
        self.0.load_llm(s)
    }
    fn llm_ready(&self, s: &Settings) -> bool {
        self.0.llm_ready(s)
    }
}

struct Log;
impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        if ["engine", "transcribe", "summary", "recorder"].iter().any(|t| r.target().starts_with(t)) {
            println!("   {}", r.args());
        }
    }
    fn flush(&self) {}
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == ARG {
        // `Real` starts the program it is in as the helper
        // like the app: the voice models are in the folder of meetingai-llm
        let dir = std::env::var_os("CHAIN_APP").map(PathBuf::from).unwrap_or_default();
        return meetingai::backends::transcribe_ahead(&dir, Path::new(&a[1]), a.get(2).map(Path::new));
    }
    // a relative folder would be taken inside the user's own MeetingAI folder
    let out = std::fs::canonicalize(&a[4])?;
    let out = out.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    anyhow::ensure!(std::fs::read_dir(&out)?.next().is_none(), "{out} is not empty");
    log::set_logger(&Log).ok();
    log::set_max_level(log::LevelFilter::Info);
    std::env::set_var("CHAIN_APP", &a[3]);
    let (start, len): (f64, f64) = (a[1].parse()?, a[2].parse()?);
    let pcm = audio::decode_16k_mono(Path::new(&a[0]))?;
    let from = (start * 16e3) as usize;
    let pcm = pcm[from..(from + (2.0 * len * 16e3) as usize).min(pcm.len())].to_vec();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(format!("{out}/rec")));
    s.insert("output_dir".into(), json!(format!("{out}/out")));
    if let Some(l) = a.iter().position(|x| x == "--language").and_then(|i| a.get(i + 1)) {
        s.insert("language".into(), json!(l));
    }
    s.insert("run_mode".into(), json!("Chaîne automatique"));
    s.insert("transcribe_ahead".into(), json!(!a.iter().any(|x| x == "--off")));
    let e = Engine::new(
        Box::new(Files(Real::new(PathBuf::from(&a[3]), std::sync::Arc::new(meetingai::lists::models("0.0.1"))), pcm)),
        s,
        None,
    );
    assert!(e.start());
    std::thread::sleep(Duration::from_secs_f64(len));
    e.stop();
    let t = Instant::now();
    let (mut last, mut notice) = (String::new(), String::new());
    while e.phase() != Phase::Idle {
        let card = e.state()["card"].as_str().unwrap_or("").to_string();
        if card != notice {
            println!("{:5.1} s  [{card}]", t.elapsed().as_secs_f64());
            notice = card;
        }
        let now = e.state()["status"]["text"].as_str().unwrap_or("").to_string();
        if now != last && !now.contains('%') {
            println!("{:5.1} s  {now}", t.elapsed().as_secs_f64());
            last = now;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{:5.1} s  {}", t.elapsed().as_secs_f64(), e.state()["status"]["text"]);
    let root = PathBuf::from(&out).join("rec");
    let m = library::meetings(&root);
    let s = library::find(&root, &m[0].id).unwrap();
    std::fs::write(Path::new(&out).join("transcript.txt"), s.transcript().unwrap().0)?;
    println!("{} characters of minutes", s.minutes_text().unwrap_or_default().len());
    Ok(())
}

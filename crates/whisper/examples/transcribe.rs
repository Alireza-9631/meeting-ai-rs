//! M3 with the real code on a meeting folder, as the app will run it.
//!
//!   transcribe <meeting folder> [--model F] [--vad F] [--cpu] [--out DIR]
//!              [--cancel-after S] [--download] [--no-vad] [--names "words"]
//!
//! Without --model/--vad: the app's models in %LOCALAPPDATA%\MeetingAI\models\whisper,
//! downloaded first if --download is given. Settings: the defaults of the
//! Python app's config.json. Writes transcript.json in the folder (use a copy).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use transcribe::models::{self, ModelFile};
use transcribe::session::Exports;
use transcribe::{transcribe_voices, voices, Asr, Control, Event, Options};
use whisper::{SileroVad, WhisperAsr};

fn flag(a: &[String], name: &str) -> Option<String> {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn model(a: &[String], name: &str, m: &ModelFile, download: bool) -> Result<PathBuf> {
    if let Some(p) = flag(a, name) {
        return Ok(PathBuf::from(p));
    }
    let dir = models::dir();
    if !models::present(m, &dir) && !download {
        bail!("{} absent de {} : ajoutez --download ou {name} <fichier>", m.name, dir.display());
    }
    let mut last = 0;
    let p = models::ensure(m, &dir, &AtomicBool::new(false), &mut |d, t| {
        let pc = d * 100 / t.max(1);
        if pc >= last + 10 {
            eprintln!("download {}: {pc}%", m.name);
            last = pc;
        }
    })?;
    Ok(p)
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(folder) = a.first().filter(|f| !f.starts_with("--")) else {
        bail!("usage: transcribe <meeting folder> [--model F] [--vad F] [--cpu] [--out DIR] [--cancel-after S] [--download]");
    };
    let download = a.iter().any(|x| x == "--download");
    let wpath = model(&a, "--model", &models::WHISPER, download)?;
    let vpath = model(&a, "--vad", &models::VAD, download)?;

    let t0 = Instant::now();
    let mut asr = WhisperAsr::load(&wpath, !a.iter().any(|x| x == "--cpu"), &mut |m| eprintln!("{m}"))?;
    let mut vad = SileroVad::load(&vpath)?;
    eprintln!("model loaded in {:.1}s: {}", t0.elapsed().as_secs_f64(), asr.name());

    let mut s = meetingai_core::Session::load(Path::new(folder)).context("not a meeting folder")?;
    if !s.claim() {
        bail!("meeting in use");
    }
    let opts = Options {
        initial_prompt: flag(&a, "--names").unwrap_or_default(),
        vad: !a.iter().any(|x| x == "--no-vad"),
        ..Options::default()
    };
    let exports = flag(&a, "--out").map(|d| Exports {
        dir: PathBuf::from(d),
        prefix: "meeting".into(),
        merged_txt: true,
        speaker_txt: false,
        json: false,
        srt: false,
    });
    let ctl = Arc::new(Control::default());
    let cancelled_at = Arc::new(std::sync::Mutex::new(None));
    if let Some(secs) = flag(&a, "--cancel-after").and_then(|v| v.parse::<f64>().ok()) {
        let (c, at) = (ctl.clone(), cancelled_at.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs_f64(secs));
            *at.lock().unwrap() = Some(Instant::now());
            c.cancel.store(true, Ordering::SeqCst);
        });
    }
    let t1 = Instant::now();
    let mut next = 0.1;
    let mut audio = 0.0;
    // --voices <folder of meetingai-voices>: also who speaks
    let models = flag(&a, "--voices").and_then(|d| voices::remote::Remote::in_app(&PathBuf::from(d)));
    let known = voices::Known::new();
    // --book <voices.json>: the people already known
    let book = flag(&a, "--book").map(|b| voices::Book::load(&PathBuf::from(b)));
    let w = models.as_ref().map(|m| voices::Work {
        voices: m,
        known: &known,
        threads: voices::threads(),
        book: book.as_ref(),
    });
    let r =
        transcribe_voices(
            &mut s,
            &mut asr,
            Some(&mut vad),
            w.as_ref(),
            &opts,
            exports.as_ref(),
            &ctl,
            &mut |e| match e {
                Event::Track { speaker, seconds } => {
                    audio += seconds;
                    eprintln!("{speaker}: {seconds:.0}s of audio");
                }
                Event::Removed { speaker, removed } => eprintln!("{speaker}: left out {removed:?}"),
                Event::Progress(p) if p >= next => {
                    eprintln!("  {:.0}% after {:.1}s", p * 100.0, t1.elapsed().as_secs_f64());
                    next = (p * 10.0).floor() / 10.0 + 0.1;
                }
                _ => {}
            },
        );
    let took = t1.elapsed().as_secs_f64();
    match r {
        Ok(saved) => {
            eprintln!(
                "done in {took:.1}s ({:.0}x real time): {} lines Autres + {} Moi, state {}",
                audio / took.max(1e-9),
                saved.counts.0,
                saved.counts.1,
                meetingai_core::Session::load(&s.folder).map_or("?".into(), |b| b.state().to_string())
            );
            eprintln!("exports: {:?}", saved.exports);
        }
        Err(e) => {
            let ms = cancelled_at.lock().unwrap().map(|t| t.elapsed().as_secs_f64() * 1000.0);
            match ms {
                Some(ms) if e.is::<transcribe::Cancelled>() => eprintln!("stopped: {e} ({ms:.0} ms after Cancel)"),
                _ => eprintln!("stopped: {e:#}"),
            }
        }
    }
    s.release();
    Ok(())
}

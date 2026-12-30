//! Transcribing during the recording, for real: two tracks are written like
//! a recording (faster), the helper process works on them, then the usual
//! transcription runs with and without what it heard.
//!
//!   ahead <audio file> <whisper model> <vad model> <empty folder> [--speed 10] [--every 6] [--one] [--helper EXE]
//!
//! The mic is the same talk five minutes later, plus the PC sound's echo.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::Result;
use meetingai_core::{config, Session};
use transcribe::ahead::{Ahead, Heard, Recall, ARG};
use transcribe::{transcribe_session, Asr, Control, Event, Options, Vad};
use whisper::{SileroVad, WhisperAsr};

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a[0] == ARG {
        let model = Path::new(&a[1]);
        return whisper::transcribe_ahead(model, Some(Path::new(&a[2])), None, &mut || whisper::on_card(model));
    }
    struct Log;
    impl log::Log for Log {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            if r.target().starts_with("transcribe") {
                eprintln!("  {}", r.args());
            }
        }
        fn flush(&self) {}
    }
    log::set_logger(&Log).ok();
    log::set_max_level(log::LevelFilter::Info);
    let num = |n: &str, d: f64| {
        a.iter().position(|x| x == n).and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(d)
    };
    let speed = num("--speed", 10.0);
    let pc = audio::decode_16k_mono(Path::new(&a[0]))?;
    let shift = 300 * 16_000;
    let mic: Vec<f32> = (0..pc.len())
        .map(|i| 0.6 * if i >= shift { pc[i - shift] } else { 0.0 } + 0.15 * if i >= 800 { pc[i - 800] } else { 0.0 })
        .collect();
    let mut s = Session::create(Path::new(&a[3]), "meeting", "2026-12-22_10-00-00")?;
    let mut tracks = vec![("speaker", pc)];
    if !a.iter().any(|x| x == "--one") {
        tracks.push(("mic", mic));
    }
    // --helper: another program for it, the app itself for instance
    let helper = a.iter().position(|x| x == "--helper").and_then(|i| a.get(i + 1));
    let mut cmd = Command::new(helper.map_or(std::env::current_exe()?, Into::into));
    cmd.args([ARG, &a[1], &a[2]]);
    // the times are those of the recording, written `speed` times faster
    let settings = config::defaults();
    let ahead = Ahead::spawn_every(cmd, &s.folder, &settings, num("--every", 6.0), 0.1 / speed)?;
    let t0 = Instant::now();
    let mut files = Vec::new();
    for (tag, pcm) in tracks {
        let p = s.folder.join(format!("meeting_2026-12-22_10-00-00_{tag}.opus"));
        files.push((audio::OpusWriter::create(&p, 20_000)?, pcm));
    }
    let n = files[0].1.len();
    let mut at = 0;
    while at < n {
        let to = ((t0.elapsed().as_secs_f64() * speed * 16_000.0) as usize).min(n);
        for (w, pcm) in &mut files {
            w.write(&pcm[at..to])?;
        }
        at = to;
        std::thread::sleep(Duration::from_millis(20));
    }
    for (w, _) in files {
        w.finish()?;
    }
    eprintln!("recorded {:.0} s of audio in {:.0} s", n as f64 / 16e3, t0.elapsed().as_secs_f64());
    let t = Instant::now();
    let heard = ahead.finish();
    eprintln!("helper ended in {:.2} s, {} utterances heard", t.elapsed().as_secs_f64(), heard.pieces.len());
    let mut texts = Vec::new();
    for (what, heard) in [("ahead", heard), ("usual", Heard::default())] {
        let t = Instant::now();
        let mut asr = WhisperAsr::load(Path::new(&a[1]), true, &mut |m| eprintln!("{m}"))?;
        let mut vad = SileroVad::load(Path::new(&a[2]))?;
        eprintln!("{what}: models {:.1} s", t.elapsed().as_secs_f64());
        let mut asr = Recall::new(&mut asr as &mut dyn Asr, heard);
        let r = transcribe_session(
            &mut s,
            &mut asr,
            Some(&mut vad as &mut dyn Vad),
            &Options::from_config(&settings),
            None,
            &Control::default(),
            &mut |e| {
                if let Event::Track { .. } | Event::RemovingEcho | Event::EchoRemoved { .. } = e {
                    eprintln!("  {:.1} s {e:?}", t.elapsed().as_secs_f64());
                }
            },
        )?;
        let (reused, asked) = (asr.reused, asr.asked);
        eprintln!(
            "{what}: {:.1} s, {reused} of {asked} from memory, {} lines",
            t.elapsed().as_secs_f64(),
            r.segments.len()
        );
        texts.push(r.segments);
    }
    println!("{}", if texts[0] == texts[1] { "SAME transcript" } else { "DIFFERENT transcripts" });
    Ok(())
}

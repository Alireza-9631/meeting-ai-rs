//! Record a meeting from the command line, with the real recorder (M2):
//! your microphone ("Moi") and the PC's sound (loopback, "Autres") into a
//! session the Python app and the Rust window both list.
//!
//!   capture list
//!   capture record [--out <meetings folder>] [--seconds 1800] [--mic Jabra] [--speaker Realtek]
//!   capture record --tone            (any OS: two test tones instead of devices)
//!
//! While recording: Enter = stop, p + Enter = pause/resume, m + Enter = mark
//! the moment. Devices and the folder default to the Python app's settings.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use meetingai_core::config::{self, Get};
use meetingai_core::paths;
use recorder::{Clock, Config, Device, Event, RealClock, Recorder, Track};

#[derive(Parser)]
#[command(about = "Meeting capture: microphone + PC sound, to Opus")]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List microphones and outputs
    List,
    /// Record until Enter is pressed (or --seconds)
    Record {
        /// Folder holding the meetings (default: the app's record_dir)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Stop by itself after this many seconds
        #[arg(long)]
        seconds: Option<u64>,
        /// Part of the microphone's name (default: the app's setting, else Windows' default)
        #[arg(long)]
        mic: Option<String>,
        /// Part of the output's name (default: the app's setting, else Windows' default)
        #[arg(long)]
        speaker: Option<String>,
        /// Record even if the mic and the output are the same headset
        #[arg(long)]
        allow_same: bool,
        /// Two test tones instead of sound devices (works on any OS)
        #[arg(long)]
        tone: bool,
    },
}

fn main() -> Result<()> {
    match Args::parse().cmd {
        Cmd::List => list(),
        Cmd::Record { out, seconds, mic, speaker, allow_same, tone } => {
            record(out, seconds, mic, speaker, allow_same, tone)
        }
    }
}

#[cfg(windows)]
fn list() -> Result<()> {
    let (outputs, mics) = recorder::wasapi::list()?;
    for (title, v) in [("Sorties (« Autres »)", outputs), ("Micros (« Moi »)", mics)] {
        println!("{title}:");
        for e in v {
            println!(" {} {}", if e.default { "*" } else { " " }, e.name);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn list() -> Result<()> {
    bail!("device list: Windows only (use `record --tone` here)")
}

/// The Python app stores "Name   ·abc123 (mono)": the name is before "   ·".
#[cfg_attr(not(windows), allow(dead_code))]
fn label_name(label: &str) -> &str {
    label.split("   ·").next().unwrap_or("").trim()
}

#[cfg(windows)]
fn devices(
    mic: Option<String>,
    speaker: Option<String>,
    s: &serde_json::Map<String, serde_json::Value>,
) -> Result<(Box<dyn Device>, Box<dyn Device>)> {
    use recorder::wasapi::{list, Wasapi};
    let (outputs, mics) = list()?;
    let pick = |v: &[recorder::wasapi::Endpoint],
                part: Option<String>,
                saved: &str,
                what: &str|
     -> Result<(Option<String>, String)> {
        let want = part.unwrap_or_else(|| saved.to_string()).to_lowercase();
        if want.is_empty() {
            return Ok((None, v.iter().find(|e| e.default).map(|e| e.name.clone()).unwrap_or_default()));
        }
        match v.iter().find(|e| e.name.to_lowercase().contains(&want)) {
            Some(e) => Ok((Some(e.id.clone()), e.name.clone())),
            None => bail!("aucun {what} ne correspond à « {want} » (voir `capture list`)"),
        }
    };
    let (sid, sname) = pick(&outputs, speaker, label_name(s.str("speaker_label")), "sortie")?;
    let (mid, mname) = pick(&mics, mic, label_name(s.str("mic_label")), "micro")?;
    Ok((Box::new(Wasapi::output(sid, &sname)), Box::new(Wasapi::mic(mid, &mname))))
}

#[cfg(not(windows))]
fn devices(
    _: Option<String>,
    _: Option<String>,
    _: &serde_json::Map<String, serde_json::Value>,
) -> Result<(Box<dyn Device>, Box<dyn Device>)> {
    bail!("sound devices: Windows only (use --tone here)")
}

fn record(
    out: Option<PathBuf>,
    seconds: Option<u64>,
    mic: Option<String>,
    speaker: Option<String>,
    allow_same: bool,
    tone: bool,
) -> Result<()> {
    let (settings, warn) = config::load(&paths::config_file());
    if let Some(w) = warn {
        eprintln!("⚠️ {w}");
    }
    let root = out.unwrap_or_else(|| paths::record_dir(settings.str("record_dir")));
    let clock: Arc<dyn Clock> = Arc::new(RealClock::default());
    let (spk, mic): (Box<dyn Device>, Box<dyn Device>) = if tone {
        let t = |hz| Box::new(recorder::device::Tone { hz, amp: 0.3, clock: clock.clone() }) as Box<dyn Device>;
        (t(440.0), t(220.0))
    } else {
        devices(mic, speaker, &settings)?
    };
    if !allow_same && settings.bool("warn_same_device") && recorder::same_headset(&spk.name(), &mic.name()) {
        bail!(
            "« {} » sert de sortie ET de micro : les autres seraient enregistrés deux fois. \
               Choisissez le micro interne, ou --allow-same.",
            mic.name()
        );
    }
    println!("🔊 Autres : {}\n🎤 Moi    : {}", spk.name(), mic.name());
    let (rec, events) = Recorder::start(&root, Config::from_settings(&settings), spk, Some(mic), clock)?;
    println!("Enregistrement dans {}", rec.folder().display());
    println!("Entrée = arrêter · p + Entrée = pause/reprise · m + Entrée = marquer un moment");

    let (keys_tx, keys) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if keys_tx.send(line.unwrap_or_default().trim().to_lowercase()).is_err() {
                break;
            }
        }
    });
    loop {
        std::thread::sleep(Duration::from_millis(250));
        for e in events.try_iter() {
            println!("\n{}", describe(&e));
        }
        if rec.is_halted() {
            break;
        }
        match keys.try_recv() {
            Ok(k) if k == "p" => {
                if rec.is_paused() {
                    rec.resume()
                } else {
                    rec.pause()
                }
                println!("\n{}", if rec.is_paused() { "⏸ pause" } else { "▶ reprise" });
            }
            Ok(k) if k == "m" => match rec.mark() {
                Some(at) => println!("\n📌 moment marqué à {}", clock_text(at)),
                None => println!("\n⚠️ moment non enregistré"),
            },
            Ok(_) | Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if seconds.is_some_and(|s| rec.elapsed() >= s as f64) {
            break;
        }
        let [a, m] = rec.levels();
        let lost = rec.lost();
        let bar = |t: Track, v: f32| {
            if lost.contains(&t) {
                "PISTE PERDUE".to_string()
            } else {
                let n = ((v.sqrt() * 12.0) as usize).min(12);
                format!("{}{}", "█".repeat(n), "·".repeat(12 - n))
            }
        };
        print!(
            "\r{} {} Autres {}  Moi {}   ",
            clock_text(rec.elapsed()),
            if rec.is_paused() { "⏸" } else { "●" },
            bar(Track::Spk, a),
            bar(Track::Mic, m)
        );
        std::io::stdout().flush().ok();
    }
    let o = rec.stop(None, false)?;
    println!(
        "\n{} {} ({:.1} Mo)",
        if o.ok { "✅ Enregistré :" } else { "❌ Aucun audio :" },
        o.folder.display(),
        o.bytes as f64 / 1e6
    );
    for t in &o.tracks {
        println!(
            "   {} : {:.1} s, dont {:.1} s de silence ajouté, {} reconnexion(s){}",
            t.file.file_name().unwrap_or_default().to_string_lossy(),
            t.seconds,
            t.padded_seconds,
            t.reconnections,
            t.error.as_deref().map(|e| format!(", ERREUR {e}")).unwrap_or_default()
        );
    }
    Ok(())
}

fn clock_text(s: f64) -> String {
    let s = s as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn describe(e: &Event) -> String {
    let name = |t: &Track| if *t == Track::Spk { "Autres" } else { "Moi" };
    match e {
        Event::TrackLost(t) => {
            format!("❌ PISTE PERDUE : {} — l'autre piste continue, reprise automatique au retour", name(t))
        }
        Event::TrackBack(t) => format!("✅ Piste rétablie : {}", name(t)),
        Event::Silent(t) => format!("⚠️ {} : silence numérique prolongé (micro coupé ?)", name(t)),
        Event::DiskLow(f) => format!("⚠️ Espace disque faible : {:.0} Mo libres", *f as f64 / 1e6),
        Event::Stopping(r) => format!("⏹ Arrêt automatique : {r:?}"),
        Event::SleepNotBlocked => "⚠️ Mise en veille non bloquée : gardez le PC actif".into(),
    }
}

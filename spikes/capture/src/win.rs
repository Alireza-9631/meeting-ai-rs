//! WASAPI capture. Each track runs in its own thread with its own clock.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use audio::OpusWriter;
use wasapi::{initialize_mta, Device, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

use crate::Cmd;

const RATE: usize = 16_000;
/// Loopback sends nothing while the PC is silent: when a track falls this far
/// behind the clock, the gap is filled with silence so "Moi" and "Autres"
/// stay aligned.
const MAX_LAG: usize = RATE / 5; // 200 ms

pub fn run(cmd: Cmd) -> Result<()> {
    initialize_mta().ok().map_err(|e| anyhow!("COM: {e:?}"))?;
    match cmd {
        Cmd::List => list(),
        Cmd::Record { out, seconds, mic, speaker, bitrate } => record(&out, seconds, mic, speaker, bitrate),
    }
}

fn list() -> Result<()> {
    let en = DeviceEnumerator::new()?;
    for (title, dir) in [("Microphones", Direction::Capture), ("Outputs (captured as « Autres »)", Direction::Render)]
    {
        println!("{title}:");
        let default = en.get_default_device(dir).ok().and_then(|d| d.get_id().ok());
        for d in &en.get_device_collection(dir)? {
            let d = d?;
            let mark = if d.get_id().ok() == default { "*" } else { " " };
            println!(" {mark} {}", d.get_friendlyname().unwrap_or_default());
        }
    }
    Ok(())
}

fn find(dir: Direction, name: Option<&str>) -> Result<Device> {
    let en = DeviceEnumerator::new()?;
    let Some(name) = name else {
        return Ok(en.get_default_device(dir)?);
    };
    let wanted = name.to_lowercase();
    for d in &en.get_device_collection(dir)? {
        let d = d?;
        if d.get_friendlyname().unwrap_or_default().to_lowercase().contains(&wanted) {
            return Ok(d);
        }
    }
    bail!("no device matching « {name} » (see `capture list`)")
}

struct Track {
    label: &'static str,
    direction: Direction, // Render = loopback of an output
    name: Option<String>,
    path: PathBuf,
    level: Arc<AtomicU32>, // f32 bits, peak since last display
    lost: Arc<AtomicBool>,
}

fn record(root: &Path, seconds: Option<u64>, mic: Option<String>, speaker: Option<String>, bitrate: i32) -> Result<()> {
    let ts = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let folder = root.join(format!("meeting_{ts}"));
    std::fs::create_dir_all(&folder).with_context(|| format!("create {}", folder.display()))?;
    // the Python app's manifest: this meeting appears in its list
    let manifest = |state: &str, active: Option<&str>| {
        serde_json::json!({"version": 1, "ts": ts, "created": now_epoch(), "state": state,
                           "active": active, "dismissed": false, "title": "Test M0 (Rust)"})
    };
    std::fs::write(folder.join("session.json"), manifest("recording", Some("rec")).to_string())?;

    let stop = Arc::new(AtomicBool::new(false));
    let tracks = [
        Track {
            label: "Autres",
            direction: Direction::Render,
            name: speaker,
            path: folder.join(format!("meeting_{ts}_speaker.opus")),
            level: Default::default(),
            lost: Default::default(),
        },
        Track {
            label: "Moi",
            direction: Direction::Capture,
            name: mic,
            path: folder.join(format!("meeting_{ts}_mic.opus")),
            level: Default::default(),
            lost: Default::default(),
        },
    ];
    let start = Instant::now();
    let mut handles = Vec::new();
    for t in &tracks {
        let (stop, level, lost) = (stop.clone(), t.level.clone(), t.lost.clone());
        let (label, dir, name, path) = (t.label, t.direction, t.name.clone(), t.path.clone());
        let mut w = OpusWriter::create(&path, bitrate)?;
        handles.push(thread::Builder::new().name(label.into()).spawn(move || -> Result<String> {
            initialize_mta().ok().map_err(|e| anyhow!("COM: {e:?}"))?;
            let r = capture_track(dir, name.as_deref(), &mut w, start, &stop, &level, &lost);
            let secs = w.seconds();
            w.finish()?;
            r.map(|report| format!("{label}: {secs:.1}s written — {report}"))
        })?);
    }

    println!("Recording in {}", folder.display());
    println!("Press Enter to stop.");
    {
        let stop = stop.clone();
        thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            stop.store(true, Ordering::SeqCst);
        });
    }
    while !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(250));
        let el = start.elapsed().as_secs();
        if seconds.is_some_and(|s| el >= s) {
            stop.store(true, Ordering::SeqCst);
        }
        let mut line = format!("\r{:02}:{:02}:{:02} ", el / 3600, el / 60 % 60, el % 60);
        for t in &tracks {
            let peak = f32::from_bits(t.level.swap(0, Ordering::Relaxed));
            let bars = ((peak.sqrt() * 12.0) as usize).min(12);
            if t.lost.load(Ordering::Relaxed) {
                line += &format!(" {:<6} PISTE PERDUE      ", t.label);
            } else {
                line += &format!(" {:<6} {}{} ", t.label, "█".repeat(bars), "·".repeat(12 - bars));
            }
        }
        print!("{line}");
        std::io::stdout().flush().ok();
    }
    println!();
    for h in handles {
        match h.join() {
            Ok(Ok(report)) => println!("{report}"),
            Ok(Err(e)) => println!("track failed: {e:#}"),
            Err(_) => println!("track thread panicked"),
        }
    }
    std::fs::write(folder.join("session.json"), manifest("recorded", None).to_string())?;
    println!("Saved. Transcribe with:\n  asr-bench --session \"{}\" --model models\\ggml-small.bin", folder.display());
    Ok(())
}

/// Captures one device until `stop`; survives the device disappearing.
fn capture_track(
    dir: Direction,
    name: Option<&str>,
    w: &mut OpusWriter,
    start: Instant,
    stop: &AtomicBool,
    level: &AtomicU32,
    lost: &AtomicBool,
) -> Result<String> {
    let mut written = 0usize;
    let (mut gaps, mut reopened, mut filled) = (0u32, 0u32, 0usize);
    while !stop.load(Ordering::SeqCst) {
        match stream(dir, name, w, start, stop, level, &mut written, &mut filled, &mut gaps) {
            Ok(()) => break,
            Err(e) => {
                // device unplugged or changed: keep the timeline, retry
                lost.store(true, Ordering::Relaxed);
                eprintln!("\n{:?} lost: {e:#} — retrying", dir);
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_secs(1));
                    if find(dir, name).is_ok() {
                        break;
                    }
                }
                reopened += 1;
                lost.store(false, Ordering::Relaxed);
            }
        }
    }
    // pad to the end so both tracks have the same length
    pad_to_clock(w, start, 0, &mut written, &mut filled, &mut gaps)?;
    Ok(format!("{gaps} silent gaps filled ({:.1}s), {reopened} reconnections", filled as f64 / RATE as f64))
}

#[allow(clippy::too_many_arguments)]
fn stream(
    dir: Direction,
    name: Option<&str>,
    w: &mut OpusWriter,
    start: Instant,
    stop: &AtomicBool,
    level: &AtomicU32,
    written: &mut usize,
    filled: &mut usize,
    gaps: &mut u32,
) -> Result<()> {
    let device = find(dir, name)?;
    let mut client = device.get_iaudioclient()?;
    // Windows converts to 16 kHz mono float for us (shared mode, autoconvert)
    let fmt = WaveFormat::new(32, 32, SampleType::Float, RATE, 1, None);
    let (_, min_period) = client.get_device_period()?;
    let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: min_period.max(200_000) * 5 };
    // a Render device opened for Capture = loopback of what it plays
    client.initialize_client(&fmt, Direction::Capture, mode, None)?;
    let cap = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let mut q: VecDeque<u8> = VecDeque::new();
    let mut buf: Vec<f32> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
        // one call reads one packet: drain all of them (silent ones come as zeros)
        while cap.get_next_packet_size()?.unwrap_or(0) > 0 {
            cap.read_from_device_to_deque(&mut q)?;
        }
        if q.is_empty() {
            continue;
        }
        buf.clear();
        let n = q.len() / 4;
        let (a, b) = q.as_slices();
        let bytes: Vec<u8> = a.iter().chain(b.iter()).take(n * 4).copied().collect();
        q.drain(..n * 4);
        buf.extend(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        pad_to_clock(w, start, buf.len(), written, filled, gaps)?;
        let peak = buf.iter().fold(0f32, |m, x| m.max(x.abs()));
        level.fetch_max(peak.to_bits(), Ordering::Relaxed); // positive floats order like their bits
        w.write(&buf)?;
        *written += buf.len();
    }
    client.stop_stream()?;
    Ok(())
}

/// Fills with silence when the track is more than MAX_LAG behind the clock,
/// leaving room for the `incoming` samples about to be written.
fn pad_to_clock(
    w: &mut OpusWriter,
    start: Instant,
    incoming: usize,
    written: &mut usize,
    filled: &mut usize,
    gaps: &mut u32,
) -> Result<()> {
    let expected = (start.elapsed().as_secs_f64() * RATE as f64) as usize;
    let after = *written + incoming;
    if expected > after + MAX_LAG {
        let n = expected - after;
        w.write(&vec![0.0; n])?;
        *written += n;
        *filled += n;
        *gaps += 1;
    }
    Ok(())
}

fn now_epoch() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

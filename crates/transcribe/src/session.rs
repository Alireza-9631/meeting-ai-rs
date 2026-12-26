//! Transcribing a meeting folder, as the Python app's `do_asr`.

use meetingai_core::lang::{tr, w};
use meetingai_core::t;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use meetingai_core::files::write_new;
use meetingai_core::session::TRANSCRIPT;
use meetingai_core::text::{render_segments, srt_time, Segment};
use meetingai_core::Session;
use serde_json::{json, Value};

use crate::voices::{book, name_lines, people, Names, People, Work};
use crate::{merge, track_pieces, Asr, Cancelled, Control, Event, NoSpeech, Options, Vad, RATE};

/// A hand-edited transcript is copied to `transcript.edited.json` (then
/// `_2`, …) before a new transcription replaces it.
pub const EDITED_PREFIX: &str = "transcript.edited";

/// Which copies go to the output folder (the Python app's settings).
#[derive(Debug, Clone, Default)]
pub struct Exports {
    pub dir: PathBuf,
    pub prefix: String,
    /// `save_merged_txt`: `<prefix>_<ts>_transcript.txt`
    pub merged_txt: bool,
    /// `save_speaker_txt`: one file per speaker
    pub speaker_txt: bool,
    /// `save_json`: `<prefix>_<ts>_segments.json`
    pub json: bool,
    /// `save_srt`: `<prefix>_<ts>.srt`
    pub srt: bool,
}

impl Exports {
    pub fn from_config(c: &serde_json::Map<String, Value>) -> Self {
        use meetingai_core::config::Get;
        Self {
            dir: meetingai_core::paths::output_dir(c.str("output_dir")),
            prefix: match c.str("file_prefix").trim() {
                "" => "meeting".into(),
                p => p.to_string(),
            },
            merged_txt: c.bool("save_merged_txt"),
            speaker_txt: c.bool("save_speaker_txt"),
            json: c.bool("save_json"),
            srt: c.bool("save_srt"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub text: String,
    pub segments: Vec<Segment>,
    /// Lines per track: (Autres, Moi).
    pub counts: (usize, usize),
    pub exports: Vec<PathBuf>,
    pub kept_edit: Option<PathBuf>,
}

/// Transcribes the session's tracks into `transcript.json` (state
/// `transcribed`). The caller holds the session lock. After a failure the
/// session stays `active: "asr"`, so it is offered again; after a cancel
/// nothing is due and the old transcript, if any, is untouched.
pub fn transcribe_session(
    s: &mut Session,
    asr: &mut dyn Asr,
    vad: Option<&mut dyn Vad>,
    opts: &Options,
    exports: Option<&Exports>,
    ctl: &Control,
    on_event: &mut dyn FnMut(Event),
) -> Result<Saved> {
    transcribe_voices(s, asr, vad, None, opts, exports, ctl, on_event)
}

/// The same, with the voices of each track told apart: « Intervenant 1 »…
/// A track with one voice keeps its name (« Moi », « Autres »).
#[allow(clippy::too_many_arguments)]
pub fn transcribe_voices(
    s: &mut Session,
    asr: &mut dyn Asr,
    vad: Option<&mut dyn Vad>,
    voices: Option<&Work<'_>>,
    opts: &Options,
    exports: Option<&Exports>,
    ctl: &Control,
    on_event: &mut dyn FnMut(Event),
) -> Result<Saved> {
    let tracks = s.audio();
    if !tracks.any() {
        bail!(tr("Aucun enregistrement disponible dans cette réunion.", "No recording available in this meeting."));
    }
    s.update([("active", json!("asr"))]);
    let r = run(&tracks, asr, vad, voices, opts, ctl, on_event);
    let (spk, mic, voices) = match r {
        Ok(v) => v,
        Err(e) => {
            if e.is::<Cancelled>() {
                s.update([("active", Value::Null)]);
            }
            return Err(e);
        }
    };
    let counts = (spk.len(), mic.len());
    let merged = merge(spk.clone(), mic.clone());
    let text = render_segments(&merged, opts.timestamps);
    if text.trim().is_empty() {
        bail!(NoSpeech);
    }
    let kept_edit = keep_edited(&s.folder)?;
    if !s.save_transcript(&text, &serde_json::to_value(&merged)?) {
        bail!(tr(
            "Transcription non enregistrée dans le dossier de la réunion.",
            "Transcript not saved in the meeting's folder."
        ));
    }
    // the names in the transcript are new: so are their voices
    if let Err(e) = book::keep_heard(&s.folder, &voices) {
        log::warn!("voices of the meeting not kept: {e}");
    }
    s.update([("active", Value::Null)]);
    let mut files = Vec::new();
    if let Some(x) = exports {
        files = export(x, s.ts(), &text, &merged, &spk, &mic, opts)?;
    }
    Ok(Saved { text, segments: merged, counts, exports: files, kept_edit })
}

/// The lines of both tracks (Autres, Moi), and the voices to keep.
type Tracks = (Vec<Segment>, Vec<Segment>, book::Heard);

fn run(
    tracks: &meetingai_core::session::Tracks,
    asr: &mut dyn Asr,
    mut vad: Option<&mut dyn Vad>,
    voices: Option<&Work<'_>>,
    opts: &Options,
    ctl: &Control,
    on_event: &mut dyn FnMut(Event),
) -> Result<Tracks> {
    // decode both first: the progress bar needs the total length
    let mut pcm = Vec::new();
    for (key, path) in tracks.iter() {
        if ctl.cancelled() {
            bail!(Cancelled);
        }
        let p = audio::decode_16k_mono(path).with_context(|| t!("Lecture de {}", "Reading {}", name(path)))?;
        pcm.push((key, p));
    }
    let echo_s = remove_echo(&mut pcm, ctl, on_event)?;
    let total: f64 = pcm.iter().map(|(_, p)| p.len() as f64 / RATE).sum();
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        // Whisper is over, well or not: no more blocks to listen to for nothing
        let _over = SetOnDrop(&over);
        // on the processor, while Whisper is on the graphics card
        let (pcm, stop) = (&pcm, || ctl.cancelled() || over.load(Ordering::SeqCst));
        let who = voices.map(|w| {
            let tracks: Vec<&[f32]> = pcm.iter().map(|(_, p)| p.as_slice()).collect();
            threads.spawn(move || people(w, &tracks, &stop))
        });
        // for the player, while Whisper works
        if let (Some(file), Some((_, p))) = (&tracks.mic, pcm.iter().find(|t| t.0 == "mic")) {
            threads.spawn(move || keep_clean(file, p, echo_s));
        }
        let (mut heard, mut done) = (Vec::new(), 0.0);
        for (key, p) in pcm {
            let speaker = if *key == "spk" { &opts.name_others } else { &opts.name_me };
            let pieces = track_pieces(
                asr,
                vad.as_mut().map(|v| &mut **v as &mut dyn Vad),
                p,
                speaker,
                opts,
                ctl,
                on_event,
                done,
                total,
            )?;
            done += p.len() as f64 / RATE;
            heard.push((*key, speaker, pieces));
        }
        let mut who = match who {
            Some(w) => {
                if !w.is_finished() {
                    on_event(Event::Voices);
                }
                match w.join().unwrap_or_else(|_| Err(anyhow!(tr("arrêt inattendu", "stopped unexpectedly")))) {
                    Ok(v) => v,
                    Err(e) if e.is::<Cancelled>() => return Err(e),
                    // the text is worth more than the names
                    Err(e) => {
                        log::warn!("voices not told apart: {e:#}");
                        Vec::new()
                    }
                }
            }
            None => Vec::new(),
        };
        who.resize(heard.len(), People::default());
        let book = voices.and_then(|w| w.book);
        let known = recognised(book, &who, &heard, &opts.name_me);
        let (mut spk, mut mic, mut numbered) = (Vec::new(), Vec::new(), 0);
        let mut keep = book::Heard::new();
        for (((key, speaker, pieces), who), known) in heard.into_iter().zip(who).zip(known) {
            // people around the mic, when there are others on the PC too
            let suffix = if key == "mic" && !spk.is_empty() { w(ROOM, " (room)") } else { "" };
            let names = Names { alone: speaker, suffix, known: &known };
            let named = name_lines(&pieces, &who.turns, opts.gap, &names, numbered + 1);
            numbered += named.numbered;
            if book.is_some() {
                let voice = |(n, v): (String, usize)| Some((n, who.voices.get(v)?.clone()));
                keep.extend(named.names.into_iter().filter_map(voice));
            }
            if key == "spk" {
                spk = named.lines;
            } else {
                mic = named.lines;
            }
        }
        Ok((spk, mic, keep))
    })
}

/// The name of each voice of each track, if it is someone known. Alone at
/// the microphone is the user, whoever it sounds like.
fn recognised(
    book: Option<&book::Book>,
    who: &[People],
    heard: &[(&str, &String, Vec<crate::Piece>)],
    me: &str,
) -> Vec<Vec<Option<String>>> {
    let Some(book) = book else { return vec![Vec::new(); who.len()] };
    let mine = |i: usize| heard[i].0 == "mic" && who[i].voices.len() == 1 && !heard[i].2.is_empty();
    let user = (0..who.len()).find(|&i| mine(i));
    let tracks: Vec<&[crate::voices::Group]> =
        (0..who.len()).map(|i| if Some(i) == user { &[][..] } else { &who[i].voices[..] }).collect();
    let mut out = book.recognise(&tracks, me);
    if user.is_some() {
        // they are on their own track already
        out.iter_mut().flatten().filter(|n| n.as_deref() == Some(me)).for_each(|n| *n = None);
    }
    let n = out.iter().flatten().flatten().count();
    log::info!("voices recognised: {n}, among {} people known", book.people().count());
    out
}

/// « Intervenant 3 (salle) »: one of several people around the microphone.
const ROOM: &str = " (salle)";

struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Meetings on speakers: the mic also hears the others, who would come out
/// twice. With both tracks, the PC sound's echo is taken out of the mic
/// track (in memory: the files are kept as recorded).
/// Returns the seconds of echo found.
pub(crate) fn remove_echo(pcm: &mut [(&str, Vec<f32>)], ctl: &Control, on_event: &mut dyn FnMut(Event)) -> Result<f32> {
    let (Some(pc), Some(mic)) = (pcm.iter().position(|t| t.0 == "spk"), pcm.iter().position(|t| t.0 == "mic")) else {
        return Ok(0.0);
    };
    on_event(Event::RemovingEcho);
    let t = std::time::Instant::now();
    let Some((clean, r)) = audio::remove_echo(&pcm[mic].1, &pcm[pc].1, &|| ctl.cancelled()) else {
        bail!(Cancelled);
    };
    log::info!(
        "echo removed from the mic track in {:.1} s: {:.1} dB -> {:.1} dB, {:.1} s of echo",
        t.elapsed().as_secs_f64(),
        r.before_db,
        r.after_db,
        r.echo_s
    );
    pcm[mic].1 = clean;
    on_event(Event::EchoRemoved { before_db: r.before_db, after_db: r.after_db });
    Ok(r.echo_s)
}

/// Less echo than this part of the meeting is no speakers: a headset (under
/// 2 % measured, 50 to 90 % on speakers).
const ECHO: f64 = 0.03;

/// Next to the mic file, a copy without the echo, for playback
/// (`Session::playback`). Playback only: a failure is logged.
fn keep_clean(mic: &Path, pcm: &[f32], echo_s: f32) {
    let to = Session::clean_mic(mic);
    if f64::from(echo_s) < ECHO * pcm.len() as f64 / RATE {
        let _ = fs::remove_file(&to); // from an earlier transcription
        return;
    }
    // under another name until it is whole
    let part = to.with_extension("part");
    let write = || -> Result<()> {
        let mut w = audio::OpusWriter::create(&part, 24_000)?.unsynced();
        w.write(pcm)?;
        w.finish()?;
        Ok(fs::rename(&part, &to)?)
    };
    if let Err(e) = write() {
        log::warn!("mic track without echo not written: {e:#}");
        let _ = fs::remove_file(&part);
    }
}

fn name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn keep_edited(folder: &Path) -> Result<Option<PathBuf>> {
    let Ok(bytes) = fs::read(folder.join(TRANSCRIPT)) else { return Ok(None) };
    let edited = serde_json::from_slice::<Value>(&bytes).ok().is_some_and(|v| v.get("edited") == Some(&json!(true)));
    if !edited {
        return Ok(None);
    }
    let name = write_new(folder, &format!("{EDITED_PREFIX}.json"), &String::from_utf8_lossy(&bytes))?;
    Ok(Some(folder.join(name)))
}

/// Same files as the Python app in the output folder.
fn export(
    x: &Exports,
    ts: &str,
    text: &str,
    merged: &[Segment],
    spk: &[Segment],
    mic: &[Segment],
    opts: &Options,
) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(&x.dir)?;
    let pfx = format!("{}_{ts}", x.prefix);
    let mut out = Vec::new();
    let mut w = |nm: String, c: &str| -> Result<()> {
        out.push(x.dir.join(write_new(&x.dir, &nm, c)?));
        Ok(())
    };
    if x.merged_txt {
        w(format!("{pfx}_transcript.txt"), text)?;
    }
    if x.speaker_txt {
        for track in [spk, mic] {
            for name in meetingai_core::editing::speakers(track) {
                let own: Vec<Segment> = track.iter().filter(|l| l.speaker == name).cloned().collect();
                w(format!("{pfx}_{name}.txt"), &render_segments(&own, opts.timestamps))?;
            }
        }
    }
    if x.json {
        let doc = json!({"session": ts, "segments": merged});
        w(format!("{pfx}_segments.json"), &serde_json::to_string_pretty(&doc)?)?;
    }
    if x.srt {
        let srt: String = merged
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "{}\n{} --> {}\n{}: {}\n\n",
                    i + 1,
                    srt_time(s.start),
                    srt_time(s.end.max(s.start + 1.0)),
                    s.speaker,
                    s.text
                )
            })
            .collect();
        w(format!("{pfx}.srt"), &srt)?;
    }
    Ok(out)
}

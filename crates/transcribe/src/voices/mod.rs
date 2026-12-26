//! Who speaks when (todo Q4): « Intervenant 1 », « Intervenant 2 »…
//!
//! A track is cut into blocks of one minute. In each, a model ([`Listen`])
//! finds the turns and takes the fingerprint of each; [`join`] then puts the
//! turns of one person together, over all blocks. One pass over a whole track with one
//! threshold gave 12 voices for 3 people, or mixed two of them (decisions.md
//! section 27).
//!
//! The blocks do not depend on each other: several are worked on at once,
//! and the helper of [`crate::ahead`] does them during the recording.

use meetingai_core::lang::{tr, w};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::{anyhow, bail, Result};
use meetingai_core::text::Segment;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{lines, Cancelled, Piece, RATE};

pub mod book;
pub mod join;
pub mod remote;

pub use book::Book;
pub use join::Group;

/// Seconds in a block; a last block shorter than half of it goes with the
/// one before.
const BLOCK: usize = 60;

/// The groups of one block (one for each turn), and when each speaks: (start, end, group), in
/// seconds from the start of the block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Block {
    pub groups: Vec<Group>,
    pub turns: Vec<(f64, f64, usize)>,
}

/// The models, loaded for one thread.
pub trait Listen {
    /// `stop` is asked now and then: true ends it with [`Cancelled`].
    fn listen(&mut self, pcm: &[f32], stop: &dyn Fn() -> bool) -> Result<Block>;
}

/// The models that tell voices apart.
pub trait Voices: Sync {
    fn open(&self) -> Result<Box<dyn Listen>>;
}

/// Blocks already listened to (see [`crate::ahead`]), by [`key`].
pub type Known = HashMap<String, Block>;

/// How a transcription tells voices apart.
pub struct Work<'a> {
    pub voices: &'a dyn Voices,
    pub known: &'a Known,
    /// Blocks worked on at the same time.
    pub threads: usize,
    /// The people already known. None: no one is recognised, and the
    /// meeting does not keep its fingerprints.
    pub book: Option<&'a Book>,
}

/// Half of this PC's threads: about its real cores.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 12)
}

/// Someone speaks (seconds in the track). Two turns may overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub start: f64,
    pub end: f64,
    /// 0, 1, 2…: who, among the voices of this track.
    pub voice: usize,
}

/// Where the blocks of a track start and end (samples). All but the last
/// stay the same when the track gets longer.
pub(crate) fn blocks(len: usize) -> Vec<(usize, usize)> {
    let size = BLOCK * RATE as usize;
    let n = ((len + size / 2) / size).max(1);
    (0..n).map(|i| (i * size, if i + 1 == n { len } else { (i + 1) * size })).collect()
}

/// Names a block: its samples.
pub(crate) fn key(pcm: &[f32]) -> String {
    let mut h = Sha256::new();
    let mut bytes = Vec::with_capacity(4 * 4096);
    for part in pcm.chunks(4096) {
        bytes.clear();
        bytes.extend(part.iter().flat_map(|x| x.to_le_bytes()));
        h.update(&bytes);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Listens to several blocks at once; `done` gets each as it comes.
pub(crate) fn listen(
    voices: &dyn Voices,
    threads: usize,
    parts: &[&[f32]],
    stop: &(dyn Fn() -> bool + Sync),
    done: &(dyn Fn(usize, Block) + Sync),
) -> Result<()> {
    let next = AtomicUsize::new(0);
    let work = || -> Result<()> {
        let mut l = None;
        loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            let Some(pcm) = parts.get(i) else { return Ok(()) };
            if stop() {
                bail!(Cancelled);
            }
            let l = match &mut l {
                Some(l) => l,
                none => none.insert(voices.open()?),
            };
            done(i, l.listen(pcm, stop)?);
        }
    };
    std::thread::scope(|s| {
        let all: Vec<_> = (0..threads.max(1).min(parts.len())).map(|_| s.spawn(work)).collect();
        let mut r = Ok(());
        for w in all {
            r = r.and(w.join().unwrap_or_else(|_| {
                Err(anyhow!(tr("séparation des voix interrompue", "telling the voices apart was interrupted")))
            }));
        }
        r
    })
}

/// The people of one track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct People {
    pub turns: Vec<Turn>,
    /// Each voice, by the number its turns have.
    pub voices: Vec<Group>,
}

/// Who speaks when in each track; the voices of two tracks are not compared.
/// `stop` is asked now and then.
pub fn turns(w: &Work<'_>, tracks: &[&[f32]], stop: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Vec<Turn>>> {
    Ok(people(w, tracks, stop)?.into_iter().map(|p| p.turns).collect())
}

/// The same, with the voices themselves.
pub fn people(w: &Work<'_>, tracks: &[&[f32]], stop: &(dyn Fn() -> bool + Sync)) -> Result<Vec<People>> {
    let t = std::time::Instant::now();
    // the blocks of all tracks together, so that no thread waits
    let mut at = Vec::new();
    for (track, pcm) in tracks.iter().enumerate() {
        at.extend(blocks(pcm.len()).into_iter().map(|(a, b)| (track, a, &pcm[a..b])));
    }
    let known = |pcm: &[f32]| if w.known.is_empty() { None } else { w.known.get(&key(pcm)).cloned() };
    let mut all: Vec<Option<Block>> = at.iter().map(|x| known(x.2)).collect();
    let todo: Vec<usize> = (0..at.len()).filter(|&i| all[i].is_none()).collect();
    let parts: Vec<&[f32]> = todo.iter().map(|&i| at[i].2).collect();
    let new = Mutex::new(Vec::new());
    listen(w.voices, w.threads, &parts, stop, &|i, b| {
        new.lock().unwrap_or_else(|e| e.into_inner()).push((todo[i], b));
    })?;
    for (i, b) in new.into_inner().unwrap_or_else(|e| e.into_inner()) {
        all[i] = Some(b);
    }
    let mut found = vec![(Vec::new(), Vec::new()); tracks.len()];
    for (&(track, from, _), b) in at.iter().zip(all.into_iter().flatten()) {
        let (groups, turns): &mut (Vec<Group>, Vec<(f64, f64, usize)>) = &mut found[track];
        let (from, first) = (from as f64 / RATE, groups.len());
        groups.extend(b.groups);
        turns.extend(b.turns.into_iter().map(|(s, e, g)| (from + s, from + e, first + g)));
    }
    let mut out = Vec::new();
    for (groups, turns) in found {
        let (voice, voices) = join::voices(&groups);
        let turns = turns.into_iter().filter_map(|(start, end, g)| Some(Turn { start, end, voice: *voice.get(g)? }));
        out.push(People { turns: turns.collect(), voices });
    }
    let people: Vec<usize> = out.iter().map(|p| p.voices.len()).collect();
    log::info!(
        "voices per track: {people:?}, {:.1} s of work, {} of {} blocks heard during the recording",
        t.elapsed().as_secs_f64(),
        at.len() - todo.len(),
        at.len()
    );
    Ok(out)
}

/// The user's voice, from a short recording (a meeting folder) where they
/// speak alone into the microphone. None: not enough speech, or not one
/// person's.
pub fn alone(w: &Work<'_>, s: &meetingai_core::Session, ctl: &crate::Control) -> Result<Option<Group>> {
    let mut pcm = Vec::new();
    for (key, path) in s.audio().iter() {
        pcm.push((key, audio::decode_16k_mono(path)?));
    }
    crate::session::remove_echo(&mut pcm, ctl, &mut |_| {})?;
    let Some((_, mic)) = pcm.iter().find(|t| t.0 == "mic") else { return Ok(None) };
    let voices = people(w, &[mic], &|| ctl.cancelled())?.remove(0).voices;
    let all: f32 = voices.iter().map(|v| v.seconds).sum();
    log::info!("own voice: {} voice(s), {all:.1} s of speech", voices.len());
    Ok(voices.into_iter().find(|v| v.seconds >= book::ENOUGH && v.seconds >= 0.8 * all))
}

/// The voice of each piece of text: the one that speaks most during it,
/// else (no turn there: a word or two) the nearest turn's.
fn whose(pieces: &[Piece], turns: &[Turn]) -> Vec<usize> {
    let away = |t: &Turn, p: &Piece| (t.start - p.end).max(p.start - t.end);
    pieces
        .iter()
        .map(|p| {
            let mut here: BTreeMap<usize, f64> = BTreeMap::new();
            for t in turns {
                let s = -away(t, p).max(t.start - t.end).max(p.start - p.end);
                if s > 0.0 {
                    *here.entry(t.voice).or_default() += s;
                }
            }
            let most = here.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
            let near = || turns.iter().min_by(|a, b| away(a, p).total_cmp(&away(b, p))).map(|t| t.voice);
            most.or_else(near).unwrap_or(0)
        })
        .collect()
}

/// What each voice of a track is called.
pub(crate) struct Names<'a> {
    /// The track's name, kept when it has only one voice.
    pub alone: &'a str,
    /// Added to « Intervenant 3 »: which track it is.
    pub suffix: &'a str,
    /// The voices recognised, by number.
    pub known: &'a [Option<String>],
}

/// The lines of a track.
pub(crate) struct Named {
    pub lines: Vec<Segment>,
    /// How many « Intervenant » there are.
    pub numbered: usize,
    /// Each name used, and its voice.
    pub names: Vec<(String, usize)>,
}

/// The lines of a track, cut where the voice changes. Voices not recognised
/// are numbered in the order they are first heard, from `first`.
pub(crate) fn name_lines(pieces: &[Piece], turns: &[Turn], gap: f64, names: &Names<'_>, first: usize) -> Named {
    let pieces: Vec<Piece> = pieces.iter().filter(|p| !p.text.trim().is_empty()).cloned().collect();
    let who = whose(&pieces, turns);
    let mut order: Vec<usize> = Vec::new();
    for w in &who {
        if !order.contains(w) {
            order.push(*w);
        }
    }
    let known = |v: usize| names.known.get(v).cloned().flatten();
    if order.len() < 2 {
        let v = order.first().copied();
        let name = v.and_then(known).unwrap_or_else(|| names.alone.to_string());
        let lines = lines(&pieces, gap, &name);
        return Named { lines, numbered: 0, names: v.map(|v| (name, v)).into_iter().collect() };
    }
    let mut numbered = 0;
    let called: Vec<(String, usize)> = order
        .iter()
        .map(|&v| {
            let name = known(v).unwrap_or_else(|| {
                numbered += 1;
                format!("{} {}{}", w("Intervenant", "Speaker"), first + numbered - 1, names.suffix)
            });
            (name, v)
        })
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    for run in who.chunk_by(|a, b| a == b) {
        let name = called.iter().find(|c| c.1 == run[0]).map_or(names.alone, |c| &c.0);
        out.extend(lines(&pieces[i..i + run.len()], gap, name));
        i += run.len();
    }
    Named { lines: out, numbered, names: called }
}

// ------------------------------------------------ from the helper to the app

impl Block {
    pub(crate) fn to_json(&self) -> Value {
        let groups: Vec<Value> = self.groups.iter().map(|g| json!([g.seconds, g.print])).collect();
        json!({"groups": groups, "turns": self.turns})
    }

    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        let groups: Vec<Group> = v["groups"]
            .as_array()?
            .iter()
            .map(|g| {
                let print = g[1].as_array()?.iter().map(|x| Some(x.as_f64()? as f32)).collect::<Option<_>>()?;
                Some(Group { seconds: g[0].as_f64()? as f32, print })
            })
            .collect::<Option<_>>()?;
        let turns: Vec<(f64, f64, usize)> = serde_json::from_value(v["turns"].clone()).ok()?;
        turns.iter().all(|t| t.2 < groups.len()).then_some(Self { groups, turns })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_cover_the_track_once_and_do_not_move() {
        let s = |x: usize| x * RATE as usize;
        assert_eq!(blocks(0), [(0, 0)]);
        assert_eq!(blocks(s(20)), [(0, s(20))]);
        assert_eq!(blocks(s(85)), [(0, s(85))], "25 s alone would say little");
        assert_eq!(blocks(s(100)), [(0, s(60)), (s(60), s(100))]);
        for n in [s(89), s(149), s(151), s(5400) + 7] {
            let b = blocks(n);
            assert_eq!((b[0].0, b[b.len() - 1].1), (0, n));
            assert!(b.windows(2).all(|w| w[0].1 == w[1].0));
            assert!(b.iter().all(|x| x.1 - x.0 <= s(90)));
            let longer = blocks(n + s(1000));
            assert_eq!(b[..b.len() - 1], longer[..b.len() - 1]);
        }
    }

    fn piece(start: f64, end: f64) -> Piece {
        Piece { start, end, text: "x".into() }
    }

    fn turn(start: f64, end: f64, voice: usize) -> Turn {
        Turn { start, end, voice }
    }

    #[test]
    fn a_piece_goes_to_who_speaks_most_during_it() {
        let t = [turn(0.0, 4.0, 0), turn(4.0, 6.0, 1), turn(6.0, 9.0, 0), turn(20.0, 30.0, 2)];
        assert_eq!(whose(&[piece(0.0, 5.0), piece(3.5, 6.0), piece(2.0, 8.0)], &t), [0, 1, 0]);
        // voice 0 in two parts, longer together than voice 1 at once
        let two = [turn(0.0, 2.0, 0), turn(2.0, 5.0, 1), turn(5.0, 7.0, 0)];
        assert_eq!(whose(&[piece(0.0, 7.0)], &two), [0]);
        // no turn there: the nearest
        assert_eq!(whose(&[piece(10.0, 11.0), piece(18.0, 19.0), piece(31.0, 32.0)], &t), [0, 2, 2]);
        assert_eq!(whose(&[piece(1.0, 2.0)], &[]), [0]);
    }

    #[test]
    fn blocks_go_from_the_helper_to_the_app() {
        let b = Block {
            groups: vec![Group { seconds: 12.5, print: vec![0.1, -0.25] }],
            turns: vec![(0.5, 13.0, 0), (20.25, 21.0, 0)],
        };
        let v: Value = serde_json::from_str(&b.to_json().to_string()).unwrap();
        assert_eq!(Block::from_json(&v), Some(b));
        // a turn of a group that is not there would be a crash later
        assert_eq!(Block::from_json(&json!({"groups": [], "turns": [[0.0, 1.0, 0]]})), None);
        assert_eq!(Block::from_json(&json!({"groups": [[1.0]], "turns": []})), None);
    }
}

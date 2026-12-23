//! The voices the user gave a name to, known again in the next meetings:
//! their fingerprints, on this PC only (`voices.json` next to the settings).
//! Each meeting folder also keeps the fingerprints of its own voices
//! ([`FILE`]), so that a name given later still has its voice.
//!
//! A wrong name is worse than « Intervenant 2 »: a voice gets a name only
//! when it is clearly that person's (decisions.md section 29).

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use meetingai_core::files::write_atomic;
use serde_json::{json, Value};

use super::join::{alike, unit, Group};

/// The voices of one meeting, in its folder; the book has the same name.
pub const FILE: &str = "voices.json";
/// Fingerprints of another model cannot be compared with these.
const MODEL: &str = "wespeaker-resnet34-lm";
/// From this alike (cosine), it is that person. Measured: 0.63 to 0.87 for
/// one person in two recordings, 0.5 at most for two people.
const NAMED: f32 = 0.6;
/// And the next best person is this much further.
const MARGIN: f32 = 0.1;
/// Less speech (seconds) than this is neither named nor learned.
pub const ENOUGH: f32 = 5.0;
/// Fingerprints kept for one person, the latest: a voice changes with the
/// microphone.
const SAMPLES: usize = 5;

#[derive(Debug, Clone, PartialEq)]
struct Sample {
    /// The meeting it comes from (empty: recorded in Réglages).
    meeting: String,
    voice: Group,
}

#[derive(Debug, Clone, PartialEq)]
struct Person {
    name: String,
    /// The user: shown under the name of their track, whatever it is.
    me: bool,
    samples: Vec<Sample>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    people: Vec<Person>,
}

fn group(v: &Value) -> Option<Group> {
    let print = v["print"].as_array()?.iter().map(|x| Some(x.as_f64()? as f32)).collect::<Option<Vec<_>>>()?;
    let seconds = v["seconds"].as_f64()? as f32;
    (!print.is_empty()).then_some(Group { seconds, print })
}

fn read(path: &Path) -> Option<Value> {
    let v: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (v["model"] == MODEL).then_some(v)
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Book {
    /// The book in `path`; empty if there is none. One that cannot be read
    /// is set aside, not lost.
    pub fn load(path: &Path) -> Self {
        let Some(v) = read(path) else {
            if path.is_file() {
                let bad = path.with_extension("json.bad");
                let kept = fs::copy(path, &bad).is_ok();
                log::warn!("voice book not readable, copy in {}: {kept}", bad.display());
            }
            return Self::default();
        };
        let person = |p: &Value| {
            let sample =
                |s: &Value| Some(Sample { meeting: s["meeting"].as_str().unwrap_or("").into(), voice: group(s)? });
            let samples: Vec<Sample> = p["samples"].as_array()?.iter().filter_map(sample).collect();
            let name = p["name"].as_str()?.to_string();
            (!samples.is_empty()).then_some(Person { name, me: p["me"] == true, samples })
        };
        Self { people: v["people"].as_array().into_iter().flatten().filter_map(person).collect() }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let people: Vec<Value> = self
            .people
            .iter()
            .map(|p| {
                let samples: Vec<Value> = p
                    .samples
                    .iter()
                    .map(|s| json!({"meeting": s.meeting, "seconds": s.voice.seconds, "print": s.voice.print}))
                    .collect();
                json!({"name": p.name, "me": p.me, "samples": samples})
            })
            .collect();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(path, &json!({"version": 1, "model": MODEL, "people": people}))
    }

    /// (name, the user, number of recordings it is known from).
    pub fn people(&self) -> impl Iterator<Item = (&str, bool, usize)> {
        self.people.iter().map(|p| (p.name.as_str(), p.me, p.samples.len()))
    }

    /// Adds a voice to a person (`me`: the user), new or not. A meeting gives
    /// one voice to a person: the last one learned.
    pub fn learn(&mut self, name: &str, me: bool, meeting: &str, voice: &Group) {
        self.unlearn(name, me, meeting);
        let sample = Sample { meeting: meeting.into(), voice: voice.clone() };
        match self.people.iter_mut().find(|p| p.is(name, me)) {
            Some(p) => {
                p.name = name.into();
                p.samples.push(sample);
                if p.samples.len() > SAMPLES {
                    p.samples.remove(0);
                }
            }
            None => self.people.push(Person { name: name.into(), me, samples: vec![sample] }),
        }
    }

    /// The voice of this meeting was not that person's.
    pub fn unlearn(&mut self, name: &str, me: bool, meeting: &str) {
        for p in self.people.iter_mut().filter(|p| p.is(name, me)) {
            p.samples.retain(|s| s.meeting != meeting);
        }
        self.people.retain(|p| !p.samples.is_empty());
    }

    /// Forgets a person; false if there is no one of that name.
    pub fn forget(&mut self, name: &str, me: bool) -> bool {
        let n = self.people.len();
        self.people.retain(|p| !p.is(name, me));
        self.people.len() < n
    }

    /// Who the voices of each track are: a person is one voice at most, the
    /// most alike first. `me`: what the user is called.
    pub fn recognise(&self, tracks: &[&[Group]], me: &str) -> Vec<Vec<Option<String>>> {
        let mut out: Vec<Vec<Option<String>>> = tracks.iter().map(|t| vec![None; t.len()]).collect();
        let mut found = Vec::new();
        for (t, voices) in tracks.iter().enumerate() {
            for (v, voice) in voices.iter().enumerate().filter(|(_, v)| v.seconds >= ENOUGH) {
                let mut like: Vec<(f32, usize)> =
                    self.people.iter().enumerate().map(|(i, p)| (p.like(voice), i)).collect();
                like.sort_by(|a, b| b.0.total_cmp(&a.0));
                let Some(&(best, who)) = like.first() else { continue };
                let next = like.get(1).map_or(-1.0, |x| x.0);
                if best >= NAMED && best - next >= MARGIN {
                    found.push((best, t, v, who));
                }
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut taken = Vec::new();
        for (_, t, v, who) in found {
            if !taken.contains(&who) {
                taken.push(who);
                let p = &self.people[who];
                out[t][v] = Some(if p.me { me.to_string() } else { p.name.clone() });
            }
        }
        out
    }
}

impl Person {
    fn is(&self, name: &str, me: bool) -> bool {
        self.me == me && (me || same(&self.name, name))
    }

    /// As alike as the closest of the voices known.
    fn like(&self, v: &Group) -> f32 {
        self.samples.iter().map(|s| alike(&s.voice.print, &v.print)).fold(-1.0, f32::max)
    }
}

// ---------------------------------------------------- the meeting's voices

/// The voices of a meeting by the name they have in its transcript.
pub type Heard = BTreeMap<String, Group>;

pub fn heard(folder: &Path) -> Heard {
    let Some(v) = read(&folder.join(FILE)) else { return Heard::new() };
    v["voices"].as_object().into_iter().flatten().filter_map(|(k, g)| Some((k.clone(), group(g)?))).collect()
}

/// None or empty: the file goes.
pub fn keep_heard(folder: &Path, voices: &Heard) -> std::io::Result<()> {
    let path = folder.join(FILE);
    if voices.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let all: serde_json::Map<String, Value> =
        voices.iter().map(|(k, g)| (k.clone(), json!({"seconds": g.seconds, "print": g.print}))).collect();
    write_atomic(&path, &json!({"version": 1, "model": MODEL, "voices": all}))
}

/// A speaker has another name; under a name already there, the two are one.
/// Returns the voice under its new name.
pub fn rename_heard(folder: &Path, old: &str, new: &str) -> std::io::Result<Option<Group>> {
    let mut all = heard(folder);
    let Some(mut g) = all.remove(old) else { return Ok(None) };
    if let Some(other) = all.get(new) {
        let sum = g.print.iter().zip(&other.print).map(|(a, b)| a * g.seconds + b * other.seconds).collect();
        g = Group { seconds: g.seconds + other.seconds, print: unit(sum) };
    }
    all.insert(new.to_string(), g.clone());
    keep_heard(folder, &all)?;
    Ok(Some(g))
}

/// Where the book is, next to the settings file.
pub fn beside(config: &Path) -> PathBuf {
    config.with_file_name(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice at `deg` degrees on a circle.
    fn at(seconds: f32, deg: f32) -> Group {
        Group { seconds, print: vec![deg.to_radians().cos(), deg.to_radians().sin()] }
    }

    fn book(people: &[(&str, f32)]) -> Book {
        let mut b = Book::default();
        people.iter().for_each(|(n, deg)| b.learn(n, false, "m1", &at(20.0, *deg)));
        b
    }

    fn one(b: &Book, v: Group) -> Option<String> {
        b.recognise(&[&[v]], "Moi").remove(0).remove(0)
    }

    #[test]
    fn only_a_clear_match_gets_a_name() {
        let b = book(&[("Nicolas", 0.0), ("Marc", 90.0)]);
        assert_eq!(one(&b, at(20.0, 20.0)).as_deref(), Some("Nicolas"));
        assert_eq!(one(&b, at(20.0, 80.0)).as_deref(), Some("Marc"));
        assert_eq!(one(&b, at(20.0, 45.0)), None, "as like one as the other");
        assert_eq!(one(&b, at(20.0, 42.0)), None, "0.74 and 0.67: too close to tell");
        assert_eq!(one(&b, at(20.0, -52.0)).as_deref(), Some("Nicolas"), "0.62");
        assert_eq!(one(&b, at(20.0, -55.0)), None, "0.57");
        assert_eq!(one(&b, at(4.9, 0.0)), None, "too little speech");
        assert_eq!(one(&Book::default(), at(20.0, 0.0)), None);
    }

    #[test]
    fn a_person_is_one_voice_the_most_alike() {
        let b = book(&[("Nicolas", 0.0)]);
        let (a, c) = ([at(20.0, 30.0), at(20.0, 180.0)], [at(20.0, 10.0)]);
        let r = b.recognise(&[&a, &c], "Moi");
        assert_eq!(r, [vec![None, None], vec![Some("Nicolas".into())]]);
    }

    #[test]
    fn the_user_has_the_name_of_their_track() {
        let mut b = book(&[("Nicolas", 90.0)]);
        b.learn("Moi", true, "", &at(12.0, 0.0));
        assert_eq!(b.recognise(&[&[at(20.0, 5.0)]], "Alireza"), [[Some("Alireza".into())]]);
        assert!(!b.forget("Moi", false), "someone else called like that is not the user");
        assert!(b.forget("whatever", true));
        assert_eq!(b.people().collect::<Vec<_>>(), [("Nicolas", false, 1)]);
    }

    #[test]
    fn a_person_is_known_from_several_recordings() {
        let mut b = book(&[("Nicolas", 0.0)]);
        b.learn("nicolas", false, "m2", &at(20.0, 60.0));
        assert_eq!(b.people().collect::<Vec<_>>(), [("nicolas", false, 2)]);
        assert!(one(&b, at(20.0, 100.0)).is_some(), "near the second");
        // the same meeting again: replaced
        b.learn("nicolas", false, "m2", &at(20.0, -60.0));
        assert_eq!(one(&b, at(20.0, 100.0)), None);
        for i in 3..9 {
            b.learn("nicolas", false, &format!("m{i}"), &at(20.0, 180.0));
        }
        assert_eq!(b.people().next().unwrap().2, SAMPLES);
        assert_eq!(one(&b, at(20.0, 0.0)), None, "the oldest go first");
    }

    #[test]
    fn a_mistake_is_taken_back() {
        let mut b = book(&[("Nicolas", 0.0)]);
        b.learn("Nicolas", false, "m2", &at(20.0, 90.0));
        b.unlearn("Nicolas", false, "m2");
        assert_eq!(one(&b, at(20.0, 90.0)), None);
        assert!(one(&b, at(20.0, 0.0)).is_some());
        b.unlearn("Nicolas", false, "m1");
        assert_eq!(b, Book::default());
    }

    #[test]
    fn the_book_is_kept_and_a_broken_one_set_aside() {
        let d = tempfile::tempdir().unwrap();
        let p = beside(&d.path().join("sub").join("config.json"));
        let mut b = book(&[("Zoé", 30.0)]);
        b.learn("Moi", true, "", &at(12.0, 0.0));
        b.save(&p).unwrap();
        let back = Book::load(&p);
        assert_eq!(back.people().collect::<Vec<_>>(), [("Zoé", false, 1), ("Moi", true, 1)]);
        assert_eq!(one(&back, at(9.0, 40.0)).as_deref(), Some("Zoé"));
        fs::write(&p, "{").unwrap();
        assert_eq!(Book::load(&p), Book::default());
        assert_eq!(fs::read_to_string(p.with_extension("json.bad")).unwrap(), "{");
        // whole, but from another model
        b.save(&p).unwrap();
        let other = fs::read_to_string(&p).unwrap().replace(MODEL, "another");
        fs::write(&p, other).unwrap();
        assert_eq!(Book::load(&p), Book::default());
    }

    #[test]
    fn a_meeting_keeps_its_voices_under_their_names() {
        let d = tempfile::tempdir().unwrap();
        assert!(heard(d.path()).is_empty());
        let all: Heard = [("Intervenant 1".into(), at(30.0, 0.0)), ("Intervenant 2".into(), at(10.0, 90.0))].into();
        keep_heard(d.path(), &all).unwrap();
        assert_eq!(rename_heard(d.path(), "Moi", "Zoé").unwrap(), None);
        rename_heard(d.path(), "Intervenant 1", "Zoé").unwrap().unwrap();
        // the two were one person: the longer weighs more
        let g = rename_heard(d.path(), "Intervenant 2", "Zoé").unwrap().unwrap();
        assert_eq!(g.seconds, 40.0);
        assert!(alike(&g.print, &at(1.0, 18.43).print) > 0.9999);
        assert_eq!(heard(d.path()).keys().collect::<Vec<_>>(), ["Zoé"]);
        keep_heard(d.path(), &Heard::new()).unwrap();
        assert!(!d.path().join(FILE).exists());
        keep_heard(d.path(), &Heard::new()).unwrap();
    }
}

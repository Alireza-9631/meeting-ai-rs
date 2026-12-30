//! The list of models the app offers (`models.json`): one is built in, and a
//! newer one can come from the publisher, signed, without a new version of
//! the app (see `update::list`). What this version cannot run is left out.

use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use transcribe::models::ModelFile;

/// The list this version was built with.
pub const BUILT_IN: &str = include_str!("models.json");
/// The only shape of list this version reads.
const FORMAT: u64 = 1;
/// The task and the engine that does it. Another engine in the list is for
/// a later version of the app.
const ENGINES: [(&str, &str); 3] = [("asr", "whisper.cpp"), ("asr", "transcribe.cpp"), ("llm", "llama.cpp")];
/// Larger than any model for one graphics card.
const MAX_FILE: u64 = 200_000_000_000;

/// A text in French and in English.
pub type Both = (String, String);

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    /// `asr` (transcription) or `llm` (minutes).
    pub key: &'static str,
    pub name: String,
    pub note: Both,
    pub languages: Both,
    /// The codes of these languages; empty when it knows all of the app's.
    pub codes: Vec<String>,
    pub licence: String,
    /// Bytes of graphics memory.
    pub needs: u64,
    pub temperature: f32,
    pub top_p: f32,
    /// The model first, then what goes with it (the voice detection).
    pub files: Vec<ModelFile>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct List {
    /// A list replaces only a list with a smaller number.
    pub number: u64,
    /// In the publisher's order: the first that fits is recommended.
    pub entries: Vec<Entry>,
}

/// `1.2.3`; None for a build of our own (`0.0.x`), which reads everything.
fn version(v: &str) -> Option<[u32; 3]> {
    let n: Vec<u32> = v.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    n.try_into().ok().filter(|n: &[u32; 3]| n[..2] != [0, 0])
}

fn text(v: &Value, key: &str) -> Result<String> {
    let s = v[key].as_str().with_context(|| format!("{key} missing"))?;
    ensure!(!s.trim().is_empty() && s.chars().count() <= 300 && !s.chars().any(char::is_control), "{key} invalid");
    Ok(s.into())
}

fn both(v: &Value, key: &str) -> Result<Both> {
    Ok((text(&v[key], "fr").context(key.to_string())?, text(&v[key], "en").context(key.to_string())?))
}

fn codes(v: &Value) -> Result<Vec<String>> {
    let code = |c: &Value| c.as_str().filter(|c| matches!(c.len(), 2 | 3)).map(String::from);
    match v {
        Value::Null => Ok(vec![]),
        v => v.as_array().and_then(|a| a.iter().map(code).collect()).context("codes"),
    }
}

fn number(v: &Value, key: &str, default: f64, max: f64) -> Result<f32> {
    let n = if v[key].is_null() { default } else { v[key].as_f64().with_context(|| format!("{key} invalid"))? };
    ensure!((0.0..=max).contains(&n), "{key} invalid");
    Ok(n as f32)
}

fn file(v: &Value, local: bool) -> Result<ModelFile> {
    let (name, url, sha256) = (text(v, "name")?, text(v, "url")?, text(v, "sha256")?);
    // a plain name: the file stays in the models folder
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    ensure!(name.chars().all(plain) && !name.starts_with('.') && !name.ends_with('.'), "file name {name:?}");
    ensure!(url.starts_with("https://") || (local && url.starts_with("http://127.0.0.1:")), "address {url:?}");
    ensure!(sha256.len() == 64 && sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "sha256 of {name}");
    let size = v["size"].as_u64().filter(|s| (1..=MAX_FILE).contains(s)).with_context(|| format!("size of {name}"))?;
    Ok(ModelFile { name: name.into(), url: url.into(), size, sha256: sha256.into() })
}

/// Reads a list for this version of the app. Any mistake refuses the whole
/// list (the one in use stays); a model for a later version is only skipped.
/// `local`: files may come from a server on this PC (tests).
pub fn parse(json: &str, app: &str, local: bool) -> Result<List> {
    let v: Value = serde_json::from_str(json).context("not JSON")?;
    ensure!(v["format"].as_u64() == Some(FORMAT), "list format {}", v["format"]);
    let mut list = List { number: v["number"].as_u64().context("number missing")?, entries: Vec::new() };
    for m in v["models"].as_array().context("models missing")? {
        let id = text(m, "id")?;
        // a model file of the user has an id with ':'
        ensure!(!id.contains(':') && !list.entries.iter().any(|e| e.id == id), "id {id:?}");
        let Some(&(key, _)) = ENGINES.iter().find(|e| m["task"] == e.0 && m["engine"] == e.1) else { continue };
        let whisper = m["engine"] == "whisper.cpp";
        if !m["min_app"].is_null() {
            let from = version(&text(m, "min_app")?).with_context(|| format!("min_app of {id}"))?;
            if version(app).is_some_and(|a| a < from) {
                continue;
            }
        }
        let read = || -> Result<Entry> {
            let files = m["files"].as_array().filter(|f| !f.is_empty()).context("files missing")?;
            Ok(Entry {
                id: id.clone(),
                key,
                name: text(m, "name")?,
                note: both(m, "note")?,
                languages: both(m, "languages")?,
                codes: codes(&m["codes"])?,
                licence: text(m, "licence")?,
                needs: m["needs_mb"].as_u64().filter(|n| (1..1 << 20).contains(n)).context("needs_mb")? << 20,
                temperature: number(m, "temperature", 0.2, 2.0)?,
                top_p: number(m, "top_p", 0.9, 1.0)?,
                files: files.iter().map(|f| file(f, local)).collect::<Result<_>>()?,
            })
        };
        let e = read().with_context(|| format!("model {id}"))?;
        // the app knows the engine by the end of the file's name
        ensure!(e.files[0].name.ends_with(".gguf") != whisper, "file of {id} for another engine");
        // one name in one folder is one file
        for f in &e.files {
            let same = |x: &&ModelFile| x.name.eq_ignore_ascii_case(&f.name) && *x != f;
            if list.entries.iter().filter(|o| o.key == key).flat_map(|o| &o.files).any(|x| same(&x)) {
                bail!("two different files named {}", f.name);
            }
        }
        list.entries.push(e);
    }
    for (key, _) in ENGINES {
        ensure!(list.entries.iter().any(|e| e.key == key), "no {key} model for this version");
    }
    Ok(list)
}

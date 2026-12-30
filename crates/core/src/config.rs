//! Settings: lenient reading, atomic writing, same file as the Python app
//! (`config.json`). Unknown keys are kept, so neither app loses the other's
//! settings. An unreadable file is copied to `config.json.bad`, never
//! silently overwritten.

use crate::t;
use std::fs;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::files::write_atomic;
use crate::lang::w;

pub const PROMPT_PRESETS: [(&str, &str); 6] = [
    (
        "Compte-rendu complet",
        "Analyse ce dialogue de réunion et rédige un compte-rendu professionnel :\n\
1. Sujets principaux abordés\n2. Décisions techniques et opérationnelles\n\
3. Tâches à accomplir, responsables et échéances\n4. Points en suspens\n\n\
Rédige en français, de façon concise et factuelle. \
N'invente aucune information absente du dialogue.",
    ),
    ("Résumé court (10 lignes)", "Résume cette réunion en 10 lignes maximum, en français."),
    (
        "Actions uniquement",
        "Extrais UNIQUEMENT les tâches à accomplir : description, responsable, \
échéance, priorité. Tableau Markdown en français. \
Si une information manque, écris « non précisé ».",
    ),
    (
        "Décisions & risques",
        "Liste en français : (a) les décisions actées, (b) les risques et \
blocages. Cite l'horodatage entre crochets.",
    ),
    ("Traduction anglaise", "Translate and summarize this meeting into professional English minutes."),
    ("Q/R technique", "Reformate ce dialogue en questions/réponses techniques claires, en français."),
];

/// The same in English, in the same order: [`preset`].
const PRESETS_EN: [&str; 6] = [
    "Analyse this meeting transcript and write professional minutes:\n\
1. Main topics discussed\n2. Technical and operational decisions\n\
3. Action items, owners and deadlines\n4. Open points\n\n\
Write in English, concisely and factually. \
Do not invent anything that is not in the transcript.",
    "Summarise this meeting in 10 lines at most, in English.",
    "Extract ONLY the action items: description, owner, deadline, priority. \
Markdown table in English. If a piece of information is missing, write \"not specified\".",
    "List in English: (a) the decisions made, (b) the risks and blockers. \
Quote the timestamp in square brackets.",
    PROMPT_PRESETS[4].1,
    "Rewrite this conversation as clear technical questions and answers, in English.",
];

/// Text `i` of the app's own instructions, in the language of the minutes.
/// Their names stay French on disk; the page translates them.
pub fn preset(i: usize) -> &'static str {
    w(PROMPT_PRESETS[i].1, PRESETS_EN[i])
}

/// The names of the two tracks and the instruction follow the language of
/// the minutes as long as the user has not changed them. `out` has the
/// language already.
pub fn follow_language(out: &mut Map<String, Value>) {
    let en = out.str("minutes_language") == "en";
    for (key, fr, english) in [("name_me", "Moi", "Me"), ("name_others", "Autres", "Others")] {
        let (from, to) = if en { (fr, english) } else { (english, fr) };
        if out.str(key) == from {
            out.insert(key.into(), json!(to));
        }
    }
    let same = |i: &usize| [PROMPT_PRESETS[*i].1, PRESETS_EN[*i]].contains(&out.str("prompt"));
    if let Some(i) = (0..PRESETS_EN.len()).find(same) {
        let text = if en { PRESETS_EN[i] } else { PROMPT_PRESETS[i].1 };
        out.insert("prompt".into(), json!(text));
    }
}

/// The settings of a first launch (no file yet), in this language. The
/// spoken language is then left for Whisper to find.
pub fn first(lang: &str) -> Map<String, Value> {
    let mut out = defaults();
    out.insert("ui_language".into(), json!(lang));
    out.insert("minutes_language".into(), json!(lang));
    if lang != "fr" {
        out.insert("language".into(), json!("auto"));
    }
    follow_language(&mut out);
    out
}

/// The Python app's defaults, same keys and same JSON types (the type of a
/// default decides how a stored value is read back).
pub fn defaults() -> Map<String, Value> {
    let v = json!({
        "run_mode": "Chaîne avec confirmation",
        "src_asr": "Sortie de l'étape 1", "src_llm": "Sortie de l'étape 2",
        "speaker_label": "", "mic_label": "", "name_others": "Autres",
        "name_me": "Moi", "blocksize": "4096",
        "quality_preset": "🪶  Ultra-léger — Opus 16 kHz mono",
        "codec": "opus", "target_sr": "16000", "force_mono": true,
        "gain_mic": 1.0, "gain_spk": 1.0, "drift_pad_sec": 0.10,
        "autostop_min": 0, "audio_days": 0, "keep_raw_audio": true, "warn_same_device": true,
        "model_size": "small", "language": "fr", "compute_device": "auto",
        "compute_type": "float16", "beam_size": 2, "vad_filter": true,
        "vad_silence_ms": 500, "vad_threshold": 0.50, "gap_split_sec": 1.5,
        "temperature_asr": 0.0, "condition_previous": false,
        "initial_prompt": "", "cache_model": true,
        "repetition_penalty": 1.2, "compression_ratio": 2.4,
        "log_prob": -1.0, "no_speech": 0.6, "speech_pad_ms": 200,
        "ollama_url": "http://localhost:11434", "ollama_model": "qwen2.5:7b",
        "num_ctx": "16384", "llm_temperature": 0.20, "llm_top_p": 0.90,
        "timeout_connect": 10, "timeout_read": 1800, "mapreduce_enabled": true,
        "mapreduce_threshold": 20000, "chunk_chars": 10000,
        "prompt": PROMPT_PRESETS[0].1,
        "output_dir": "outputs", "record_dir": "recordings",
        "file_prefix": "meeting", "save_merged_txt": true,
        "save_speaker_txt": true, "save_markdown": true, "save_json": false,
        "save_srt": false, "show_timestamps": true, "open_when_done": false,
        "theme": "Midnight", "accent": "Indigo", "log_font_size": 11,
        "autoscroll": true, "toasts": true,
        // this app only (the Python app keeps it untouched)
        "ui_language": "fr",
        "minutes_language": "fr",
        "transcribe_ahead": true,
        // the models in use ("": the recommended one)
        "asr_model": "",
        "llm_model": "",
        "separate_voices": true,
        "remember_voices": true,
        "notifications": true,
        "call_reminder": true,
        "shortcuts": true,
        "keep_in_tray": false,
        "calendar_file": "",
        "backup_dir": "",
    });
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// Python's `int(...)`: whole numbers, floats truncated, numeric strings.
fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn as_float(v: &Value) -> Option<f64> {
    let f = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    f.is_finite().then_some(f)
}

/// A value of the default's type, or None if unusable.
pub fn coerce(value: &Value, default: &Value) -> Option<Value> {
    match default {
        Value::Bool(_) => value.is_boolean().then(|| value.clone()),
        _ if value.is_boolean() => None,
        Value::Number(n) if n.is_i64() || n.is_u64() => as_int(value).map(Value::from),
        Value::Number(_) => as_float(value).map(Value::from),
        _ => match value {
            Value::String(_) => Some(value.clone()),
            Value::Number(n) => Some(Value::from(n.to_string())),
            _ => None,
        },
    }
}

/// Settings: values from `path` over the defaults, and a warning to show
/// (unreadable file, ignored values) or None.
pub fn load(path: &Path) -> (Map<String, Value>, Option<String>) {
    let mut out = defaults();
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (out, None),
        Err(e) => return (out, Some(unreadable(path, &e.to_string()))),
    };
    let data = match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => m,
        Ok(_) => return (out, Some(unreadable(path, "objet JSON attendu"))),
        Err(e) => return (out, Some(unreadable(path, &e.to_string()))),
    };
    let mut wrong = Vec::new();
    for (k, v) in data {
        match out.get(&k) {
            Some(d) => match coerce(&v, d) {
                Some(c) => {
                    out.insert(k, c);
                }
                None => wrong.push(k),
            },
            None => {
                out.insert(k, v); // unknown keys kept
            }
        }
    }
    let warn = (!wrong.is_empty())
        .then(|| t!("Paramètres invalides ignorés : {}", "Invalid settings ignored: {}", wrong.join(", ")));
    (out, warn)
}

fn unreadable(path: &Path, why: &str) -> String {
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    let kept = fs::copy(path, &bad).is_ok();
    t!(
        "Paramètres illisibles ({why}) — valeurs par défaut{}",
        "Unreadable settings ({why}): default values used{}",
        if kept { t!(", copie gardée : {}", "; copy kept: {}", Path::new(&bad).display()) } else { String::new() }
    )
}

pub fn save(path: &Path, data: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    write_atomic(path, data)
}

/// Typed reads, defaulting when the key is missing (load() fixed the types).
pub trait Get {
    fn str(&self, k: &str) -> &str;
    fn f64(&self, k: &str) -> f64;
    fn i64(&self, k: &str) -> i64;
    fn bool(&self, k: &str) -> bool;
}

impl Get for Map<String, Value> {
    fn str(&self, k: &str) -> &str {
        self.get(k).and_then(Value::as_str).unwrap_or("")
    }
    fn f64(&self, k: &str) -> f64 {
        self.get(k).and_then(as_float).unwrap_or(0.0)
    }
    fn i64(&self, k: &str) -> i64 {
        self.get(k).and_then(as_int).unwrap_or(0)
    }
    fn bool(&self, k: &str) -> bool {
        self.get(k).and_then(Value::as_bool).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, s: &str) -> std::path::PathBuf {
        let p = dir.join("config.json");
        fs::write(&p, s).unwrap();
        p
    }

    #[test]
    fn missing_file_gives_defaults_quietly() {
        let d = tempfile::tempdir().unwrap();
        let (c, w) = load(&d.path().join("config.json"));
        assert_eq!(w, None);
        assert_eq!(c.str("name_me"), "Moi");
        assert!(c.str("prompt").starts_with("Analyse ce dialogue"));
    }

    #[test]
    fn values_are_coerced_like_python() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            d.path(),
            r#"{"beam_size": "3", "gain_mic": "1.5", "autostop_min": 2.9, "num_ctx": 8192,
                "force_mono": "yes", "vad_threshold": true, "name_me": ["x"], "mine": {"a": 1}}"#,
        );
        let (c, w) = load(&p);
        assert_eq!(c["beam_size"], json!(3));
        assert_eq!(c["gain_mic"], json!(1.5));
        assert_eq!(c["autostop_min"], json!(2));
        assert_eq!(c["num_ctx"], json!("8192"));
        assert_eq!(c["force_mono"], json!(true), "wrong type keeps the default");
        assert_eq!(c["name_me"], json!("Moi"));
        assert_eq!(c["mine"], json!({"a": 1}), "unknown keys kept");
        assert_eq!(w.unwrap(), "Paramètres invalides ignorés : force_mono, vad_threshold, name_me");
    }

    #[test]
    fn unreadable_file_is_set_aside_not_overwritten() {
        for bad in ["{", "[]", "", "\u{0}"] {
            let d = tempfile::tempdir().unwrap();
            let p = write(d.path(), bad);
            let (c, w) = load(&p);
            assert_eq!(c, defaults());
            assert!(w.unwrap().contains("copie gardée"), "{bad:?}");
            assert_eq!(fs::read_to_string(d.path().join("config.json.bad")).unwrap(), bad);
            assert_eq!(fs::read_to_string(&p).unwrap(), bad);
        }
    }

    #[test]
    fn save_then_load() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/config.json");
        let mut c = defaults();
        c.insert("name_me".into(), json!("Ali"));
        save(&p, &c).unwrap();
        assert_eq!(load(&p), (c, None));
    }
}

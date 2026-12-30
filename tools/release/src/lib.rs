//! Publishing a version: the signing key, the signed archive and its
//! manifest (read by `crates/update`), the licence notices.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde_json::Value;
use transcribe::remote::PROGRAM as ASR_EXE;
use transcribe::voices::remote::{DIR as VOICES, FINGERPRINT, NEMOTRON, PROGRAM as VOICES_EXE, SEGMENTATION, TURNS};
use update::{archive_name, digest, hex, parse, write_text, Manifest, APP_EXE, MANIFEST};

/// The summary helper, next to the app.
pub const LLM_EXE: &str = if cfg!(windows) { "meetingai-llm.exe" } else { "meetingai-llm" };
pub use engine::api::{LICENCE, NOTICES};

// ---------------------------------------------------------------- key

/// A new key in `key_file` (refused if it exists: losing the old one
/// means installed apps no longer accept updates), and its public half
/// written to `public_rs` (crates/update/src/key.rs).
pub fn keygen(key_file: &Path, public_rs: &Path) -> Result<VerifyingKey> {
    if key_file.exists() {
        bail!("{} existe déjà : on ne remplace jamais la clé.", key_file.display());
    }
    if let Some(d) = key_file.parent() {
        fs::create_dir_all(d)?;
    }
    let k = update::new_key()?;
    let mut f = File::options().write(true).create_new(true).open(key_file)?;
    f.write_all(hex(&k.to_bytes()).as_bytes())?;
    f.sync_all()?;
    let pk = k.verifying_key();
    write_public(public_rs, &pk)?;
    Ok(pk)
}

pub fn write_public(public_rs: &Path, pk: &VerifyingKey) -> Result<()> {
    let bytes: Vec<String> = pk.to_bytes().iter().map(|b| format!("0x{b:02x}")).collect();
    let rows: Vec<String> = bytes.chunks(8).map(|c| format!("    {},", c.join(", "))).collect();
    let text = format!(
        "//! The public key published versions are signed with. The private key\n\
         //! stays on the publisher's PC (`release keygen`), never in this repository.\n\
         //! All zeros would mean no key: no update accepted.\n\
         \n\
         #[rustfmt::skip]\n\
         pub const PUBLIC_KEY: [u8; 32] = [\n{}\n];\n",
        rows.join("\n")
    );
    fs::write(public_rs, text)?;
    Ok(())
}

// --------------------------------------------------------------- pack

/// Our own licence, shipped with the app: who owns it and the exception
/// (`COPYRIGHT.md`), then the whole text (`LICENSE`).
pub fn licence(root: &Path) -> Result<String> {
    let read = |n: &str| fs::read_to_string(root.join(n)).with_context(|| format!("{n} absent"));
    let text = format!("{}\n{}\n\n{}", read("COPYRIGHT.md")?.trim_end(), "-".repeat(78), read("LICENSE")?);
    Ok(text.replace("\r\n", "\n").replace('\n', "\r\n"))
}

pub struct Pack<'a> {
    pub version: &'a str,
    /// Where meetingai(.exe) and its helpers were built.
    pub bin: &'a Path,
    /// The three voice models (`scripts\voice-models.ps1`).
    pub voices: &'a Path,
    /// The licence notices (`release licences`).
    pub notices: &'a Path,
    /// Our own licence ([`licence`]).
    pub licence: &'a str,
    /// The version folder to make (must not exist): the installer takes it.
    pub stage: &'a Path,
    /// The published versions (`source.txt` of installed apps).
    pub out: &'a Path,
}

/// Makes the version folder, its archive and the signed manifest, written
/// LAST: a half-copied version is never visible. `app_key`: the key built
/// into the app; another signing key is refused (the apps would refuse it).
pub fn pack(p: &Pack, key: &SigningKey, app_key: Option<&VerifyingKey>) -> Result<Manifest> {
    if parse(p.version).is_none() {
        bail!("version invalide : {:?} (attendu : 1.2.3)", p.version);
    }
    if app_key != Some(&key.verifying_key()) {
        bail!("cette clé n'est pas celle de l'appli (crates/update/src/key.rs) : les applis refuseraient la version");
    }
    if let Some(newest) = published(p.out)?.last() {
        if parse(p.version) <= parse(newest) {
            bail!("la version {} est déjà publiée ou plus récente : choisissez plus que {newest}", newest);
        }
    }
    if p.stage.exists() {
        bail!("{} existe déjà", p.stage.display());
    }
    fs::create_dir_all(p.stage)?;
    for exe in [APP_EXE, ASR_EXE, LLM_EXE, VOICES_EXE, TURNS] {
        let from = p.bin.join(exe);
        fs::copy(&from, p.stage.join(exe)).with_context(|| format!("{} absent", from.display()))?;
    }
    fs::create_dir(p.stage.join(VOICES))?;
    for m in [SEGMENTATION, FINGERPRINT, NEMOTRON] {
        let from = p.voices.join(m);
        fs::copy(&from, p.stage.join(VOICES).join(m)).with_context(|| format!("{} absent", from.display()))?;
    }
    fs::copy(p.notices, p.stage.join(NOTICES)).with_context(|| format!("{} absent", p.notices.display()))?;
    fs::write(p.stage.join(LICENCE), p.licence)?;
    fs::write(p.stage.join("version.txt"), p.version)?;

    fs::create_dir_all(p.out)?;
    let name = archive_name(p.version);
    let tmp = p.out.join(format!(".{name}.tmp"));
    zip_dir(p.stage, &tmp)?;
    fs::rename(&tmp, p.out.join(&name))?;
    let (sha, size) = digest(&p.out.join(&name))?;
    let m = Manifest::signed(p.version, &sha, size, key);
    m.check(&key.verifying_key())?;
    write_text(&p.out.join(MANIFEST), &serde_json::to_string_pretty(&m)?)?;
    Ok(m)
}

/// The versions whose archive is in `out`, oldest first.
pub fn published(out: &Path) -> Result<Vec<String>> {
    let mut v: Vec<String> = match fs::read_dir(out) {
        Ok(d) => d
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let v = n.strip_prefix("MeetingAI-")?.strip_suffix(".zip")?.to_string();
                parse(&v).is_some().then_some(v)
            })
            .collect(),
        Err(_) => vec![],
    };
    v.sort_by_key(|x| parse(x));
    Ok(v)
}

/// The next version after what is published: 0.1.0 at first, then the
/// last number + 1.
pub fn next_version(out: &Path) -> Result<String> {
    Ok(match published(out)?.last().and_then(|v| parse(v)) {
        Some((a, b, c)) => format!("{a}.{b}.{}", c + 1),
        None => "0.1.0".into(),
    })
}

fn zip_dir(dir: &Path, to: &Path) -> Result<()> {
    let mut files = vec![];
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut z = zip::ZipWriter::new(File::create(to)?);
    let o = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6))
        .large_file(true);
    for rel in files {
        z.start_file(rel.replace('\\', "/"), o)?;
        std::io::copy(&mut File::open(dir.join(&rel))?, &mut z)?;
    }
    z.finish()?.sync_all()?;
    Ok(())
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            walk(root, &p, out)?;
        } else {
            out.push(p.strip_prefix(root)?.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

// ----------------------------------------------------------- licences

/// One shipped package.
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub license: String,
    pub repository: String,
    pub authors: Vec<String>,
    pub dir: PathBuf,
    /// Our own crates are not listed.
    pub ours: bool,
}

/// The packages built into `roots` for Windows (normal dependencies only:
/// build tools and tests are not shipped), from `cargo metadata`.
pub fn shipped(workspace: &Path, roots: &[&str]) -> Result<Vec<Package>> {
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc", "--locked"])
        .current_dir(workspace)
        .output()
        .context("cargo metadata")?;
    if !out.status.success() {
        bail!("cargo metadata : {}", String::from_utf8_lossy(&out.stderr));
    }
    let m: Value = serde_json::from_slice(&out.stdout)?;
    packages(&m, roots)
}

pub fn packages(m: &Value, roots: &[&str]) -> Result<Vec<Package>> {
    let all: HashMap<&str, &Value> =
        m["packages"].as_array().context("metadata")?.iter().filter_map(|p| Some((p["id"].as_str()?, p))).collect();
    let nodes: HashMap<&str, &Value> = m["resolve"]["nodes"]
        .as_array()
        .context("metadata")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let mut stack: Vec<&str> = all
        .values()
        .filter(|p| roots.contains(&p["name"].as_str().unwrap_or("")))
        .filter_map(|p| p["id"].as_str())
        .collect();
    if stack.len() != roots.len() {
        bail!("paquets introuvables : {roots:?}");
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for d in nodes.get(id).and_then(|n| n["deps"].as_array()).into_iter().flatten() {
            let normal = d["dep_kinds"].as_array().is_some_and(|k| k.iter().any(|k| k["kind"].is_null()));
            if normal {
                if let Some(p) = d["pkg"].as_str() {
                    stack.push(p);
                }
            }
        }
    }
    let mut v: Vec<Package> = seen
        .into_iter()
        .map(|id| {
            let p = all[id];
            let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
            Package {
                name: s("name"),
                version: s("version"),
                license: s("license"),
                repository: s("repository"),
                authors: p["authors"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect())
                    .unwrap_or_default(),
                dir: Path::new(p["manifest_path"].as_str().unwrap_or(""))
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default(),
                ours: p["source"].is_null(),
            }
        })
        .collect();
    v.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(v)
}

fn is_licence_file(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "THIRD-PARTY-LICENSE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT"]
        .iter()
        .any(|p| n.starts_with(p))
}

/// The licence files at the top of a package.
pub fn licence_files(p: &Package) -> Vec<PathBuf> {
    files_in(&p.dir)
}

/// For `-sys` crates, the licences of the C/C++ project they carry
/// (whisper.cpp/LICENSE, llama.cpp/LICENSE).
pub fn nested_licence_files(p: &Package) -> Vec<PathBuf> {
    if !(p.name.ends_with("-sys") || p.name.contains("-sys-")) {
        return vec![];
    }
    sorted(&p.dir).into_iter().filter(|d| d.is_dir()).flat_map(|d| files_in(&d)).collect()
}

fn sorted(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(d).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn files_in(d: &Path) -> Vec<PathBuf> {
    sorted(d)
        .into_iter()
        .filter(|f| f.is_file() && f.file_name().is_some_and(|n| is_licence_file(&n.to_string_lossy())))
        .collect()
}

/// The one licence chosen from an SPDX expression: MIT when offered.
fn chosen(expr: &str) -> String {
    let e = expr.replace('/', " OR ");
    let alts: Vec<&str> = e.split(" OR ").map(|s| s.trim_matches(|c| c == '(' || c == ')' || c == ' ')).collect();
    if alts.len() > 1 && alts.contains(&"MIT") {
        return "MIT".into();
    }
    if alts.len() > 1 && alts.contains(&"Apache-2.0") {
        return "Apache-2.0".into();
    }
    expr.trim().to_string()
}

/// The text of a package's licence: its own files, else those of a
/// package from the same repository, else the standard text.
pub fn licence_texts(p: &Package, all: &[Package], texts: &Path) -> Result<Vec<(String, String)>> {
    let read = |files: Vec<PathBuf>| -> Result<Vec<(String, String)>> {
        files
            .into_iter()
            .map(|f| {
                let t = fs::read_to_string(&f).with_context(|| f.display().to_string())?;
                let rel = f
                    .strip_prefix(&p.dir)
                    .map(|r| r.to_path_buf())
                    .unwrap_or_else(|_| f.file_name().unwrap_or_default().into());
                Ok((rel.to_string_lossy().replace('\\', "/"), t))
            })
            .collect()
    };
    let mut v = read(nested_licence_files(p))?;
    let own = licence_files(p);
    if !own.is_empty() {
        v.splice(0..0, read(own)?);
        return Ok(v);
    }
    if !p.repository.is_empty() {
        let repo = p.repository.trim_end_matches('/');
        if let Some(s) = all
            .iter()
            .find(|q| q.repository.trim_end_matches('/') == repo && q.name != p.name && !licence_files(q).is_empty())
        {
            let mut theirs = vec![];
            for f in licence_files(s) {
                let n = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
                theirs.push((format!("{n} ({})", s.name), fs::read_to_string(&f)?));
            }
            v.splice(0..0, theirs);
            return Ok(v);
        }
    }
    let id = chosen(&p.license);
    let file = texts.join(format!("{id}.txt"));
    let t = fs::read_to_string(&file)
        .with_context(|| format!("pas de texte pour la licence {id} de {} ({})", p.name, file.display()))?;
    let who = if p.authors.is_empty() { format!("the {} authors", p.name) } else { p.authors.join(", ") };
    v.insert(0, (format!("{id} (standard text)"), t.replace("{COPYRIGHT}", &format!("Copyright (c) {who}"))));
    Ok(v)
}

/// The whole notices file: our notices (NVIDIA, models), then every Rust
/// package with its licence, each different text once.
pub fn notices(version: &str, packages: &[Package], licences_dir: &Path) -> Result<String> {
    let mut s = format!(
        "Meeting AI {version}\n\
         Composants tiers et leurs licences / Third-party components and their licences\n\
         {}\n\n",
        "=".repeat(78)
    );
    let mut extra: Vec<PathBuf> = fs::read_dir(licences_dir.join("notices"))?.flatten().map(|e| e.path()).collect();
    extra.sort();
    for f in extra {
        s += &fs::read_to_string(&f)?;
        s += &format!("\n{}\n\n", "-".repeat(78));
    }
    let theirs: Vec<&Package> = packages.iter().filter(|p| !p.ours).collect();
    s += &format!("Rust components ({}), built into MeetingAI.exe, meetingai.exe and its helpers\n\n", theirs.len());
    // each different text once, with the packages that use it
    let mut by_text: BTreeMap<String, (Vec<String>, String)> = BTreeMap::new();
    for p in &theirs {
        let repo = if p.repository.is_empty() { String::new() } else { format!("  {}", p.repository) };
        s += &format!("{} {} — {}{repo}\n", p.name, p.version, p.license);
        for (title, text) in licence_texts(p, packages, &licences_dir.join("texts"))? {
            let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let e = by_text.entry(key).or_insert_with(|| (vec![], text.clone()));
            e.0.push(format!("{} {} ({title})", p.name, p.version));
        }
    }
    s += &format!("\n{}\nLicence texts\n{}\n", "=".repeat(78), "=".repeat(78));
    let mut groups: Vec<(Vec<String>, String)> = by_text.into_values().collect();
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    for (users, text) in groups {
        s += &format!("\n{}\nUsed by: {}\n\n{}\n", "-".repeat(78), users.join(", "), text.trim_end());
    }
    Ok(s.replace("\r\n", "\n").replace('\n', "\r\n"))
}

/// Signs the list of models into `out`, if the app can read it and the key
/// is the one installed apps know. Returns the file.
pub fn models(list: &str, out: &Path, key: &SigningKey, known: Option<&VerifyingKey>) -> Result<PathBuf> {
    if known != Some(&key.verifying_key()) {
        bail!("cette clé n'est pas celle que l'appli connaît (crates/update/src/key.rs)");
    }
    engine::catalog::parse(list, "0.0.0", false).context("liste refusée")?;
    let to = out.join(update::list::LIST);
    let sealed = update::list::seal(list, key)?;
    fs::create_dir_all(out)?;
    update::write_text(&to, &sealed)?;
    Ok(to)
}

/// A hex string as a key file's content, checked.
pub fn public_of(key_file: &Path) -> Result<VerifyingKey> {
    Ok(update::read_key(key_file)?.verifying_key())
}

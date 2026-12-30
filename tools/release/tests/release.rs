//! Publishing: what the tool makes is what installed apps accept.

use std::fs;
use std::path::Path;

use ed25519_dalek::SigningKey;
use release::{keygen, next_version, pack, Pack, LICENCE, LLM_EXE, NOTICES};
use transcribe::remote::PROGRAM as ASR_EXE;
use transcribe::voices::remote::{PROGRAM, TURNS};
use update::{archive_name, Updater, APP_EXE, LAUNCHER_EXE, MANIFEST};

fn key() -> SigningKey {
    SigningKey::from_bytes(&[5; 32])
}

struct Rig {
    t: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join(APP_EXE), b"the app").unwrap();
        fs::write(bin.join(LLM_EXE), b"the helper").unwrap();
        fs::write(bin.join(ASR_EXE), b"the other models").unwrap();
        fs::write(bin.join(PROGRAM), b"the voices").unwrap();
        fs::write(bin.join(TURNS), b"the turns").unwrap();
        fs::create_dir(t.path().join("voices")).unwrap();
        fs::write(t.path().join("voices/nemotron.gguf"), b"n").unwrap();
        fs::write(t.path().join("voices/segmentation.onnx"), b"s").unwrap();
        fs::write(t.path().join("voices/fingerprint.onnx"), b"f").unwrap();
        fs::write(t.path().join("notices.txt"), "MIT\r\n").unwrap();
        Rig { t }
    }
    fn p(&self, n: &str) -> std::path::PathBuf {
        self.t.path().join(n)
    }
    fn pack(&self, v: &str, k: &SigningKey) -> anyhow::Result<update::Manifest> {
        let (bin, notices, stage, out) =
            (self.p("bin"), self.p("notices.txt"), self.p(&format!("stage/{v}")), self.p("out"));
        pack(
            &Pack {
                version: v,
                bin: &bin,
                voices: &self.p("voices"),
                notices: &notices,
                licence: "AGPL",
                stage: &stage,
                out: &out,
            },
            k,
            Some(&key().verifying_key()),
        )
    }
}

/// An installed app at `root` running `v`, reading `out`.
fn install(root: &Path, v: &str, out: &Path) -> std::path::PathBuf {
    let dir = root.join("versions").join(v);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(APP_EXE), b"old").unwrap();
    fs::write(root.join(LAUNCHER_EXE), b"l").unwrap();
    fs::write(root.join("source.txt"), out.to_str().unwrap()).unwrap();
    dir.join(APP_EXE)
}

#[test]
fn a_packed_version_is_accepted_by_installed_apps() {
    let r = Rig::new();
    let m = r.pack("1.1.0", &key()).unwrap();
    assert_eq!(m.file, archive_name("1.1.0"));
    // the folder for the installer
    let stage = r.p("stage/1.1.0");
    assert_eq!(fs::read(stage.join(APP_EXE)).unwrap(), b"the app");
    assert_eq!(fs::read(stage.join(LLM_EXE)).unwrap(), b"the helper");
    assert_eq!(fs::read_to_string(stage.join(NOTICES)).unwrap(), "MIT\r\n");
    assert_eq!(fs::read_to_string(stage.join(LICENCE)).unwrap(), "AGPL");
    assert_eq!(fs::read_to_string(stage.join("version.txt")).unwrap(), "1.1.0");

    // the app finds them there
    assert!(transcribe::voices::remote::Remote::in_app(&stage).is_some());

    let root = r.p("app");
    let exe = install(&root, "1.0.0", &r.p("out"));
    let u = Updater::installed(&exe, "1.0.0", key().verifying_key()).unwrap();
    assert_eq!(u.check().unwrap().as_deref(), Some("1.1.0"));
    let got = root.join("versions/1.1.0");
    for n in [
        APP_EXE,
        LLM_EXE,
        ASR_EXE,
        PROGRAM,
        TURNS,
        "voices/segmentation.onnx",
        "voices/fingerprint.onnx",
        "voices/nemotron.gguf",
        NOTICES,
        LICENCE,
        "version.txt",
    ] {
        assert_eq!(fs::read(got.join(n)).unwrap(), fs::read(stage.join(n)).unwrap(), "{n}");
    }
    // nothing left in the published folder but the archive and the manifest
    let mut left: Vec<String> =
        fs::read_dir(r.p("out")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, [archive_name("1.1.0"), MANIFEST.to_string()]);
}

#[test]
fn the_licence_has_the_owner_the_exception_and_the_whole_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let t = release::licence(&root).unwrap();
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} missing"));
    assert!(at("Copyright (C) 2026 Alireza") < at("NVIDIA CUDA Toolkit"));
    assert!(at("NVIDIA CUDA Toolkit") < at("GNU AFFERO GENERAL PUBLIC LICENSE\r\n"));
    assert!(at("TERMS AND CONDITIONS") < at("END OF TERMS AND CONDITIONS"));
    assert!(!t.replace("\r\n", "").contains('\n'), "Notepad line ends");
}

#[test]
fn only_the_apps_key_and_a_newer_version_are_published() {
    let r = Rig::new();
    let other = SigningKey::from_bytes(&[6; 32]);
    let e = r.pack("1.0.0", &other).unwrap_err().to_string();
    assert!(e.contains("pas celle de l'appli"), "{e}");
    let e = pack(
        &Pack {
            version: "1.0.0",
            bin: &r.p("bin"),
            voices: &r.p("voices"),
            notices: &r.p("notices.txt"),
            licence: "",
            stage: &r.p("s"),
            out: &r.p("out"),
        },
        &key(),
        None,
    )
    .unwrap_err();
    assert!(e.to_string().contains("pas celle de l'appli"), "no key in the app");
    for bad in ["1.0", "v1.0.0", "1.0.0-beta", ""] {
        assert!(r.pack(bad, &key()).unwrap_err().to_string().contains("version invalide"), "{bad}");
    }
    assert!(!r.p("out").join(MANIFEST).exists());

    r.pack("1.0.0", &key()).unwrap();
    let before = fs::read(r.p("out").join(MANIFEST)).unwrap();
    for same_or_older in ["1.0.0", "0.9.0"] {
        let e = r.pack(same_or_older, &key()).unwrap_err().to_string();
        assert!(e.contains("déjà publiée"), "{e}");
    }
    assert_eq!(fs::read(r.p("out").join(MANIFEST)).unwrap(), before, "the manifest is untouched");

    // a stage folder that is there already
    fs::create_dir_all(r.p("stage/1.0.5")).unwrap();
    assert!(r.pack("1.0.5", &key()).unwrap_err().to_string().contains("existe déjà"));
    // a voice model missing
    for (i, m) in ["voices/fingerprint.onnx", "voices/nemotron.gguf"].into_iter().enumerate() {
        fs::rename(r.p(m), r.p("voices/x")).unwrap();
        assert!(r.pack(&format!("1.0.{}", 7 + i), &key()).unwrap_err().to_string().contains("absent"), "{m}");
        fs::rename(r.p("voices/x"), r.p(m)).unwrap();
    }
    // the app missing from the build
    fs::remove_file(r.p("bin").join(LLM_EXE)).unwrap();
    assert!(r.pack("1.0.6", &key()).unwrap_err().to_string().contains("absent"));
    assert_eq!(fs::read(r.p("out").join(MANIFEST)).unwrap(), before);
}

#[test]
fn the_next_version_follows_the_published_ones() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(next_version(&t.path().join("none")).unwrap(), "0.1.0");
    for n in ["MeetingAI-0.1.9.zip", "MeetingAI-0.1.10.zip", "MeetingAI-0.1.2.zip", "MeetingAI-9.0.zip", "other.zip"] {
        fs::write(t.path().join(n), b"").unwrap();
    }
    assert_eq!(next_version(t.path()).unwrap(), "0.1.11");
}

#[test]
fn a_key_is_made_once_and_its_public_half_given_to_the_app() {
    let t = tempfile::tempdir().unwrap();
    let (k, rs) = (t.path().join("keys/update-key"), t.path().join("key.rs"));
    let pk = keygen(&k, &rs).unwrap();
    assert_eq!(update::read_key(&k).unwrap().verifying_key(), pk);
    let text = fs::read_to_string(&rs).unwrap();
    assert!(text.contains("pub const PUBLIC_KEY: [u8; 32] = ["));
    let bytes: Vec<u8> = text
        .split(|c: char| !c.is_ascii_hexdigit() && c != 'x')
        .filter_map(|w| w.strip_prefix("0x"))
        .map(|h| u8::from_str_radix(h, 16).unwrap())
        .collect();
    assert_eq!(bytes, pk.to_bytes());
    // never replaced
    let before = fs::read(&k).unwrap();
    assert!(keygen(&k, &rs).unwrap_err().to_string().contains("existe déjà"));
    assert_eq!(fs::read(&k).unwrap(), before);
}

#[test]
fn the_notices_cover_what_the_app_ships() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let p = release::shipped(&root, &["meetingai", "asr", "llama", "meetingai-launcher"]).unwrap();
    let text = release::notices("1.2.3", &p, &root.join("licences")).unwrap();
    assert!(text.starts_with("Meeting AI 1.2.3"));
    assert!(!text.replace("\r\n", "").contains('\n'), "Windows line ends");
    for must in [
        "NVIDIA CUDA Runtime",
        "Qwen3.5-9B",
        "Cohere Transcribe 2",
        "transcribe-cpp-sys 0.6.0 (LICENSE)",
        "transcribe-cpp-sys 0.6.0 (THIRD-PARTY-LICENSES.md)",
        "Silero",
        "whisper-rs-sys 0.15.0 (whisper.cpp/LICENSE)",
        "(llama.cpp/LICENSE)",
        "The ggml authors",
        "Mozilla Public License Version 2.0",
        "sonora-aec3",
        "tauri ",
        "ed25519-dalek",
    ] {
        assert!(text.contains(must), "{must}");
    }
    // our own crates are not third parties; build tools are not shipped
    for line in text.lines() {
        for ours in ["engine ", "meetingai-core ", "recorder ", "update ", "summary "] {
            assert!(!line.starts_with(ours), "{line}");
        }
        assert!(!line.starts_with("cc "), "{line}");
    }
}

#[test]
fn the_signed_list_of_models_is_what_the_app_reads() {
    let t = tempfile::tempdir().unwrap();
    let vk = key().verifying_key();
    let out = t.path().join("out");
    let list = engine::catalog::BUILT_IN;
    let to = release::models(list, &out, &key(), Some(&vk)).unwrap();
    assert_eq!(to, out.join("models.json"));
    let sealed = fs::read_to_string(&to).unwrap();
    assert_eq!(update::list::open(&sealed, &vk).unwrap(), list);
    // a wrong list, or a key the app does not know, publishes nothing
    fs::remove_file(&to).unwrap();
    assert!(release::models(&list.replace("https:", "http:"), &out, &key(), Some(&vk)).is_err());
    let other = SigningKey::from_bytes(&[6; 32]);
    assert!(release::models(list, &out, &other, Some(&vk)).is_err());
    assert!(release::models(list, &out, &key(), None).is_err());
    assert!(!to.exists());
}

//! Signed versions: found, checked, prepared next to the one in use,
//! confirmed, cleaned.

mod support;

use std::fs;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use support::*;
use update::{archive_name, parse, public_key, Manifest, Source, Updater, APP_EXE, MANIFEST};

fn updater(root: &std::path::Path, v: &str) -> Updater {
    Updater::new(root, v, key().verifying_key())
}

#[test]
fn versions_are_exactly_three_numbers() {
    assert_eq!(parse("0.1.0"), Some((0, 1, 0)));
    assert_eq!(parse("12.0.999999"), Some((12, 0, 999_999)));
    assert!(parse("1.2.10") > parse("1.2.9"));
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.2.3 ",
        " 1.2.3",
        "1.-2.3",
        "1.+2.3",
        "1.2.x",
        "1..3",
        "1234567.0.0",
        "1.2.3\n",
    ] {
        assert_eq!(parse(bad), None, "{bad:?}");
    }
}

#[test]
fn a_signed_manifest_is_accepted_and_any_change_refused() {
    let k = key();
    let pk = k.verifying_key();
    let good = Manifest::signed("1.2.3", &"a".repeat(64), 1000, &k);
    good.check(&pk).unwrap();

    let mut m = good.clone();
    m.version = "1.2.4".into();
    m.file = archive_name("1.2.4");
    assert!(m.check(&pk).unwrap_err().to_string().contains("signature"));
    let mut m = good.clone();
    m.sha256 = "b".repeat(64);
    assert!(m.check(&pk).unwrap_err().to_string().contains("signature"));
    let mut m = good.clone();
    m.size = 1001;
    assert!(m.check(&pk).unwrap_err().to_string().contains("signature"));
    let mut m = good.clone();
    m.signature = m.signature.replacen('0', "1", 1).replacen('a', "b", 1);
    assert!(m.check(&pk).is_err());
    let mut m = good.clone();
    m.signature.clear();
    assert!(m.check(&pk).unwrap_err().to_string().contains("signature absente"));

    // another key
    let other = ed25519_dalek::SigningKey::from_bytes(&[8; 32]).verifying_key();
    assert!(good.check(&other).unwrap_err().to_string().contains("signature invalide"));

    // fields checked before the signature
    let mut m = good.clone();
    m.file = "evil.zip".into();
    assert!(m.check(&pk).unwrap_err().to_string().contains("nom de fichier"));
    let m = Manifest::signed("1.2.3", "ABC", 1000, &k);
    assert!(m.check(&pk).unwrap_err().to_string().contains("empreinte"));
    let m = Manifest::signed("1.2.3", &"A".repeat(64), 1000, &k);
    assert!(m.check(&pk).unwrap_err().to_string().contains("empreinte"));
    let m = Manifest::signed("1.2.3", &"a".repeat(64), 0, &k);
    assert!(m.check(&pk).unwrap_err().to_string().contains("taille"));
    let m = Manifest::signed("1.2.3", &"a".repeat(64), update::MAX_SIZE + 1, &k);
    assert!(m.check(&pk).unwrap_err().to_string().contains("taille"));
    let m = Manifest::signed("v1.2.3", &"a".repeat(64), 10, &k);
    assert!(m.check(&pk).unwrap_err().to_string().contains("manifeste invalide"));
}

#[test]
fn the_app_has_the_publishers_key() {
    // made once on the publisher's PC (release keygen); all zeros = none
    let k = public_key().expect("crates/update/src/key.rs has no key");
    assert_eq!(update::hex(&k.to_bytes()), "4c57ac7f2de7ac3af68aa7c78a4a685272f6247758b5f167742332c90370fd9a");
}

#[test]
fn sources_are_a_folder_or_an_address() {
    let abs = if cfg!(windows) { r"C:\Releases" } else { "/srv/releases" };
    assert_eq!(Source::parse(abs), Some(Source::Folder(abs.into())));
    assert_eq!(Source::parse(" https://example.org/mai/ \n"), Some(Source::Web("https://example.org/mai".into())));
    assert_eq!(Source::parse("HTTP://127.0.0.1:8080"), Some(Source::Web("HTTP://127.0.0.1:8080".into())));
    for bad in ["", "releases", "./releases", "ftp://x", "file:///c/x", "https://", "https://a b", "\\\\?"] {
        assert_eq!(Source::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn a_newer_version_is_found_never_an_older_or_set_aside_one() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    let u = updater(&root, "1.0.0");
    assert_eq!(u.find().unwrap(), None, "nothing published yet");

    publish(&src, "1.0.0");
    assert_eq!(u.find().unwrap(), None, "same version");
    publish(&src, "0.9.9");
    assert_eq!(u.find().unwrap(), None, "older");
    publish(&src, "1.0.1");
    assert_eq!(u.find().unwrap().unwrap().version, "1.0.1");
    fs::write(root.join("bad.txt"), "0.5.0\r\n1.0.1\r\n").unwrap();
    assert_eq!(u.find().unwrap(), None, "set aside");

    // no source, or a relative one: nothing
    fs::write(root.join("source.txt"), "rel").unwrap();
    assert_eq!(u.find().unwrap(), None);
    fs::remove_file(root.join("source.txt")).unwrap();
    assert_eq!(u.find().unwrap(), None);
}

#[test]
fn a_bad_manifest_is_an_error_not_an_update() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    let u = updater(&root, "1.0.0");

    publish_with(&src, "2.0.0", &content("2.0.0"), &ed25519_dalek::SigningKey::from_bytes(&[9; 32]));
    assert!(u.find().unwrap_err().to_string().contains("signature invalide"));

    fs::write(src.join(MANIFEST), "{not json").unwrap();
    assert!(u.find().unwrap_err().to_string().contains("illisible"));
    fs::write(src.join(MANIFEST), vec![b' '; 70_000]).unwrap();
    assert!(u.find().unwrap_err().to_string().contains("trop gros"));
}

#[test]
fn a_version_is_prepared_whole_next_to_the_one_in_use() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    publish(&src, "1.1.0");
    let u = updater(&root, "1.0.0");

    assert_eq!(u.check().unwrap().as_deref(), Some("1.1.0"));
    let dir = root.join("versions/1.1.0");
    assert_eq!(read(&dir.join(APP_EXE)), "app 1.1.0");
    assert_eq!(read(&dir.join("licences/notice.txt")), "MIT");
    assert_eq!(read(&root.join("pending.txt")), "1.1.0");
    assert_eq!(read(&root.join("current.txt")), "1.0.0", "still the one in use");
    let mut left: Vec<String> =
        fs::read_dir(root.join("versions")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["1.0.0", "1.1.0"], "no download or staging left");

    // checked again: not copied twice
    fs::remove_file(src.join(archive_name("1.1.0"))).unwrap();
    assert_eq!(u.check().unwrap().as_deref(), Some("1.1.0"));
    assert_eq!(u.ready().as_deref(), Some("1.1.0"));
}

fn refused(entries: Vec<(String, Vec<u8>)>, why: &str) {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    publish_with(&src, "1.1.0", &entries, &key());
    let u = updater(&root, "1.0.0");
    let e = format!("{:#}", u.check().unwrap_err());
    assert!(e.contains(why), "{e}");
    let left: Vec<String> =
        fs::read_dir(root.join("versions")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(left, ["1.0.0"], "nothing kept");
    assert!(!root.join("pending.txt").exists());
    assert!(!t.path().join("evil.txt").exists() && !root.join("evil.txt").exists());
    assert_eq!(u.ready(), None);
}

#[test]
fn a_version_without_the_app_or_with_another_number_is_refused() {
    let mut c = content("1.1.0");
    c.retain(|(n, _)| n != APP_EXE);
    refused(c, "contenu inattendu");
    let mut c = content("1.1.0");
    c.retain(|(n, _)| n != "version.txt");
    refused(c, "contenu inattendu");
    let mut c = content("1.1.0");
    c[2].1 = b"1.2.0".to_vec();
    refused(c, "contenu inattendu");
}

#[test]
fn paths_leaving_the_version_folder_are_refused() {
    for evil in [
        "../evil.txt",
        "../../evil.txt",
        "/evil.txt",
        "a/../../evil.txt",
        "C:/evil.txt",
        "evil.txt:ads",
        "a/./b",
        "dot./x",
        "space /x",
    ] {
        let mut c = content("1.1.0");
        c.push((evil.to_string(), b"x".to_vec()));
        refused(c, "chemin refusé");
    }
}

#[test]
fn a_changed_or_cut_archive_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    let u = updater(&root, "1.0.0");

    publish(&src, "1.1.0");
    let pkg = src.join(archive_name("1.1.0"));
    let mut b = fs::read(&pkg).unwrap();
    let i = b.len() / 2;
    b[i] ^= 1;
    fs::write(&pkg, &b).unwrap();
    assert!(u.check().unwrap_err().to_string().contains("incomplet ou modifié"));

    b[i] ^= 1;
    b.truncate(b.len() - 10);
    fs::write(&pkg, &b).unwrap();
    assert!(u.check().unwrap_err().to_string().contains("incomplet ou modifié"));

    b.extend_from_slice(&[0; 20]);
    fs::write(&pkg, &b).unwrap();
    assert!(u.check().unwrap_err().to_string().contains("incomplet ou modifié"));

    fs::remove_file(&pkg).unwrap();
    assert!(u.check().unwrap_err().to_string().contains("archive absente"));
    assert!(!root.join("pending.txt").exists());
    assert_eq!(fs::read_dir(root.join("versions")).unwrap().count(), 1);
}

#[test]
fn a_version_comes_from_an_address_too() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    let server = serve(&src);
    install(&root, "1.0.0", &server.url);
    let u = updater(&root, "1.0.0");
    assert_eq!(u.check().unwrap(), None, "404: nothing published");
    publish(&src, "1.1.0");
    assert_eq!(u.check().unwrap().as_deref(), Some("1.1.0"));
    assert_eq!(read(&root.join("versions/1.1.0").join(APP_EXE)), "app 1.1.0");
    assert!(server.hits.load(Ordering::SeqCst) >= 3);
}

#[test]
fn confirming_makes_the_tried_version_the_one_in_use() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("app");
    install(&root, "1.0.0", "");
    install(&root, "1.1.0", "");
    fs::write(root.join("current.txt"), "1.0.0").unwrap();
    fs::write(root.join("pending.txt"), "1.1.0").unwrap();

    // the old version starting does not adopt the new one
    updater(&root, "1.0.0").confirm().unwrap();
    assert_eq!(read(&root.join("current.txt")), "1.0.0");
    assert_eq!(read(&root.join("pending.txt")), "1.1.0");
    assert_eq!(read(&root.join("started.txt")), "1.0.0");

    updater(&root, "1.1.0").confirm().unwrap();
    assert_eq!(read(&root.join("current.txt")), "1.1.0");
    assert!(!root.join("pending.txt").exists());
    assert_eq!(read(&root.join("started.txt")), "1.1.0");
}

#[test]
fn cleaning_keeps_what_is_used_and_one_version_to_go_back_to() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("app");
    for v in ["0.8.0", "0.9.0", "0.10.0", "1.0.0", "1.1.0", "1.2.0"] {
        install(&root, v, "");
    }
    fs::create_dir_all(root.join("versions/.staging-1.3.0")).unwrap();
    fs::write(root.join("versions/.download-1.3.0.zip"), b"x").unwrap();
    fs::create_dir_all(root.join("versions/notes")).unwrap();
    fs::write(root.join("current.txt"), "1.0.0").unwrap();
    fs::write(root.join("pending.txt"), "1.2.0").unwrap();
    fs::write(root.join("bad.txt"), "0.10.0\r\n").unwrap();

    updater(&root, "1.1.0").clean();
    let mut left: Vec<String> =
        fs::read_dir(root.join("versions")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    // running, current, pending; the newest older not set aside is 1.0.0
    // (current already); 0.10.0 is bad; foreign folders stay
    assert_eq!(left, ["1.0.0", "1.1.0", "1.2.0", "notes"]);

    // the previous one is kept even when it is not current
    install(&root, "0.9.0", "");
    fs::write(root.join("current.txt"), "1.1.0").unwrap();
    fs::remove_file(root.join("pending.txt")).unwrap();
    updater(&root, "1.1.0").clean();
    let mut left: Vec<String> =
        fs::read_dir(root.join("versions")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["1.0.0", "1.1.0", "notes"]);
}

#[test]
fn only_an_installed_app_updates() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("app");
    let exe = install(&root, "1.0.0", "");
    let pk = key().verifying_key();
    let u = Updater::installed(&exe, "1.0.0", pk).unwrap();
    assert_eq!(u.root(), root);
    assert!(Updater::installed(&exe, "1.0.1", pk).is_none(), "another version's folder");
    assert!(Updater::installed(&t.path().join("target/release").join(APP_EXE), "1.0.0", pk).is_none());
    fs::remove_file(root.join(update::LAUNCHER_EXE)).unwrap();
    assert!(Updater::installed(&exe, "1.0.0", pk).is_none(), "no launcher");
}

#[test]
fn the_background_check_waits_for_idle_and_tells_once() {
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    install(&root, "1.0.0", src.to_str().unwrap());
    fs::create_dir_all(root.join("versions/.staging-9.9.9")).unwrap();
    publish(&src, "1.1.0");
    let u = Arc::new(updater(&root, "1.0.0").with_every(Duration::from_millis(100)));
    let idle = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let (etx, erx) = mpsc::channel();
    let i = idle.clone();
    let h = u.start(
        move |v| tx.send(v.to_string()).unwrap(),
        move |e| etx.send(e.to_string()).unwrap(),
        move || i.load(Ordering::SeqCst),
    );
    assert!(rx.recv_timeout(Duration::from_secs(7)).is_err(), "busy: nothing copied");
    assert!(!root.join("versions/1.1.0").exists());
    assert!(!root.join("versions/.staging-9.9.9").exists(), "cleaned at start");
    idle.store(true, Ordering::SeqCst);
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), "1.1.0");
    assert!(erx.try_recv().is_err());
    // checked again and again: still the same version, not told again
    std::thread::sleep(Duration::from_millis(5600));
    assert!(rx.try_recv().is_err(), "told once");
    u.stop();
    h.join().unwrap();
    assert!(rx.try_recv().is_err(), "told once");
}

#[test]
fn a_list_of_models_is_only_the_publishers() {
    use update::list::{open, seal, LIST};
    let (k, pk) = (key(), key().verifying_key());
    let sealed = seal("{\"number\": 2}", &k).unwrap();
    assert_eq!(open(&sealed, &pk).unwrap(), "{\"number\": 2}");
    // one character changed, another key, a signature taken from a version
    assert!(open(&sealed.replace(": 2", ": 3"), &pk).is_err());
    assert!(open(&seal("{}", &SigningKey::from_bytes(&[8; 32])).unwrap(), &pk).is_err());
    let m = Manifest::signed("1.0.0", &"a".repeat(64), 5, &k);
    let text = Manifest::payload(&m.version, &m.file, &m.sha256, m.size);
    assert!(open(&serde_json::json!({"list": text, "signature": m.signature}).to_string(), &pk).is_err());
    for bad in ["", "{}", "[]", &"x".repeat(2 << 20)] {
        assert!(open(bad, &pk).is_err());
    }
    // it comes from the same place as the versions, or is simply not there
    let t = tempfile::tempdir().unwrap();
    let (root, src) = (t.path().join("app"), t.path().join("rel"));
    fs::create_dir_all(&src).unwrap();
    install(&root, "1.0.0", src.to_str().unwrap());
    let u = updater(&root, "1.0.0");
    assert_eq!(u.models().unwrap(), None);
    fs::write(src.join(LIST), &sealed).unwrap();
    assert_eq!(u.models().unwrap().as_deref(), Some(&*sealed));
}

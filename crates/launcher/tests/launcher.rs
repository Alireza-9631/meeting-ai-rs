//! The real launcher program, with small scripts standing in for app
//! versions (Unix only: the logic is the same on Windows, tested in
//! crates/update/tests/launch.rs; Windows adds mutexes and a message box).
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn version(root: &Path, v: &str, script: &str) {
    let dir = root.join("versions").join(v);
    fs::create_dir_all(&dir).unwrap();
    let app = dir.join(update::APP_EXE);
    fs::write(&app, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o755)).unwrap();
}

fn install() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("Meeting AI");
    fs::create_dir_all(&root).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_meetingai-launcher"), root.join(update::LAUNCHER_EXE)).unwrap();
    // a working version: confirms (as the app does once its page is up),
    // and notes where it runs and the PATH it got
    let works = r#"echo "$(pwd)|$PATH" > ../../ran.txt; basename "$(pwd)" > ../../started.txt"#;
    version(&root, "1.0.0", works);
    version(&root, "1.1.0", works);
    version(&root, "1.2.0", "exit 3");
    fs::write(root.join("current.txt"), "1.0.0").unwrap();
    (t, root)
}

fn launch(root: &Path) -> bool {
    Command::new(root.join(update::LAUNCHER_EXE)).arg("--silent").status().unwrap().success()
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_string()
}

fn wait_for(p: &Path, want: &str) {
    for _ in 0..200 {
        if read(p) == want {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("{} is {:?}, not {want:?}", p.display(), read(p));
}

#[test]
fn the_launcher_starts_the_version_in_use_with_the_nvidia_folder_first() {
    let (_t, root) = install();
    assert!(launch(&root));
    wait_for(&root.join("started.txt"), "1.0.0");
    let ran = read(&root.join("ran.txt"));
    let (cwd, path) = ran.split_once('|').unwrap();
    assert!(cwd.ends_with("versions/1.0.0"), "{cwd}");
    let first = path.split(':').next().unwrap();
    assert_eq!(Path::new(first), root.join("components").join("cuda"));
}

#[test]
fn a_new_version_is_tried_and_a_failing_one_rolled_back() {
    let (_t, root) = install();
    fs::write(root.join("pending.txt"), "1.1.0").unwrap();
    assert!(launch(&root));
    assert_eq!(read(&root.join("started.txt")), "1.1.0");
    assert!(!root.join("trying.txt").exists());

    // the app adopts it once up (Updater::confirm); then 1.2.0 fails
    fs::write(root.join("current.txt"), "1.1.0").unwrap();
    fs::remove_file(root.join("pending.txt")).unwrap();
    fs::write(root.join("pending.txt"), "1.2.0").unwrap();
    assert!(launch(&root));
    assert_eq!(read(&root.join("bad.txt")), "1.2.0");
    assert!(!root.join("pending.txt").exists());
    wait_for(&root.join("started.txt"), "1.1.0");
}

#[test]
fn an_installation_without_versions_says_so() {
    let (_t, root) = install();
    fs::remove_dir_all(root.join("versions")).unwrap();
    assert!(!launch(&root));
}

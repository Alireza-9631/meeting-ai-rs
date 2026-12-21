#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use update::{archive_name, digest, Manifest, APP_EXE, LAUNCHER_EXE, MANIFEST};

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// A zip with these entries.
pub fn zip_of(path: &Path, entries: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (n, b) in entries {
        if n.ends_with('/') {
            z.add_directory(n.trim_end_matches('/'), o).unwrap();
        } else {
            z.start_file(*n, o).unwrap();
            z.write_all(b).unwrap();
        }
    }
    z.finish().unwrap();
}

/// The normal content of a version.
pub fn content(v: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (APP_EXE.to_string(), format!("app {v}").into_bytes()),
        ("meetingai-llm.exe".to_string(), b"llm".to_vec()),
        ("version.txt".to_string(), v.as_bytes().to_vec()),
        ("licences/notice.txt".to_string(), b"MIT".to_vec()),
    ]
}

/// Publishes `v` with `entries` into `src`, signed with `key`.
pub fn publish_with(src: &Path, v: &str, entries: &[(String, Vec<u8>)], key: &SigningKey) -> Manifest {
    fs::create_dir_all(src).unwrap();
    let e: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let pkg = src.join(archive_name(v));
    zip_of(&pkg, &e);
    let (sha, size) = digest(&pkg).unwrap();
    let m = Manifest::signed(v, &sha, size, key);
    fs::write(src.join(MANIFEST), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
    m
}

pub fn publish(src: &Path, v: &str) -> Manifest {
    publish_with(src, v, &content(v), &key())
}

/// An installation at `root` running `v`, reading versions from `source`.
pub fn install(root: &Path, v: &str, source: &str) -> PathBuf {
    let dir = root.join("versions").join(v);
    fs::create_dir_all(&dir).unwrap();
    for (n, b) in content(v) {
        let p = dir.join(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b).unwrap();
    }
    fs::write(root.join(LAUNCHER_EXE), b"launcher").unwrap();
    fs::write(root.join("current.txt"), v).unwrap();
    fs::write(root.join("source.txt"), source).unwrap();
    dir.join(APP_EXE)
}

pub fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

/// Serves the files of `dir` over HTTP; counts the requests.
pub struct Server {
    pub url: String,
    pub hits: Arc<AtomicUsize>,
}

pub fn serve(dir: &Path) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/releases/", l.local_addr().unwrap());
    let dir = dir.to_path_buf();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
            let name = path.strip_prefix("/releases/").unwrap_or("");
            let body = (!name.contains('/') && !name.is_empty()).then(|| fs::read(dir.join(name)).ok()).flatten();
            let _ = match body {
                Some(b) => {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
                    s.write_all(&b)
                }
                None => write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            };
        }
    });
    Server { url, hits }
}

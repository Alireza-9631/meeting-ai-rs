//! Model download against a local HTTP server: whole file, resume, a
//! server that ignores Range, a damaged file, cancel, errors.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use transcribe::models::{agent, download, present, ModelFile};
use transcribe::Cancelled;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    /// answers 200 with the whole file even when asked a range
    NoRange,
    /// sends half the body then closes
    Cut,
    NotFound,
    /// sends more bytes than announced in the model's size
    Bigger,
    /// no Content-Length, half the body, then closes: only the size check sees it
    ShortNoLength,
}

struct Server {
    url: String,
    ranges: Arc<std::sync::Mutex<Vec<Option<u64>>>>,
    hits: Arc<AtomicUsize>,
}

fn serve(body: Vec<u8>, mode: Mode) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/model.bin", l.local_addr().unwrap());
    let ranges = Arc::new(std::sync::Mutex::new(vec![]));
    let hits = Arc::new(AtomicUsize::new(0));
    let (r2, h2) = (ranges.clone(), hits.clone());
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            h2.fetch_add(1, Ordering::SeqCst);
            let mut rd = BufReader::new(c.try_clone().unwrap());
            let mut from = None;
            loop {
                let mut line = String::new();
                if rd.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    from = v.trim().trim_end_matches('-').parse::<u64>().ok();
                }
            }
            r2.lock().unwrap().push(from);
            let (status, part): (&str, &[u8]) = match (mode, from) {
                (Mode::NotFound, _) => ("404 Not Found", b""),
                (Mode::Normal | Mode::Cut | Mode::Bigger, Some(f)) => ("206 Partial Content", &body[f as usize..]),
                _ => ("200 OK", &body[..]),
            };
            let send = if matches!(mode, Mode::Cut | Mode::ShortNoLength) { &part[..part.len() / 2] } else { part };
            let head = if mode == Mode::ShortNoLength {
                format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n")
            } else {
                format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", part.len())
            };
            let _ = c.write_all(head.as_bytes());
            let _ = c.write_all(send);
            let _ = c.flush();
        }
    });
    Server { url, ranges, hits }
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

fn get(url: &str, body: &[u8], dest: &Path, cancel: &AtomicBool) -> anyhow::Result<Vec<(u64, u64)>> {
    let mut prog = vec![];
    download(&agent(Some(None)), url, body.len() as u64, &sha(body), dest, cancel, &mut |d, t| prog.push((d, t)))?;
    Ok(prog)
}

#[test]
fn whole_file_is_checked_and_renamed() {
    let body = data(3 << 20);
    let srv = serve(body.clone(), Mode::Normal);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("models").join("m.bin");
    let prog = get(&srv.url, &body, &dest, &AtomicBool::new(false)).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(!tmp.path().join("models/m.bin.part").exists());
    assert_eq!(prog.first(), Some(&(0, body.len() as u64)));
    assert_eq!(prog.last(), Some(&(body.len() as u64, body.len() as u64)));
    assert!(prog.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(*srv.ranges.lock().unwrap(), vec![None]);
}

#[test]
fn a_cut_download_resumes_where_it_stopped() {
    let body = data(2 << 20);
    let cut = serve(body.clone(), Mode::Cut);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    let e = get(&cut.url, &body, &dest, &AtomicBool::new(false)).unwrap_err();
    assert!(format!("{e:#}").contains("reprendra"), "{e:#}");
    let part = tmp.path().join("m.bin.part");
    let had = std::fs::metadata(&part).unwrap().len();
    assert_eq!(had, body.len() as u64 / 2);
    assert!(!dest.exists());
    // next try: asks only the rest
    let ok = serve(body.clone(), Mode::Normal);
    get(&ok.url, &body, &dest, &AtomicBool::new(false)).unwrap();
    assert_eq!(*ok.ranges.lock().unwrap(), vec![Some(had)]);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(!part.exists());
}

#[test]
fn a_server_that_ignores_range_restarts_the_file() {
    let body = data(1 << 20);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    std::fs::write(tmp.path().join("m.bin.part"), &body[..1000]).unwrap();
    let srv = serve(body.clone(), Mode::NoRange);
    get(&srv.url, &body, &dest, &AtomicBool::new(false)).unwrap();
    assert_eq!(*srv.ranges.lock().unwrap(), vec![Some(1000)]);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[test]
fn a_damaged_file_is_deleted() {
    let body = data(1 << 20);
    let srv = serve(body.clone(), Mode::Normal);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    let e = download(
        &agent(Some(None)),
        &srv.url,
        body.len() as u64,
        &sha(b"something else"),
        &dest,
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(e.to_string().contains("abîmé"));
    assert!(!dest.exists());
    assert!(!tmp.path().join("m.bin.part").exists());
    // a stale part with wrong bytes is caught too, without downloading again
    std::fs::write(tmp.path().join("m.bin.part"), vec![9u8; body.len()]).unwrap();
    let hits = srv.hits.load(Ordering::SeqCst);
    let e = get(&srv.url, &body, &dest, &AtomicBool::new(false)).unwrap_err();
    assert!(e.to_string().contains("abîmé"));
    assert_eq!(srv.hits.load(Ordering::SeqCst), hits);
}

#[test]
fn more_bytes_than_expected_is_refused() {
    let body = data(1 << 20);
    let srv = serve(body.clone(), Mode::Bigger);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    let small = &body[..body.len() / 2];
    let e = download(
        &agent(Some(None)),
        &srv.url,
        small.len() as u64,
        &sha(small),
        &dest,
        &AtomicBool::new(false),
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(e.to_string().contains("plus gros"));
    assert!(!tmp.path().join("m.bin.part").exists());
    // a part already bigger than the model is thrown away first
    std::fs::write(tmp.path().join("m.bin.part"), &body).unwrap();
    let srv = serve(small.to_vec(), Mode::Normal);
    get(&srv.url, small, &dest, &AtomicBool::new(false)).unwrap();
    assert_eq!(*srv.ranges.lock().unwrap(), vec![None]);
    assert_eq!(std::fs::read(&dest).unwrap(), small);
}

#[test]
fn cancel_keeps_the_part_for_later() {
    let body = data(4 << 20);
    let srv = serve(body.clone(), Mode::Normal);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    let cancel = AtomicBool::new(false);
    let mut prog = 0;
    let e = download(&agent(Some(None)), &srv.url, body.len() as u64, &sha(&body), &dest, &cancel, &mut |d, _| {
        prog = d;
        if d > 0 {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap_err();
    assert!(e.is::<Cancelled>());
    assert!(!dest.exists());
    let part = std::fs::metadata(tmp.path().join("m.bin.part")).unwrap().len();
    assert_eq!(part, prog);
    assert!(part > 0 && part < body.len() as u64);
}

#[test]
fn http_errors_say_so() {
    let srv = serve(vec![], Mode::NotFound);
    let tmp = tempfile::tempdir().unwrap();
    let e = get(&srv.url, &data(10), &tmp.path().join("m.bin"), &AtomicBool::new(false)).unwrap_err();
    assert!(e.to_string().contains("HTTP 404"), "{e}");
    // nobody listening
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/x", l.local_addr().unwrap());
    drop(l);
    let e = get(&url, &data(10), &tmp.path().join("m.bin"), &AtomicBool::new(false)).unwrap_err();
    assert!(e.to_string().contains("Vérifiez la connexion"), "{e}");
}

#[test]
fn present_means_full_size() {
    let tmp = tempfile::tempdir().unwrap();
    let m = ModelFile { name: "m.bin".into(), url: "".into(), size: 4, sha256: "".into() };
    assert!(!present(&m, tmp.path()));
    std::fs::write(tmp.path().join("m.bin"), b"abc").unwrap();
    assert!(!present(&m, tmp.path()));
    std::fs::write(tmp.path().join("m.bin"), b"abcd").unwrap();
    assert!(present(&m, tmp.path()));
}

#[test]
fn the_real_models_are_described() {
    for m in [transcribe::models::WHISPER, transcribe::models::VAD] {
        assert!(m.url.starts_with("https://huggingface.co/") && m.url.ends_with(&*m.name));
        assert_eq!(m.sha256.len(), 64);
        assert!(m.size > 0);
    }
}

#[test]
fn a_short_file_without_length_is_not_taken_as_complete() {
    let body = data(1 << 20);
    let srv = serve(body.clone(), Mode::ShortNoLength);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("m.bin");
    let e = get(&srv.url, &body, &dest, &AtomicBool::new(false)).unwrap_err();
    assert!(e.to_string().contains("il reprendra"), "{e}");
    assert!(!dest.exists());
    assert_eq!(std::fs::metadata(tmp.path().join("m.bin.part")).unwrap().len(), body.len() as u64 / 2);
}

/// The real file from Hugging Face (network): `cargo test -p transcribe -- --ignored`.
#[test]
#[ignore]
fn the_real_vad_model_downloads_and_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut last = (0, 0);
    let p = transcribe::models::ensure(&transcribe::models::VAD, tmp.path(), &AtomicBool::new(false), &mut |d, t| {
        last = (d, t)
    })
    .unwrap();
    assert_eq!(last, (transcribe::models::VAD.size, transcribe::models::VAD.size));
    assert!(present(&transcribe::models::VAD, tmp.path()));
    assert_eq!(p, tmp.path().join(&*transcribe::models::VAD.name));
}

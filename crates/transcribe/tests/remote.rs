//! The transcription helper: the real client against the real server,
//! joined by pipes, with a fake model (no library, no process).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{bail, Result};
use transcribe::remote::{serve, Loaded, RemoteAsr};
use transcribe::{Asr, Options, Piece};

type Heard = Arc<Mutex<Vec<(Vec<f32>, Option<String>)>>>;

struct Fake(Heard);

impl Asr for Fake {
    fn name(&self) -> String {
        "cohere (GPU)".into()
    }
    fn transcribe(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<Piece>> {
        self.0.lock().unwrap().push((pcm.to_vec(), o.language.clone()));
        match pcm.len() {
            0 => Ok(vec![]),
            1 => bail!("plus de mémoire GPU"),
            2 => panic!("the library stops the program"),
            n => Ok(vec![
                Piece { start: 0.125, end: 1.5, text: "« Ça va ? »\n\"ok\"\\".into() },
                Piece { start: 1.5, end: n as f64 / 16e3, text: "Oui.".into() },
            ]),
        }
    }
}

struct Pair {
    asr: RemoteAsr,
    server: JoinHandle<Result<()>>,
    heard: Heard,
    warnings: Vec<String>,
}

fn pair(model: &str, gpu: bool) -> Result<Pair> {
    let (from_client, to_server) = std::io::pipe()?;
    let (from_server, to_client) = std::io::pipe()?;
    let heard = Heard::default();
    let h = heard.clone();
    let server = std::thread::spawn(move || {
        serve(from_client, to_client, &mut |m: &Path| {
            if m.ends_with("absent.gguf") {
                bail!("Modèle introuvable");
            }
            let warn = (!gpu).then(|| "no card".to_string());
            Ok(Loaded { asr: Box::new(Fake(h.clone())), gpu, languages: vec!["fr".into(), "en".into()], warn })
        })
    });
    let mut warnings = vec![];
    let asr =
        RemoteAsr::connect(Box::new(to_server), Box::new(from_server), Path::new(model), &mut |w| warnings.push(w))?;
    Ok(Pair { asr, server, heard, warnings })
}

fn lang(l: Option<&str>) -> Options {
    Options { language: l.map(String::from), ..Options::default() }
}

#[test]
fn the_sound_goes_and_the_text_comes_back_exactly() {
    let mut p = pair("models/é/cohere.gguf", true).unwrap();
    assert_eq!((p.asr.name().as_str(), p.asr.gpu, p.warnings.len()), ("cohere (GPU)", true, 0));
    // bytes that look like the end of a line, and the edges
    let mut pcm: Vec<f32> = (0..32_000).map(|i| (i as f32 * 0.01).sin()).collect();
    pcm[7] = f32::from_le_bytes([b'\n', b'\r', b'\n', 0]);
    pcm[8] = f32::MIN_POSITIVE;
    let got = p.asr.transcribe(&pcm, &lang(Some("fr"))).unwrap();
    assert_eq!(got[0], Piece { start: 0.125, end: 1.5, text: "« Ça va ? »\n\"ok\"\\".into() });
    assert_eq!((got.len(), got[1].end), (2, 2.0));
    assert_eq!(p.asr.transcribe(&[], &lang(None)).unwrap(), []);
    assert_eq!(*p.heard.lock().unwrap(), [(pcm, Some("fr".to_string())), (vec![], None)]);
    drop(p.asr); // the end of the pipe
    p.server.join().unwrap().unwrap();
}

#[test]
fn an_error_is_told_and_the_next_one_still_works() {
    let mut p = pair("cohere.gguf", true).unwrap();
    let e = p.asr.transcribe(&[0.5], &lang(None)).unwrap_err();
    assert_eq!(e.to_string(), "plus de mémoire GPU");
    assert_eq!(p.asr.transcribe(&[0.1; 16_000], &lang(None)).unwrap().len(), 2);
    // a language it does not know is said before anything is sent
    let e = p.asr.transcribe(&[0.1; 16_000], &lang(Some("fa"))).unwrap_err().to_string();
    assert!(e.contains("langue parlée") && e.contains("fa"), "{e}");
    assert_eq!(p.heard.lock().unwrap().len(), 2);
}

#[test]
fn a_dead_helper_is_an_error_not_a_wait() {
    let mut p = pair("cohere.gguf", true).unwrap();
    for _ in 0..2 {
        let e = p.asr.transcribe(&[0.1, 0.2], &lang(None)).unwrap_err().to_string();
        assert!(e.contains("s'est arrêté"), "{e}");
    }
    assert!(p.server.join().is_err());
}

#[test]
fn a_model_that_does_not_load_and_one_on_the_processor() {
    assert_eq!(pair("absent.gguf", true).err().unwrap().to_string(), "Modèle introuvable");
    let p = pair("cohere.gguf", false).unwrap();
    assert!(!p.asr.gpu);
    assert!(p.warnings.len() == 1 && p.warnings[0].contains("no card"), "{:?}", p.warnings);
    let e = RemoteAsr::spawn(Path::new("nowhere/meetingai-asr"), Path::new("m"), &mut |_| {}).err().unwrap();
    assert!(e.to_string().contains("introuvable"), "{e}");
}

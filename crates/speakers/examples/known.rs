//! Voices known from one recording to the next: every voice of the first
//! file is learned, then looked for in the others.
//!
//! ```text
//! known <folder of the two models> <audio> <audio>...
//! ```

use std::path::Path;

use transcribe::voices::{people, threads, Book, Known, Work};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let models = speakers::Models::in_dir(Path::new(&a[0])).expect("the two models");
    let w = Work { voices: &models, known: &Known::new(), threads: threads(), book: None };
    let mut book = Book::default();
    for (i, f) in a[1..].iter().enumerate() {
        let pcm = audio::decode_16k_mono(Path::new(f))?;
        let voices = people(&w, &[&pcm], &|| false)?.remove(0).voices;
        println!("{f}");
        if i == 0 {
            for (n, v) in voices.iter().enumerate() {
                println!("  voice {n}: {:.0} s, learned", v.seconds);
                book.learn(&format!("voice {n}"), false, f, v);
            }
            continue;
        }
        let names = book.recognise(&[&voices], "me").remove(0);
        for (v, n) in voices.iter().zip(names) {
            println!("  {:.0} s: {}", v.seconds, n.as_deref().unwrap_or("not known"));
        }
    }
    Ok(())
}

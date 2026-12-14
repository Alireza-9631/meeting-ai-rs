//! Writes a 3 s 440 Hz tone with OpusWriter (interop check with other decoders).
fn main() -> anyhow::Result<()> {
    let p = std::env::args().nth(1).expect("out.opus");
    let mut w = audio::OpusWriter::create(std::path::Path::new(&p), 20_000)?;
    let x: Vec<f32> =
        (0..48_000).map(|i| 0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin()).collect();
    w.write(&x)?;
    w.finish()
}

//! Prints, per second, the loudness of a decoded file (debug helper).
fn main() -> anyhow::Result<()> {
    let p = std::env::args().nth(1).expect("file");
    let x = audio::decode_16k_mono(std::path::Path::new(&p))?;
    println!("{} samples = {:.2}s", x.len(), x.len() as f32 / 16000.0);
    let s: String = x
        .chunks(16000)
        .map(|c| {
            let rms = (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt();
            if rms > 0.02 {
                '#'
            } else if rms > 0.002 {
                '.'
            } else {
                ' '
            }
        })
        .collect();
    println!("|{s}|");
    Ok(())
}

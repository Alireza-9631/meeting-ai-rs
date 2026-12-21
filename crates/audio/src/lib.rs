//! Decoding of meeting audio for Whisper: any file the app records or imports,
//! returned as 16 kHz mono f32 samples.
//!
//! Opus (what the Python app records) goes through libopus, which decodes
//! straight to 16 kHz. Everything else goes through symphonia, then is mixed
//! to mono and resampled.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{bail, Context, Result};

mod echo;
mod writer;
pub use echo::{remove_echo, EchoReport};
pub use writer::OpusWriter;

pub const WHISPER_RATE: u32 = 16_000;

/// Decodes `path` to 16 kHz mono samples in [-1, 1].
pub fn decode_16k_mono(path: &Path) -> Result<Vec<f32>> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let samples = if ext == "opus" || (ext == "ogg" && is_ogg_opus(path)?) {
        decode_ogg_opus(path)?
    } else {
        let (pcm, rate) = decode_symphonia(path)?;
        resample(&pcm, rate, WHISPER_RATE)?
    };
    if samples.is_empty() {
        bail!("no audio in {}", path.display());
    }
    Ok(samples)
}

/// True if at least some audio can be decoded (cheap: stops at the first samples).
pub fn readable(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let got = if ext == "opus" || (ext == "ogg" && is_ogg_opus(path).unwrap_or(false)) {
        decode_ogg_opus_limit(path, 1).map(|v| v.len())
    } else {
        decode_symphonia_limit(path, 1).map(|(v, _)| v.len())
    };
    got.is_ok_and(|n| n > 0)
}

/// True when the first Ogg packet is an Opus header.
fn is_ogg_opus(path: &Path) -> Result<bool> {
    let mut r = ogg::PacketReader::new(BufReader::new(File::open(path)?));
    Ok(match r.read_packet()? {
        Some(p) => p.data.starts_with(b"OpusHead"),
        None => false,
    })
}

fn decode_ogg_opus(path: &Path) -> Result<Vec<f32>> {
    decode_ogg_opus_limit(path, usize::MAX)
}

/// Stops once more than `limit` samples (after pre-skip) are decoded.
fn decode_ogg_opus_limit(path: &Path, limit: usize) -> Result<Vec<f32>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut reader = ogg::PacketReader::new(BufReader::new(file));
    let head = reader.read_packet()?.context("empty ogg file")?;
    if !head.data.starts_with(b"OpusHead") || head.data.len() < 19 {
        bail!("not an Opus stream");
    }
    let channels = head.data[9];
    // pre-skip is counted at 48 kHz; we decode at 16 kHz
    let pre_skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize / 3;
    let ch = match channels {
        1 => opus::Channels::Mono,
        2 => opus::Channels::Stereo,
        n => bail!("{n}-channel Opus is not supported"),
    };
    let n = channels as usize;
    let mut dec = opus::Decoder::new(WHISPER_RATE, ch)?;
    let mut out = Vec::new();
    // 120 ms at 16 kHz is the largest Opus frame
    let mut buf = vec![0f32; 1920 * n];
    let mut packet_no = 0usize;
    // A recording cut by a crash ends with a torn page: keep what was read.
    while let Ok(Some(p)) = reader.read_packet() {
        packet_no += 1;
        if packet_no == 1 && p.data.starts_with(b"OpusTags") {
            continue;
        }
        let got = match dec.decode_float(&p.data, &mut buf, false) {
            Ok(k) => k,
            Err(_) => continue, // one damaged packet is not the whole meeting
        };
        for frame in buf[..got * n].chunks_exact(n) {
            out.push(frame.iter().sum::<f32>() / n as f32);
        }
        if out.len() >= pre_skip.saturating_add(limit) {
            break;
        }
    }
    Ok(out.split_off(pre_skip.min(out.len())))
}

fn decode_symphonia(path: &Path) -> Result<(Vec<f32>, u32)> {
    decode_symphonia_limit(path, usize::MAX)
}

fn decode_symphonia_limit(path: &Path, limit: usize) -> Result<(Vec<f32>, u32)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .context("unsupported audio format")?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).context("no audio track")?;
    let id = track.id;
    let rate = track.codec_params.sample_rate.context("unknown sample rate")?;
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .context("unsupported codec")?;
    let mut out = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(_)) => break, // end of file (or torn end)
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match dec.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let spec = *decoded.spec();
        let n = spec.channels.count();
        let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        sb.copy_interleaved_ref(decoded);
        for frame in sb.samples().chunks_exact(n) {
            out.push(frame.iter().sum::<f32>() / n as f32);
        }
        if out.len() >= limit {
            break;
        }
    }
    Ok((out, rate))
}

/// High-quality resampling (sinc). Identity when the rates match.
pub fn resample(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    use rubato::{Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction};
    if from == to || input.is_empty() {
        return Ok(input.to_vec());
    }
    let chunk = 4096;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let mut rs = SincFixedIn::<f32>::new(to as f64 / from as f64, 1.0, params, chunk, 1)?;
    let expected = (input.len() as u64 * to as u64 / from as u64) as usize;
    let mut out = Vec::with_capacity(expected + chunk);
    let mut pos = 0;
    while pos + chunk <= input.len() {
        out.extend_from_slice(&rs.process(&[&input[pos..pos + chunk]], None)?[0]);
        pos += chunk;
    }
    // rubato refuses an empty last piece ("Insufficient buffer size 0"): it
    // happens when the length is a whole number of chunks
    if pos < input.len() {
        out.extend_from_slice(&rs.process_partial(Some(&[&input[pos..]]), None)?[0]);
    }
    // flush the filter's delay
    out.extend_from_slice(&rs.process_partial::<&[f32]>(None, None)?[0]);
    let delay = rs.output_delay();
    let end = (delay + expected).min(out.len());
    Ok(out[delay.min(end)..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f32, hz: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn resample_keeps_length_and_pitch() {
        let x = tone(48_000, 2.0, 440.0);
        let y = resample(&x, 48_000, 16_000).unwrap();
        assert_eq!(y.len(), 32_000);
        // zero crossings of a 440 Hz tone over 2 s: ~1760
        let zc = y.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        assert!((1740..=1780).contains(&zc), "{zc}");
    }

    #[test]
    fn resample_any_length_even_whole_chunks() {
        // a length that is an exact multiple of the 4096-sample chunk left an
        // empty last piece, which rubato refuses (seen on a real WAV meeting)
        for n in [1, 4095, 4096, 4097, 8192, 4096 * 10, 4096 * 10 + 1] {
            let x: Vec<f32> = tone(48_000, 1.0, 440.0).into_iter().cycle().take(n).collect();
            let y = resample(&x, 48_000, 16_000).unwrap_or_else(|e| panic!("{n} samples: {e}"));
            assert_eq!(y.len(), n / 3, "{n} samples");
        }
    }

    #[test]
    fn opus_round_trip_keeps_length_and_pitch() {
        let dir = std::env::temp_dir().join(format!("mai-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t_speaker.opus");
        let x = tone(16_000, 3.0, 440.0);
        let mut w = OpusWriter::create(&p, 24_000).unwrap();
        for chunk in x.chunks(777) {
            w.write(chunk).unwrap(); // uneven chunks, like a sound card
        }
        w.finish().unwrap();
        let y = decode_16k_mono(&p).unwrap();
        assert!((y.len() as i64 - 48_000).abs() <= 320, "{}", y.len());
        let zc = y.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        assert!((2600..=2680).contains(&zc), "{zc}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn crash_mid_recording_keeps_what_was_written() {
        let dir = std::env::temp_dir().join(format!("mai-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t_mic.opus");
        let mut w = OpusWriter::create(&p, 24_000).unwrap();
        w.write(&tone(16_000, 5.3, 300.0)).unwrap();
        // no finish(): the process "dies" here; then the tail is torn too
        std::mem::forget(w);
        let len = std::fs::metadata(&p).unwrap().len();
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(len - 7).unwrap();
        let y = decode_16k_mono(&p).unwrap();
        let secs = y.len() as f64 / 16_000.0;
        assert!((3.9..=5.3).contains(&secs), "{secs}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn readable_says_yes_only_to_audio() {
        let dir = std::env::temp_dir().join(format!("mai-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.opus");
        let mut w = OpusWriter::create(&p, 24_000).unwrap();
        w.write(&tone(16_000, 1.0, 300.0)).unwrap();
        w.finish().unwrap();
        assert!(readable(&p));
        for (name, bytes) in [("b.flac", &b"S"[..]), ("c.opus", b"OggS garbage"), ("d.wav", b"")] {
            std::fs::write(dir.join(name), bytes.repeat(600)).unwrap();
            assert!(!readable(&dir.join(name)), "{name}");
        }
        assert!(!readable(&dir.join("missing.mp3")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn identity_when_rates_match() {
        let x = tone(16_000, 0.1, 300.0);
        assert_eq!(resample(&x, 16_000, 16_000).unwrap(), x);
    }
}

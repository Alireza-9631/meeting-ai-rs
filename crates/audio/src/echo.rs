//! Echo cancellation for meetings held on speakers: the mic also hears what
//! the speakers play, so the others' words would come out twice (once on
//! each track). The PC-sound track is the reference: WebRTC's AEC3 (the
//! pure-Rust port `sonora`) removes its echo from the mic track, frame by
//! frame, after the recording. With a headset there is no echo and the mic
//! track comes out almost unchanged.

use sonora::config::{EchoCanceller, TransparentModeType};
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::WHISPER_RATE;

/// 10 ms at 16 kHz: AEC3 works on 10 ms frames.
const FRAME: usize = (WHISPER_RATE / 100) as usize;
/// AEC3 learns the room (or that there is no echo, with a headset) in the
/// first seconds and lowers the mic meanwhile. The whole recording is
/// there, so it learns on this much first, then the track is processed from
/// the start.
const WARM_UP: usize = 10 * WHISPER_RATE as usize;

/// How much was removed, for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EchoReport {
    /// Mic level before and after, in dB (RMS, full scale = 0 dB).
    pub before_db: f32,
    pub after_db: f32,
    /// Seconds of the mic track made clearly quieter: heard as echo. Near 0
    /// with a headset.
    pub echo_s: f32,
}

/// The mic track with the echo of `pc` removed (both 16 kHz mono, starting
/// together). None if `stop` said so (checked every second of audio).
pub fn remove_echo(mic: &[f32], pc: &[f32], stop: &dyn Fn() -> bool) -> Option<(Vec<f32>, EchoReport)> {
    // HMM: with a headset, transparent after about 2 s (Legacy: about 8 s)
    let ec = EchoCanceller { transparent_mode: TransparentModeType::Hmm, ..Default::default() };
    let config = Config { echo_canceller: Some(ec), ..Default::default() };
    let stream = StreamConfig::new(WHISPER_RATE, 1);
    let mut apm = AudioProcessing::builder().config(config).capture_config(stream).render_config(stream).build();
    let warm = WARM_UP.min(mic.len());
    pass(&mut apm, &mic[..warm], pc, stop)?;
    let out = pass(&mut apm, mic, pc, stop)?;
    let report = EchoReport { before_db: db(mic), after_db: db(&out), echo_s: echo_seconds(mic, &out) };
    Some((out, report))
}

/// One pass over `mic`, frame by frame, with `pc` as the reference.
fn pass(apm: &mut AudioProcessing, mic: &[f32], pc: &[f32], stop: &dyn Fn() -> bool) -> Option<Vec<f32>> {
    let mut out = Vec::with_capacity(mic.len());
    let (mut far, mut near, mut clean, mut scratch) = ([0f32; FRAME], [0f32; FRAME], [0f32; FRAME], [0f32; FRAME]);
    for (k, chunk) in mic.chunks(FRAME).enumerate() {
        if k % 100 == 0 && stop() {
            return None;
        }
        let at = k * FRAME;
        // the last frame, and a PC track shorter than the mic, end in silence
        far.fill(0.0);
        if at < pc.len() {
            let n = FRAME.min(pc.len() - at);
            far[..n].copy_from_slice(&pc[at..at + n]);
        }
        near.fill(0.0);
        near[..chunk.len()].copy_from_slice(chunk);
        // a frame AEC3 refuses (never with this fixed setup) is kept as is
        if apm.process_render_f32(&[&far], &mut [&mut scratch]).is_err()
            || apm.process_capture_f32(&[&near], &mut [&mut clean]).is_err()
        {
            clean = near;
        }
        out.extend_from_slice(&clean[..chunk.len()]);
    }
    Some(out)
}

fn db(x: &[f32]) -> f32 {
    let ms = x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32;
    10.0 * ms.max(1e-12).log10()
}

/// Tenths of a second one can hear in `mic`, and at least 6 dB lower in `out`.
fn echo_seconds(mic: &[f32], out: &[f32]) -> f32 {
    let n = FRAME * 10;
    let heard = |(a, b): &(&[f32], &[f32])| {
        let a = db(a);
        a > -55.0 && db(b) < a - 6.0
    };
    mic.chunks(n).zip(out.chunks(n)).filter(heard).count() as f32 / 10.0
}

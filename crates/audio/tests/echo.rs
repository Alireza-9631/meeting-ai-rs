//! Echo cancellation on made-up meetings: the others' voice (noise bursts
//! on the PC track) comes back into the mic 100 ms later, through a small
//! "room"; your voice is another noise, at other times or at the same time.

use audio::remove_echo;

const SR: usize = 16_000;

/// Pseudo-random noise in [-0.5, 0.5).
fn noise(seed: u64, n: usize) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        })
        .collect()
}

/// Speech-like: on for 1 s, off for 0.5 s.
fn bursts(seed: u64, seconds: usize, gain: f32) -> Vec<f32> {
    noise(seed, seconds * SR)
        .into_iter()
        .enumerate()
        .map(|(i, v)| if (i / 8000) % 3 != 2 { v * gain } else { 0.0 })
        .collect()
}

/// What the mic hears of `pc`: 100 ms later, two reflections.
fn echo_of(pc: &[f32]) -> Vec<f32> {
    let d = SR / 10;
    (0..pc.len())
        .map(|i| {
            let a = if i >= d { 0.3 * pc[i - d] } else { 0.0 };
            let b = if i >= d + 40 { 0.12 * pc[i - d - 40] } else { 0.0 };
            a + b
        })
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn db(a: f32, b: f32) -> f32 {
    20.0 * (a.max(1e-9) / b.max(1e-9)).log10()
}

fn secs(x: &[f32], a: usize, b: usize) -> &[f32] {
    &x[a * SR..b * SR]
}

fn never() -> bool {
    false
}

#[test]
fn the_others_echo_is_removed_from_the_mic() {
    let pc = bursts(1, 20, 1.0);
    let mic = echo_of(&pc);
    let (out, report) = remove_echo(&mic, &pc, &never).unwrap();
    assert_eq!(out.len(), mic.len());
    // after the first seconds (the filter learns the room), at least 30 dB less
    for (a, b) in [(3, 8), (8, 14), (14, 20)] {
        let gain = db(rms(secs(&out, a, b)), rms(secs(&mic, a, b)));
        assert!(gain < -30.0, "{a}-{b} s: {gain:.1} dB");
    }
    assert!(report.after_db < report.before_db - 20.0, "{report:?}");
}

#[test]
fn your_voice_stays_when_alone_and_over_the_others() {
    let pc = bursts(1, 24, 1.0);
    // you speak from 10 to 14 s (over the others) and 20 to 24 s (the PC is silent)
    let mut pc = pc;
    pc[20 * SR..].fill(0.0);
    let voice: Vec<f32> = noise(7, 24 * SR)
        .into_iter()
        .enumerate()
        .map(|(i, v)| if (10 * SR..14 * SR).contains(&i) || i >= 20 * SR { v * 0.4 } else { 0.0 })
        .collect();
    let mic: Vec<f32> = echo_of(&pc).iter().zip(&voice).map(|(e, v)| e + v).collect();
    let (out, _) = remove_echo(&mic, &pc, &never).unwrap();
    // alone: the voice comes through whole
    let alone = db(rms(secs(&out, 20, 24)), rms(secs(&voice, 20, 24)));
    assert!(alone.abs() < 1.5, "alone: {alone:.1} dB");
    // over the others: most of it stays (AEC3 lowers it a little)
    let both = db(rms(secs(&out, 10, 14)), rms(secs(&voice, 10, 14)));
    assert!(both > -6.0, "double talk: {both:.1} dB");
    // (AEC3's filters shift the phase, so the samples are compared by level
    // only; the echo-only test shows the echo part is gone)
    // the echo after it is still removed
    let after = db(rms(secs(&out, 15, 19)), rms(secs(&mic, 15, 19)));
    assert!(after < -20.0, "after double talk: {after:.1} dB");
}

#[test]
fn with_a_headset_the_mic_is_unchanged() {
    // the PC plays, the mic hears only you
    let pc = bursts(1, 16, 1.0);
    let voice = bursts(9, 16, 0.3);
    let (out, report) = remove_echo(&voice, &pc, &never).unwrap();
    for (a, b) in [(0, 2), (2, 8), (8, 16)] {
        let gain = db(rms(secs(&out, a, b)), rms(secs(&voice, a, b)));
        assert!(gain.abs() < 1.5, "{a}-{b} s: {gain:.1} dB");
    }
    assert!((report.after_db - report.before_db).abs() < 1.5, "{report:?}");
}

#[test]
fn odd_lengths_and_a_shorter_pc_track() {
    let pc = bursts(1, 3, 1.0);
    let mut mic = echo_of(&pc);
    mic.extend(vec![0.1; 1234]);
    let (out, _) = remove_echo(&mic, &pc[..pc.len() - 999], &never).unwrap();
    assert_eq!(out.len(), mic.len());
    let (out, _) = remove_echo(&[], &pc, &never).unwrap();
    assert!(out.is_empty());
    let (out, _) = remove_echo(&mic[..100], &[], &never).unwrap();
    assert_eq!(out.len(), 100);
}

#[test]
fn it_can_be_stopped() {
    let pc = bursts(1, 10, 1.0);
    let mic = echo_of(&pc);
    let calls = std::cell::Cell::new(0);
    let stop = || {
        calls.set(calls.get() + 1);
        calls.get() > 3
    };
    assert!(remove_echo(&mic, &pc, &stop).is_none());
    assert_eq!(calls.get(), 4, "checked once a second");
}

#[test]
fn a_short_meeting_with_a_headset_is_unchanged_from_the_start() {
    let pc = bursts(1, 6, 1.0);
    let voice = bursts(9, 6, 0.3);
    let (out, _) = remove_echo(&voice, &pc, &never).unwrap();
    for (a, b) in [(0, 2), (2, 4), (4, 6)] {
        let gain = db(rms(secs(&out, a, b)), rms(secs(&voice, a, b)));
        assert!(gain.abs() < 1.5, "{a}-{b} s: {gain:.1} dB");
    }
}

#[test]
fn after_the_pc_track_ends_the_mic_is_unchanged() {
    // the PC track stops at 4 s (shorter file); you speak from 6 s
    let pc = bursts(1, 4, 1.0);
    let voice: Vec<f32> =
        noise(7, 12 * SR).into_iter().enumerate().map(|(i, v)| if i >= 6 * SR { v * 0.3 } else { 0.0 }).collect();
    let mut mic = echo_of(&pc);
    mic.resize(12 * SR, 0.0);
    let mic: Vec<f32> = mic.iter().zip(&voice).map(|(e, v)| e + v).collect();
    let (out, _) = remove_echo(&mic, &pc[..4 * SR - 77], &never).unwrap();
    let gain = db(rms(secs(&out, 6, 12)), rms(secs(&voice, 6, 12)));
    assert!(gain.abs() < 1.5, "{gain:.1} dB");
}

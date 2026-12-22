//! Ogg/Opus writer for meeting tracks (16 kHz mono, like the Python app).
//!
//! A page is closed about every second and the file flushed, so a crash or a
//! power cut loses at most about a second: `decode_16k_mono` reads a file
//! whose last page is torn.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result};

const RATE: u32 = 16_000;
const FRAME: usize = 320; // 20 ms at 16 kHz
/// Ogg granule positions for Opus always count 48 kHz samples.
const GRANULE_PER_FRAME: u64 = 960;
const FRAMES_PER_PAGE: u64 = 50; // ~1 s

pub struct OpusWriter {
    ogg: ogg::PacketWriter<'static, BufWriter<File>>,
    enc: opus::Encoder,
    serial: u32,
    pending: Vec<f32>,
    granule: u64,
    frames: u64,
    samples_in: u64,
    sync: bool,
}

impl OpusWriter {
    /// Creates `path`; `bitrate` in bits/s (the app's "ultra-light" preset: 20 000).
    pub fn create(path: &Path, bitrate: i32) -> Result<Self> {
        let file = File::create(path).with_context(|| format!("create {}", path.display()))?;
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)?;
        enc.set_bitrate(opus::Bitrate::Bits(bitrate))?;
        let lookahead = enc.get_lookahead()? as u16 * 3; // counted at 48 kHz
        let serial = std::process::id() ^ (path.as_os_str().len() as u32).rotate_left(16);
        let mut ogg = ogg::PacketWriter::new(BufWriter::new(file));

        let mut head = Vec::with_capacity(19);
        head.extend_from_slice(b"OpusHead");
        head.push(1); // version
        head.push(1); // channels
        head.extend_from_slice(&lookahead.to_le_bytes()); // pre-skip
        head.extend_from_slice(&RATE.to_le_bytes()); // original input rate
        head.extend_from_slice(&0i16.to_le_bytes()); // output gain
        head.push(0); // channel mapping family
        ogg.write_packet(head, serial, ogg::PacketWriteEndInfo::EndPage, 0)?;

        let vendor = b"meeting-ai";
        let mut tags = Vec::new();
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        tags.extend_from_slice(vendor);
        tags.extend_from_slice(&0u32.to_le_bytes()); // no comments
        ogg.write_packet(tags, serial, ogg::PacketWriteEndInfo::EndPage, 0)?;

        let mut w = Self { ogg, enc, serial, pending: Vec::new(), granule: 0, frames: 0, samples_in: 0, sync: true };
        w.flush_file()?;
        Ok(w)
    }

    /// For a file that can be made again: not forced to the disk every second
    /// (an hour of audio would wait 20 s for it).
    pub fn unsynced(mut self) -> Self {
        self.sync = false;
        self
    }

    /// Appends 16 kHz mono samples.
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        self.samples_in += samples.len() as u64;
        self.pending.extend_from_slice(samples);
        let mut used = 0;
        while self.pending.len() - used >= FRAME {
            let frame = &self.pending[used..used + FRAME];
            let packet = self.enc.encode_vec_float(frame, 4000)?;
            used += FRAME;
            self.granule += GRANULE_PER_FRAME;
            self.frames += 1;
            let end_page = self.frames.is_multiple_of(FRAMES_PER_PAGE);
            let info = if end_page { ogg::PacketWriteEndInfo::EndPage } else { ogg::PacketWriteEndInfo::NormalPacket };
            self.ogg.write_packet(packet, self.serial, info, self.granule)?;
            if end_page {
                self.flush_file()?;
            }
        }
        self.pending.drain(..used);
        Ok(())
    }

    /// Seconds of audio received so far.
    pub fn seconds(&self) -> f64 {
        self.samples_in as f64 / RATE as f64
    }

    /// Pads the last frame with silence, ends the stream and syncs the file.
    pub fn finish(mut self) -> Result<()> {
        let rest = self.pending.len() as u64;
        let mut frame = std::mem::take(&mut self.pending);
        frame.resize(FRAME, 0.0);
        let packet = self.enc.encode_vec_float(&frame, 4000)?;
        // The final granule says where the real audio ends: players drop the
        // padding after it.
        self.granule += rest * 3;
        self.ogg.write_packet(packet, self.serial, ogg::PacketWriteEndInfo::EndStream, self.granule)?;
        let mut inner = self.ogg.into_inner();
        inner.flush()?;
        inner.get_ref().sync_all()?;
        Ok(())
    }

    fn flush_file(&mut self) -> Result<()> {
        let inner = self.ogg.inner_mut();
        inner.flush()?;
        if self.sync {
            inner.get_ref().sync_data()?;
        }
        Ok(())
    }
}

//! Windows sound devices (WASAPI, shared mode). Windows converts every
//! device to 16 kHz mono float for us (`autoconvert`).
//!
//! "Autres" opens an OUTPUT device for capture: that is loopback, what the
//! PC plays. It sends nothing while the PC is silent; the recorder pads.

use std::collections::VecDeque;

use anyhow::{anyhow, bail, Result};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

use crate::device::{Device, Stream};
use crate::RATE;

/// COM for the calling thread (each track thread calls it).
pub fn com_init() -> bool {
    wasapi::initialize_mta().is_ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub default: bool,
    /// The device's own channel count (the Python labels show it for mics).
    pub channels: u16,
}

/// Outputs (for "Autres") and microphones (for "Moi").
pub fn list() -> Result<(Vec<Endpoint>, Vec<Endpoint>)> {
    com_init();
    let en = DeviceEnumerator::new()?;
    let mut out = Vec::new();
    for dir in [Direction::Render, Direction::Capture] {
        let default = en.get_default_device(dir).ok().and_then(|d| d.get_id().ok());
        let mut v = Vec::new();
        for d in &en.get_device_collection(dir)? {
            let d = d?;
            let id = d.get_id()?;
            let channels = d.get_iaudioclient().and_then(|c| c.get_mixformat()).map(|f| f.get_nchannels()).unwrap_or(2);
            v.push(Endpoint {
                channels,
                default: Some(&id) == default.as_ref(),
                name: d.get_friendlyname().unwrap_or_default(),
                id,
            });
        }
        out.push(v);
    }
    let mics = out.pop().unwrap_or_default();
    Ok((out.pop().unwrap_or_default(), mics))
}

/// A device chosen by id (stable), else by name, else the default one.
pub struct Wasapi {
    output: bool,
    id: Option<String>,
    name: String,
}

impl Wasapi {
    /// Loopback of an output: "Autres".
    pub fn output(id: Option<String>, name: &str) -> Self {
        Self { output: true, id, name: name.into() }
    }
    /// A microphone: "Moi".
    pub fn mic(id: Option<String>, name: &str) -> Self {
        Self { output: false, id, name: name.into() }
    }

    fn find(&self) -> Result<wasapi::Device> {
        let dir = if self.output { Direction::Render } else { Direction::Capture };
        let en = DeviceEnumerator::new()?;
        let all: Vec<_> = en.get_device_collection(dir)?.into_iter().filter_map(|d| d.ok()).collect();
        if let Some(id) = &self.id {
            if let Some(d) = all.iter().position(|d| d.get_id().ok().as_ref() == Some(id)) {
                return Ok(all.into_iter().nth(d).unwrap());
            }
        }
        if !self.name.is_empty() {
            let want = self.name.to_lowercase();
            if let Some(d) = all.iter().position(|d| d.get_friendlyname().unwrap_or_default().to_lowercase() == want) {
                return Ok(all.into_iter().nth(d).unwrap());
            }
            // the chosen device is gone: do not record from another one
            bail!("périphérique absent : {}", self.name);
        }
        Ok(en.get_default_device(dir)?)
    }
}

impl Device for Wasapi {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn open(&mut self) -> Result<Box<dyn Stream>> {
        let device = self.find()?;
        let mut client = device.get_iaudioclient()?;
        let fmt = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 1, None);
        let (_, min_period) = client.get_device_period()?;
        let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: min_period.max(200_000) * 5 };
        // a Render device opened for Capture = loopback of what it plays
        client.initialize_client(&fmt, Direction::Capture, mode, None).map_err(|e| anyhow!("{e}"))?;
        let cap = client.get_audiocaptureclient()?;
        client.start_stream()?;
        Ok(Box::new(WasapiStream { _client: client, cap, q: VecDeque::new() }))
    }
}

struct WasapiStream {
    _client: wasapi::AudioClient,
    cap: wasapi::AudioCaptureClient,
    q: VecDeque<u8>,
}

impl Stream for WasapiStream {
    fn read(&mut self, out: &mut Vec<f32>) -> Result<()> {
        // one call reads one packet: drain all of them
        while self.cap.get_next_packet_size()?.unwrap_or(0) > 0 {
            self.cap.read_from_device_to_deque(&mut self.q)?;
        }
        let n = self.q.len() / 4;
        out.extend(
            self.q.drain(..n * 4).collect::<Vec<u8>>().as_chunks::<4>().0.iter().map(|&c| f32::from_le_bytes(c)),
        );
        Ok(())
    }
}

//! Windows sound devices (WASAPI, shared mode). Windows converts every
//! device to 16 kHz mono float for us (`autoconvert`).
//!
//! "Autres" opens an OUTPUT device for capture: that is loopback, what the
//! PC plays. It sends nothing while the PC is silent; the recorder pads.

use meetingai_core::t;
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
            bail!(t!("périphérique absent : {}", "device missing: {}", self.name));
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

/// The programs recording from a microphone now (file names). A web view is
/// named after the program it belongs to.
pub fn mic_users() -> Result<Vec<String>> {
    let en = DeviceEnumerator::new()?;
    let mut pids = Vec::new();
    for d in &en.get_device_collection(Direction::Capture)? {
        // a device unplugged meanwhile hides nothing of the others
        let Ok(sessions) = d.and_then(|d| d.get_iaudiosessionmanager()).and_then(|m| m.get_audiosessionenumerator())
        else {
            continue;
        };
        for i in 0..sessions.get_count().unwrap_or(0) {
            let Ok(s) = sessions.get_session(i) else { continue };
            if let (Ok(wasapi::SessionState::Active), Ok(pid)) = (s.get_state(), s.get_process_id()) {
                pids.push(pid);
            }
        }
    }
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let all = processes();
    let mut names: Vec<String> = pids.into_iter().filter_map(|p| owner(&all, p)).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// Every process: its number, its parent's, its file name.
type Processes = std::collections::HashMap<u32, (u32, String)>;

fn owner(all: &Processes, mut pid: u32) -> Option<String> {
    let mut found = None;
    // a web view inside a web view...: a few steps are enough
    for _ in 0..8 {
        let Some((parent, name)) = all.get(&pid) else { break };
        found = Some(name.clone());
        if !name.eq_ignore_ascii_case("msedgewebview2.exe") {
            break;
        }
        pid = *parent;
    }
    found
}

fn processes() -> Processes {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let mut all = Processes::new();
    // SAFETY: the snapshot is checked, read with a structure of the right
    // size, and closed once.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return all;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            all.insert(e.th32ProcessID, (e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..end])));
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_view_is_named_after_its_program() {
        let p = |parent, name: &str| (parent, name.to_string());
        let all = Processes::from([
            (1, p(0, "ms-teams.exe")),
            (2, p(1, "msedgewebview2.exe")),
            (3, p(2, "msedgewebview2.exe")),
            (4, p(4, "msedgewebview2.exe")),
            (5, p(1, "zoom.exe")),
        ]);
        assert_eq!(owner(&all, 3).as_deref(), Some("ms-teams.exe"));
        assert_eq!(owner(&all, 5).as_deref(), Some("zoom.exe"), "not its parent");
        assert_eq!(owner(&all, 4).as_deref(), Some("msedgewebview2.exe"), "no endless loop");
        assert_eq!(owner(&all, 9), None);
    }

    #[test]
    fn this_program_is_in_the_list() {
        let me = processes().remove(&std::process::id()).unwrap().1;
        assert!(std::env::current_exe().unwrap().ends_with(&me), "{me}");
    }
}

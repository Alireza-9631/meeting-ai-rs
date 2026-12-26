//! The real devices and models behind the engine: WASAPI, Whisper in the
//! app, the summary model in the `meetingai-llm` helper next to it.

use meetingai_core::lang::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use anyhow::{bail, Result};
use engine::models::{self, present, QWEN, VAD, WHISPER};
use engine::{AsrPair, Backends, DeviceList, Settings};
use meetingai_core::card::Memory;
use recorder::Device;
use summary::remote::RemoteLlm;
use summary::Llm;
use transcribe::ahead::{Ahead, ARG};
use transcribe::voices::remote::Remote;
use transcribe::voices::Voices;
use transcribe::Vad;

/// The device behind a label: (id, name).
type Endpoints = HashMap<String, (String, String)>;

pub struct Real {
    /// Where the app is: the helper is there.
    pub app_dir: PathBuf,
    endpoints: Mutex<Endpoints>,
}

impl Real {
    pub fn new(app_dir: PathBuf) -> Self {
        Self { app_dir, endpoints: Mutex::new(HashMap::new()) }
    }
}

impl Backends for Real {
    fn recycle(&self, paths: &[PathBuf]) -> std::io::Result<()> {
        meetingai_core::trash::recycle(paths)
    }
    #[cfg(windows)]
    fn devices(&self) -> Result<DeviceList> {
        use engine::devices::{mic_label, output_label};
        use engine::DeviceInfo;
        let (outs, mics) = recorder::wasapi::list()?;
        let mut map = Endpoints::new();
        let mut list = DeviceList::default();
        for o in outs {
            let label = output_label(&o.name, &o.id);
            if o.default {
                list.default_output = Some(label.clone());
            }
            list.outputs.push(DeviceInfo { label: label.clone(), name: o.name.clone() });
            map.insert(label, (o.id, o.name));
        }
        for m in mics {
            let label = mic_label(&m.name, &m.id, m.channels);
            if m.default {
                list.default_mic = Some(label.clone());
            }
            list.mics.push(DeviceInfo { label: label.clone(), name: m.name.clone() });
            map.insert(label, (m.id, m.name));
        }
        *self.endpoints.lock().unwrap_or_else(|e| e.into_inner()) = map;
        Ok(list)
    }

    #[cfg(not(windows))]
    fn devices(&self) -> Result<DeviceList> {
        bail!(tr("les périphériques audio ne sont lus que sous Windows", "audio devices are only read on Windows"))
    }

    fn open(&self, output: &str, mic: Option<&str>) -> (Box<dyn Device>, Option<Box<dyn Device>>) {
        let map = self.endpoints.lock().unwrap_or_else(|e| e.into_inner());
        let find = |label: &str| map.get(label).cloned().unwrap_or_default();
        let (oid, oname) = find(output);
        let mic = mic.map(find);
        #[cfg(windows)]
        {
            use recorder::wasapi::Wasapi;
            let id = |s: String| Some(s).filter(|s| !s.is_empty());
            let mic = mic.map(|(mid, mname)| Box::new(Wasapi::mic(id(mid), &mname)) as Box<dyn Device>);
            (Box::new(Wasapi::output(id(oid), &oname)), mic)
        }
        #[cfg(not(windows))]
        {
            let _ = oid;
            use recorder::device::Fake;
            let mic = mic.map(|(_, mname)| Box::new(Fake::new(&mname)) as Box<dyn Device>);
            (Box::new(Fake::new(&oname)), mic)
        }
    }

    fn load_asr(&self, _settings: &Settings, warn: &mut dyn FnMut(String)) -> Result<AsrPair> {
        let dir = models::whisper_dir();
        if !present(&WHISPER, &dir) {
            bail!(tr(
                "Le modèle de transcription n'est pas installé : installez-le dans Réglages, Modèles d'IA.",
                "The transcription model is not installed: install it in Settings, AI models."
            ));
        }
        let asr = whisper::WhisperAsr::load(&dir.join(WHISPER.name), true, warn)?;
        let vad = match present(&VAD, &dir) {
            true => Some(Box::new(whisper::SileroVad::load(&dir.join(VAD.name))?) as Box<dyn Vad>),
            false => None,
        };
        Ok((Box::new(asr), vad))
    }

    fn card(&self) -> Option<Memory> {
        if cfg!(feature = "cuda") {
            meetingai_core::card::memory()
        } else {
            None
        }
    }

    fn voices(&self) -> Option<Box<dyn Voices>> {
        Some(Box::new(Remote::in_app(&self.app_dir)?))
    }

    /// Only in the graphics card build: on the processor the whole PC would
    /// be slow during the meeting.
    fn ahead(&self, folder: &Path, settings: &Settings) -> Option<Ahead> {
        let dir = models::whisper_dir();
        if !cfg!(feature = "cuda") || !present(&WHISPER, &dir) {
            return None;
        }
        let mut cmd = Command::new(std::env::current_exe().ok()?);
        cmd.arg(ARG).arg(dir.join(WHISPER.name));
        if present(&VAD, &dir) {
            cmd.arg(dir.join(VAD.name));
        }
        Ahead::spawn(cmd, folder, settings).map_err(|e| log::warn!("ahead: {e:#}")).ok()
    }

    fn load_llm(&self, _settings: &Settings) -> Result<Box<dyn Llm>> {
        if !self.llm_ready() {
            bail!(tr(
                "Le modèle de compte-rendu n'est pas installé : installez-le dans Réglages, Modèles d'IA.",
                "The minutes model is not installed: install it in Settings, AI models."
            ));
        }
        let llm = RemoteLlm::spawn(&models::helper(&self.app_dir), &models::llm_dir().join(QWEN.name), 0.2, 0.9)?;
        Ok(Box::new(llm))
    }

    fn llm_ready(&self) -> bool {
        present(&QWEN, &models::llm_dir()) && models::helper(&self.app_dir).is_file()
    }
}

//! The real devices and models behind the engine: WASAPI, Whisper in the
//! app, the other models in the `meetingai-asr` and `meetingai-llm` helpers
//! next to it.

#[cfg(not(windows))]
use meetingai_core::lang::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use engine::models::{self, present, Model, Models, VAD};
use engine::{AsrPair, Backends, DeviceList, Settings};
use meetingai_core::card::Memory;
use recorder::Device;
use summary::remote::RemoteLlm;
use summary::Llm;
use transcribe::ahead::{Ahead, ARG};
use transcribe::remote::RemoteAsr;
use transcribe::voices::remote::Remote;
use transcribe::voices::Voices;
use transcribe::{Asr, Vad};

/// The device behind a label: (id, name).
type Endpoints = HashMap<String, (String, String)>;

/// Starts this program only to load a transcription model, then its file.
pub const CHECK: &str = "--check-model";
/// Loading a large model from a slow disk can take a while.
const CHECK_FOR: Duration = Duration::from_secs(300);

/// A transcription model of whisper.cpp (`.bin`) in this program, another
/// one (`.gguf`) in the `meetingai-asr` helper. True: on the graphics card.
pub fn load_asr(app_dir: &Path, model: &Path, warn: &mut dyn FnMut(String)) -> Result<(Box<dyn Asr>, bool)> {
    if model.extension().is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
        let asr = RemoteAsr::spawn(&RemoteAsr::program(app_dir), model, warn)?;
        let gpu = asr.gpu;
        return Ok((Box::new(asr), gpu));
    }
    let asr = whisper::WhisperAsr::load(model, true, warn)?;
    let gpu = asr.gpu;
    Ok((Box::new(asr), gpu))
}

/// This program as the helper that transcribes during a recording:
/// `--transcribe-ahead <model> [voice detection]`.
pub fn transcribe_ahead(app_dir: &Path, model: &Path, vad: Option<&Path>) -> Result<()> {
    let voices = Remote::in_app(app_dir);
    whisper::transcribe_ahead(model, vad, voices.as_ref().map(|v| v as _), &mut || {
        let (asr, gpu) = load_asr(app_dir, model, &mut |_| {})?;
        Ok(gpu.then_some(asr))
    })
}

pub struct Real {
    /// Where the app is: the helper is there.
    pub app_dir: PathBuf,
    models: Arc<Models>,
    endpoints: Mutex<Endpoints>,
}

impl Real {
    pub fn new(app_dir: PathBuf, models: Arc<Models>) -> Self {
        Self { app_dir, models, endpoints: Mutex::new(HashMap::new()) }
    }

    /// The model in use for this task, if it is installed.
    fn model(&self, key: &str, settings: &Settings) -> Option<Model> {
        self.models.active(key, settings).filter(Model::present)
    }

    /// The voice detection, if it is installed.
    fn vad(&self) -> Option<PathBuf> {
        let dir = self.models.dir("asr");
        present(&VAD, dir).then(|| dir.join(&*VAD.name))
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

    fn load_asr(&self, settings: &Settings, warn: &mut dyn FnMut(String)) -> Result<AsrPair> {
        let Some(m) = self.model("asr", settings) else { bail!(Models::missing("asr")) };
        log::info!("transcription model: {}", m.entry.id);
        let (asr, _) = load_asr(&self.app_dir, &m.path(), warn)?;
        let vad = match self.vad() {
            Some(v) => Some(Box::new(whisper::SileroVad::load(&v)?) as Box<dyn Vad>),
            None => None,
        };
        Ok((asr, vad))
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
        let m = self.model("asr", settings).filter(|_| cfg!(feature = "cuda"))?;
        let mut cmd = Command::new(std::env::current_exe().ok()?);
        cmd.arg(ARG).arg(m.path()).args(self.vad());
        Ahead::spawn(cmd, folder, settings).map_err(|e| log::warn!("ahead: {e:#}")).ok()
    }

    fn load_llm(&self, settings: &Settings) -> Result<Box<dyn Llm>> {
        let m = self.model("llm", settings).filter(|_| self.llm_ready(settings));
        let Some(m) = m else { bail!(Models::missing("llm")) };
        let e = &m.entry;
        log::info!("minutes model: {}", e.id);
        Ok(Box::new(RemoteLlm::spawn(&models::helper(&self.app_dir), &m.path(), e.temperature, e.top_p)?))
    }

    fn llm_ready(&self, settings: &Settings) -> bool {
        self.model("llm", settings).is_some() && models::helper(&self.app_dir).is_file()
    }

    fn needs(&self, settings: &Settings, task: &str) -> u64 {
        self.model(task, settings).map_or(models::usual_needs(task), |m| m.entry.needs)
    }

    /// In another program: a damaged file can stop the one that loads it.
    fn check_model(&self, task: &str, file: &Path) -> Result<()> {
        if task == "llm" {
            let mut llm = RemoteLlm::spawn(&models::helper(&self.app_dir), file, 0.2, 0.9)?;
            llm.generate("Dis bonjour.", 8, &AtomicBool::new(false), &mut |_| {})?;
            return Ok(());
        }
        let mut child = Command::new(std::env::current_exe()?).arg(CHECK).arg(file).spawn()?;
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break Some(s);
            }
            if start.elapsed() > CHECK_FOR {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        match status {
            Some(s) if s.success() => Ok(()),
            s => bail!("{}", s.map_or("no answer".to_string(), |s| s.to_string())),
        }
    }
}

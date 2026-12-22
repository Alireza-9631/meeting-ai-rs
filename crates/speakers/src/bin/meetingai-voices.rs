//! `meetingai-voices <folder of the two models>`: tells voices apart for the
//! app, one block after the other (see `transcribe::voices::remote`).

use std::path::Path;

fn main() -> anyhow::Result<()> {
    let dir = std::env::args_os().nth(1).unwrap_or_default();
    let models = speakers::Models::in_dir(Path::new(&dir)).ok_or_else(|| anyhow::anyhow!("modèles de voix absents"))?;
    transcribe::voices::remote::serve(std::io::stdin().lock(), std::io::stdout(), &models)
}

//! `meetingai-turns <model>`: who speaks when, one block after the other
//! (see `transcribe::voices::remote`). Started by `meetingai-voices`.

use std::path::Path;

use serde_json::json;

fn main() -> anyhow::Result<()> {
    let model = std::env::args_os().nth(1).unwrap_or_default();
    let mut n = None;
    transcribe::voices::remote::answer(std::io::stdin().lock(), std::io::stdout(), &mut |pcm| {
        let n = match &mut n {
            Some(n) => n,
            none => none.insert(turns::Nemotron::load(Path::new(&model))?),
        };
        Ok(json!({"turns": n.turns(pcm)?}))
    })
}

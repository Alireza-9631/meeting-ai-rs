//! score <facts.json> <minutes.md>... [--json OUT.json]
//!
//! Prints, for each text, the facts found and missing and the wrong ones.
//! With --json, writes every report to OUT.json (for run-m0's summary).

use anyhow::{bail, Context, Result};
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut files, mut json) = (Vec::new(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--json" {
            json = Some(it.next().context("--json needs a file")?);
        } else {
            files.push(a);
        }
    }
    if files.len() < 2 {
        bail!("usage: score <facts.json> <minutes.md>... [--json OUT.json]");
    }
    let facts: score::Facts =
        serde_json::from_slice(&std::fs::read(files[0]).with_context(|| format!("read {}", files[0]))?)
            .with_context(|| format!("{} is not a facts file", files[0]))?;
    let mut out = Vec::new();
    for f in &files[1..] {
        let text = std::fs::read_to_string(f).with_context(|| format!("read {f}"))?;
        let r = score::score(&facts, &text);
        let name = Path::new(f).file_name().map_or(f.to_string(), |n| n.to_string_lossy().into_owned());
        print!("{}", score::render(&r, &name));
        out.push(serde_json::json!({ "file": name, "report": r }));
    }
    if let Some(j) = json {
        std::fs::write(j, serde_json::to_string_pretty(&out)?)?;
    }
    Ok(())
}

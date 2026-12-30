//! Publishing Meeting AI (run by scripts/build-release.ps1).
//!
//!   release keygen --key <file>            new signing key (once, ever)
//!   release next --out <dir>               next version number
//!   release licences --version V --to <file>
//!   release models --out <dir> --key <file> the list of models, signed
//!   release pack --version V --bin target\release --notices <file> --stage <dir> --out <dir> --key <file>

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// A new signing key; its public half goes into crates/update/src/key.rs.
    Keygen {
        #[arg(long)]
        key: PathBuf,
        #[arg(long, default_value = "crates/update/src/key.rs")]
        public: PathBuf,
    },
    /// The next version number after the published ones.
    Next {
        #[arg(long)]
        out: PathBuf,
    },
    /// The licence notices of everything the app ships.
    Licences {
        #[arg(long)]
        version: String,
        #[arg(long)]
        to: PathBuf,
    },
    /// The list of models, signed (`models.json`): alone, it brings a new
    /// model to installed apps without a new version.
    Models {
        #[arg(long, default_value = "crates/engine/src/models.json")]
        list: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    /// The version folder, its signed archive and the manifest.
    Pack {
        #[arg(long)]
        version: String,
        #[arg(long)]
        bin: PathBuf,
        #[arg(long, default_value = "models/voices")]
        voices: PathBuf,
        #[arg(long)]
        notices: PathBuf,
        #[arg(long)]
        stage: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
}

fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    match Args::parse().cmd {
        Cmd::Keygen { key, public } => {
            let pk = release::keygen(&key, &public)?;
            println!("Clé privée : {} (à garder, hors du dépôt)", key.display());
            println!("Clé publique : {} -> {}", update::hex(&pk.to_bytes()), public.display());
        }
        Cmd::Next { out } => println!("{}", release::next_version(&out)?),
        Cmd::Licences { version, to } => {
            let p = release::shipped(&root, &["meetingai", "asr", "llama", "speakers", "turns", "meetingai-launcher"])?;
            let text = release::notices(&version, &p, &root.join("licences"))?;
            std::fs::write(&to, text)?;
            println!("{} ({} paquets)", to.display(), p.iter().filter(|p| !p.ours).count());
        }
        Cmd::Models { list, out, key } => {
            let to = release::models(
                &std::fs::read_to_string(&list)?,
                &out,
                &update::read_key(&key)?,
                update::public_key().as_ref(),
            )?;
            println!("{}", to.display());
        }
        Cmd::Pack { version, bin, voices, notices, stage, out, key } => {
            let k = update::read_key(&key)?;
            let m = release::pack(
                &release::Pack {
                    version: &version,
                    bin: &bin,
                    voices: &voices,
                    notices: &notices,
                    licence: &release::licence(&root)?,
                    stage: &stage,
                    out: &out,
                },
                &k,
                update::public_key().as_ref(),
            )?;
            println!("{} : {} ({} octets), sha256 {}", out.display(), m.file, m.size, m.sha256);
        }
    }
    Ok(())
}

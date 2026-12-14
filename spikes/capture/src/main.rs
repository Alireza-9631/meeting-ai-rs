//! M0 spike: record a meeting on Windows — your microphone ("Moi") and the
//! PC's sound (loopback, "Autres") — into the same session folder the Python
//! app uses, so both apps and asr-bench can read it.
//!
//!   capture list
//!   capture record --out "%USERPROFILE%\MeetingAI\Enregistrements" [--seconds 1800] [--mic Jabra] [--speaker Realtek]
//!
//! Things to try during M0: play a video, stay silent for minutes (loopback
//! sends nothing then), unplug the headset, plug it back, let it run 30 min.

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "Meeting capture (WASAPI): microphone + PC sound, to Opus")]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List microphones and outputs
    List,
    /// Record until Enter is pressed (or --seconds)
    Record {
        /// Folder holding the meetings (a new session folder is made inside)
        #[arg(long)]
        out: std::path::PathBuf,
        /// Stop by itself after this many seconds
        #[arg(long)]
        seconds: Option<u64>,
        /// Part of the microphone's name (default: Windows' default microphone)
        #[arg(long)]
        mic: Option<String>,
        /// Part of the output's name to capture (default: Windows' default output)
        #[arg(long)]
        speaker: Option<String>,
        /// Opus bitrate in bits/s
        #[arg(long, default_value_t = 20_000)]
        bitrate: i32,
    },
}

#[cfg(windows)]
mod win;

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    #[cfg(windows)]
    {
        win::run(args.cmd)
    }
    #[cfg(not(windows))]
    {
        let _ = args.cmd;
        anyhow::bail!("capture runs on Windows only (WASAPI)")
    }
}

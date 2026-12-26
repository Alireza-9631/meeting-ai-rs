#![recursion_limit = "256"]
//! Meeting AI core: everything that touches the disk, nothing that draws,
//! records or runs a model. Port of the Python `meetingai/core`.
//!
//! The on-disk format is the Python app's, byte for byte where it matters:
//! both apps list, open, resume and edit each other's meetings.
//!
//! ```text
//! <record_dir>/<prefix>_<timestamp>/
//!     session.json      state, written atomically
//!     session.lock      OS lock, released even after a crash
//!     transcript.json   {text, segments}
//!     minutes.json      {text, truncated}
//!     actions.json      what was ticked in the list of actions (this app only)
//!     *_speaker.<ext>   track "Autres" (PC sound)
//!     *_mic.<ext>       track "Moi" (microphone)
//!     *_mic_clean.opus  "Moi" without the others' echo, for the player only
//! ```

pub mod actions;
pub mod backup;
pub mod calendar;
pub mod card;
pub mod config;
pub mod disk;
pub mod editing;
pub mod files;
pub mod lang;
pub mod library;
pub mod lock;
pub mod logs;
pub mod paths;
pub mod search;
pub mod session;
pub mod text;
pub mod trash;

pub use session::Session;

//! Small command line over the core, for interop checks with the Python app.
//!
//!   core_cli list <root>
//!   core_cli view <root> <id>
//!   core_cli texts <root> <id> <rev> <text>...
//!   core_cli speaker <root> <id> <rev> <old> <new>
//!   core_cli minutes <root> <id> <rev> <text>
//!   core_cli title <root> <id> <title>
//!   core_cli hold <root> <id> <seconds>      keep the session lock
//!   core_cli config <path>                    load, print warning, save back
//!   core_cli create <root>                    new session with a fake track

use std::path::Path;

use meetingai_core::editing as e;
use meetingai_core::{config, library, Session};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(a.get(1).map_or(".", String::as_str));
    let out = |r: Result<e::MeetingView, e::EditError>| match r {
        Ok(v) => println!("{}", serde_json::to_string(&v).unwrap()),
        Err(err) => println!("\"{}\"", err.code()),
    };
    match a[0].as_str() {
        "list" => println!("{}", serde_json::to_string(&library::meetings(root)).unwrap()),
        "view" => println!("{}", serde_json::to_string(&e::view(root, &a[2])).unwrap()),
        "texts" => out(e::edit(root, &a[2], |s| e::save_texts(s, &a[4..], &a[3]))),
        "speaker" => out(e::edit(root, &a[2], |s| e::rename_speaker(s, &a[4], &a[5], &a[3]))),
        "minutes" => out(e::edit(root, &a[2], |s| e::save_minutes(s, &a[4], &a[3]))),
        "title" => out(e::edit(root, &a[2], |s| e::set_title(s, &a[3]))),
        "hold" => {
            let mut s = library::find(root, &a[2]).expect("missing");
            println!("{}", if s.claim() { "HELD" } else { "BUSY" });
            std::thread::sleep(std::time::Duration::from_secs_f64(a[3].parse().unwrap()));
        }
        "config" => {
            let (c, warn) = config::load(root);
            println!("{}", serde_json::to_string(&warn).unwrap());
            config::save(root, &c).unwrap();
        }
        "create" => {
            let mut s = Session::create(root, "meeting", &meetingai_core::files::now_ts()).unwrap();
            std::fs::write(s.folder.join(format!("meeting_{}_mic.opus", s.ts())), vec![1u8; 2000]).unwrap();
            s.update([("state", serde_json::json!("recorded")), ("active", serde_json::Value::Null)]);
            println!("{}", serde_json::to_string(&s.id()).unwrap());
        }
        other => eprintln!("unknown command {other}"),
    }
}

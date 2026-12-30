//! The list of models: the built-in one, what is refused, what is skipped.

use engine::catalog::{parse, BUILT_IN};
use engine::models::{usual_needs, VAD, WHISPER};
use serde_json::{json, Value};

fn built_in() -> Value {
    serde_json::from_str(BUILT_IN).unwrap()
}

fn read(v: &Value, app: &str) -> anyhow::Result<Vec<String>> {
    Ok(parse(&v.to_string(), app, false)?.entries.into_iter().map(|e| e.id).collect())
}

#[test]
fn the_built_in_list_has_the_models_of_the_app() {
    let l = parse(BUILT_IN, "0.7.0", false).unwrap();
    let ids: Vec<&str> = l.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["whisper-large-v3-turbo", "qwen3.5-9b", "cohere-transcribe-2"]);
    assert_eq!(l.entries[0].files, [WHISPER, VAD]);
    // the files already on the users' PCs
    let q = &l.entries[1];
    assert_eq!((&*q.files[0].name, q.files[0].size), ("Qwen3.5-9B-Q4_K_M.gguf", 5_680_522_464));
    assert_eq!((q.temperature, q.top_p), (0.2, 0.9));
    for e in &l.entries[..2] {
        assert_eq!((e.needs, e.codes.len()), (usual_needs(e.key), 0));
    }
    // a second choice, with the same voice detection
    let c = &l.entries[2];
    assert_eq!((c.key, &c.files[1]), ("asr", &VAD));
    assert!(c.needs > usual_needs("asr"));
    // the languages of the app it does not know: the page says so
    let not: Vec<&str> = engine::LANGUAGES[1..].iter().copied().filter(|l| !c.codes.iter().any(|k| k == l)).collect();
    assert_eq!(not, ["fa", "ru", "tr"]);
}

#[test]
fn a_model_for_a_later_version_is_skipped() {
    let mut v = built_in();
    let mut later = v["models"][1].clone();
    later["id"] = json!("later");
    later["min_app"] = json!("1.10.0");
    let mut other = v["models"][0].clone();
    other["id"] = json!("other-engine");
    other["engine"] = json!("something new");
    // this version may not even understand the rest of it
    other["files"] = json!("?");
    let list = v["models"].as_array_mut().unwrap();
    list.extend([later, other]);
    let ours = ["whisper-large-v3-turbo", "qwen3.5-9b", "cohere-transcribe-2"];
    assert_eq!(read(&v, "1.9.9").unwrap(), ours);
    assert_eq!(read(&v, "1.10.0").unwrap().len(), 4);
    assert_eq!(read(&v, "0.0.1").unwrap().len(), 4, "a build of our own reads all");
    // nothing left for a task: the list is refused
    v["models"][1]["min_app"] = json!("9.0.0");
    v["models"].as_array_mut().unwrap().truncate(2);
    assert!(read(&v, "1.0.0").is_err());
}

#[test]
fn one_mistake_refuses_the_list() {
    let wrong: [(&str, Value); 26] = [
        ("/format", json!(2)),
        ("/number", json!("1")),
        ("/models", json!({})),
        ("/models/0/id", json!("own:x")),
        ("/models/0/id", json!("qwen3.5-9b")),
        ("/models/0/name", json!("")),
        ("/models/0/name", json!("a\nb")),
        ("/models/0/note/en", Value::Null),
        ("/models/0/needs_mb", json!(0)),
        ("/models/0/files", json!([])),
        ("/models/0/files/0/name", json!("..\\x.bin")),
        ("/models/0/files/0/name", json!("a/b.bin")),
        ("/models/0/files/0/name", json!("C:x.bin")),
        ("/models/0/files/0/name", json!(".hidden")),
        ("/models/0/files/0/url", json!("http://huggingface.co/x")),
        ("/models/0/files/0/url", json!("file:///c:/x")),
        ("/models/0/files/0/sha256", json!("ABC")),
        ("/models/0/files/0/size", json!(0)),
        ("/models/0/files/0/size", json!(-1)),
        ("/models/1/temperature", json!(9)),
        ("/models/1/min_app", json!("soon")),
        ("/models/2/codes", json!("fr")),
        ("/models/2/codes/0", json!(1)),
        ("/models/2/codes/0", json!("")),
        // the end of the name tells the engine
        ("/models/2/engine", json!("whisper.cpp")),
        ("/models/0/engine", json!("transcribe.cpp")),
    ];
    assert!(read(&built_in(), "1.0.0").is_ok());
    for (at, bad) in wrong {
        let mut v = built_in();
        if at.ends_with("min_app") {
            v["models"][1]["min_app"] = Value::Null;
        }
        *v.pointer_mut(at).unwrap() = bad.clone();
        assert!(read(&v, "1.0.0").is_err(), "{at} = {bad}");
    }
    // one name, two contents
    let mut v = built_in();
    let mut twin = v["models"][0].clone();
    twin["id"] = json!("twin");
    twin["files"][0]["size"] = json!(5);
    v["models"].as_array_mut().unwrap().push(twin);
    assert!(read(&v, "1.0.0").is_err());
    assert!(parse("", "1.0.0", false).is_err());
}

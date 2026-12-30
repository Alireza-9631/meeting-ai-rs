//! The app's models, with the publisher's newest list: fetched with the
//! updates, kept in the models folder, its signature checked every time it
//! is read.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use engine::models::Models;
use update::{Updater, VerifyingKey};

fn file() -> PathBuf {
    meetingai_core::paths::models_dir().join(update::list::LIST)
}

/// The built-in list, or the one received since if it is newer.
pub fn models(version: &str) -> Models {
    let models = Models::app(version).with_card(|| {
        let card = if cfg!(feature = "cuda") { meetingai_core::card::memory() } else { None };
        card.map(|m| m.total)
    });
    if let Err(e) = kept(&models, &file(), update::public_key()) {
        log::warn!("models: kept list not used: {e:#}");
    }
    models
}

/// Takes the list kept in `path`, if there is one.
fn kept(models: &Models, path: &Path, key: Option<VerifyingKey>) -> Result<bool> {
    match std::fs::read_to_string(path) {
        Ok(sealed) => offer(models, &sealed, key),
        Err(_) => Ok(false),
    }
}

/// Uses a list if the publisher signed it and it is newer.
fn offer(models: &Models, sealed: &str, key: Option<VerifyingKey>) -> Result<bool> {
    models.offer(&update::list::open(sealed, &key.context("no publisher key in this build")?)?)
}

/// Looks for a newer list; true if there is one, now in use and kept.
pub fn refresh(models: &Models, up: &Updater) -> Result<bool> {
    fetch(models, up.models()?, &file(), update::public_key())
}

fn fetch(models: &Models, sealed: Option<String>, path: &Path, key: Option<VerifyingKey>) -> Result<bool> {
    let Some(sealed) = sealed else { return Ok(false) };
    let new = offer(models, &sealed, key)?;
    if new {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        update::write_text(path, &sealed)?;
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use update::SigningKey;

    #[test]
    fn a_new_signed_list_is_used_kept_and_read_again_at_the_next_start() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("models/models.json");
        let start = || {
            let at = |n: &str| d.path().join(n);
            Models::with_list(engine::catalog::BUILT_IN, "1.0.0", at("w"), at("l"), false).unwrap()
        };
        let count = |m: &Models| m.all("llm").len();
        let mut list: serde_json::Value = serde_json::from_str(engine::catalog::BUILT_IN).unwrap();
        list["number"] = 1000.into();
        let mut new = list["models"][1].clone();
        new["id"] = "new".into();
        list["models"].as_array_mut().unwrap().push(new);
        let k = SigningKey::from_bytes(&[3; 32]);
        let (mine, other) = (Some(k.verifying_key()), Some(SigningKey::from_bytes(&[4; 32]).verifying_key()));
        let sealed = Some(update::list::seal(&list.to_string(), &k).unwrap());

        let m = start();
        assert!(!fetch(&m, None, &path, mine).unwrap());
        for key in [other, None] {
            assert!(fetch(&m, sealed.clone(), &path, key).is_err());
        }
        assert!(count(&m) == 1 && !path.exists(), "nothing kept from someone else");
        assert!(fetch(&m, sealed.clone(), &path, mine).unwrap());
        assert_eq!(count(&m), 2);
        assert!(!fetch(&m, sealed, &path, mine).unwrap(), "the same one is not new");
        // the next start
        let m = start();
        assert!(kept(&m, &path, mine).unwrap());
        assert_eq!(count(&m), 2);
        // changed on the disk: the built-in one is used
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("1000", "1001")).unwrap();
        let m = start();
        assert!(kept(&m, &path, mine).is_err());
        assert_eq!(count(&m), 1);
    }
}

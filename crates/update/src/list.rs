//! The publisher's list of models (`models.json`, next to `latest.json`),
//! signed like a version: a new model needs no new version of the app. This
//! only says who wrote it; `engine::catalog` reads it.

use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{hex, unhex};

pub const LIST: &str = "models.json";
pub const MAX_LIST: u64 = 1_048_576;

#[derive(Serialize, Deserialize)]
struct Sealed {
    list: String,
    /// Ed25519 over [`payload`], hexadecimal.
    signature: String,
}

/// The exact bytes that are signed. The first line keeps a signature of a
/// list from ever being one of a version.
fn payload(list: &str) -> Vec<u8> {
    format!("meetingai-models 1\n{list}").into_bytes()
}

pub fn seal(list: &str, key: &SigningKey) -> Result<String> {
    let signature = hex(&key.sign(&payload(list)).to_bytes());
    let text = serde_json::to_string_pretty(&Sealed { list: list.into(), signature })?;
    if text.len() as u64 > MAX_LIST {
        bail!("liste trop grosse");
    }
    Ok(text)
}

/// The list, if the publisher signed it.
pub fn open(text: &str, key: &VerifyingKey) -> Result<String> {
    if text.len() as u64 > MAX_LIST {
        bail!("liste trop grosse");
    }
    let s: Sealed = serde_json::from_str(text).map_err(|e| anyhow!("liste illisible : {e}"))?;
    let sig: [u8; 64] = unhex(&s.signature).and_then(|b| b.try_into().ok()).context("signature absente")?;
    key.verify_strict(&payload(&s.list), &Signature::from_bytes(&sig)).map_err(|_| anyhow!("signature invalide"))?;
    Ok(s.list)
}

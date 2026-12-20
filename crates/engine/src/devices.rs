//! Device labels, the same as the Python app's: the saved `speaker_label` /
//! `mic_label` of a shared `config.json` keep naming the same device.

/// The end of a device id (Python `short_id`): six characters, `}` dropped.
pub fn short_id(id: &str) -> String {
    let c: Vec<char> = id.trim().trim_end_matches('}').chars().collect();
    c[c.len().saturating_sub(6)..].iter().collect()
}

/// "Haut-parleurs   ·a1b2c3"
pub fn output_label(name: &str, id: &str) -> String {
    format!("{name}   ·{}", short_id(id))
}

/// "Micro   ·a1b2c3 (mono)" or "Micro   ·a1b2c3 (2ch)"
pub fn mic_label(name: &str, id: &str, channels: u16) -> String {
    let tag = if channels == 1 { "mono".to_string() } else { format!("{channels}ch") };
    format!("{name}   ·{} ({tag})", short_id(id))
}

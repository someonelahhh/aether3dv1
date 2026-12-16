//! Persistent app settings (settings.json in the app's private folder).
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Preset { #[default] Auto, Low, Medium, High }

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Settings {
    /// Secret that protects the public MCP link and file transfer.
    pub token: String,
    pub ngrok_authtoken: String,
    pub ngrok_domain: String,
    pub preset: Preset,
    pub first_run_done: bool,
    /// Start the public link automatically when the app opens (only if an authtoken is saved).
    pub auto_link: bool,
}

pub fn random_token() -> String {
    let mut b = [0u8; 16];
    if getrandom::getrandom(&mut b).is_err() {
        // extremely unlikely; fall back to time-based entropy rather than an empty token
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
        b.copy_from_slice(&t.to_le_bytes());
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn path(dir: &Path) -> PathBuf { dir.join("settings.json") }

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let mut s: Settings = std::fs::read_to_string(path(dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if s.token.len() < 16 { s.token = random_token(); s.save(dir); }
        s
    }
    pub fn save(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        if let Ok(t) = serde_json::to_string_pretty(self) { let _ = std::fs::write(path(dir), t); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_persists_and_is_random() {
        let dir = std::env::temp_dir().join(format!("aether3d_settings_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Settings::load(&dir);
        assert_eq!(a.token.len(), 32);
        assert_eq!(Settings::load(&dir).token, a.token);
        assert_ne!(random_token(), random_token());
        let mut b = a.clone(); b.preset = Preset::Low; b.save(&dir);
        assert_eq!(Settings::load(&dir).preset, Preset::Low);
    }
}

//! What file transfer keeps between runs (ftp.json in the config folder): what was learned
//! per server, and the certificates and SFTP host keys the person accepted. No passwords.

use crate::ftp::model::Learned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FtpState {
    /// What was learned per server (user@host:port).
    pub learned: HashMap<String, Learned>,
    /// "sftp:host:port" -> SHA256 fingerprint, "ftps:host:port" -> "accepted".
    pub trusted: Vec<(String, String)>,
}

impl FtpState {
    pub fn path() -> PathBuf {
        crate::store::config_dir().join("ftp.json")
    }
    pub fn load() -> FtpState {
        Self::load_from(&Self::path())
    }
    /// Missing file: empty. Unreadable file: kept as `ftp.json.broken-<time>`, then empty.
    pub fn load_from(path: &Path) -> FtpState {
        let Ok(text) = std::fs::read_to_string(path) else { return FtpState::default() };
        match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(_) => {
                let name = format!("ftp.json.broken-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                let _ = std::fs::rename(path, path.with_file_name(name));
                FtpState::default()
            }
        }
    }
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }
    /// Written to a temporary file first, so a crash never leaves half a file.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::store::write_whole(path, &text, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ftp::model::Learned;

    fn tempdir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("osc-ftpstate-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn ftp_state_roundtrip() {
        let p = tempdir().join("ftp.json");
        let mut s = FtpState::default();
        s.learned.insert("u@h:21".into(), Learned { limit: Some(3), drops: 2, ..Default::default() });
        s.trusted.push(("sftp:h:22".into(), "SHA256:abc".into()));
        s.save_to(&p).unwrap();
        let back = FtpState::load_from(&p);
        assert_eq!(back.learned.get("u@h:21").unwrap().limit, Some(3));
        assert_eq!(back.trusted, vec![("sftp:h:22".to_string(), "SHA256:abc".to_string())]);
    }

    #[test]
    fn missing_ftp_state_is_empty() {
        let s = FtpState::load_from(&tempdir().join("ftp.json"));
        assert!(s.learned.is_empty() && s.trusted.is_empty());
    }

    #[test]
    fn broken_ftp_state_is_backed_up() {
        let dir = tempdir();
        let p = dir.join("ftp.json");
        std::fs::write(&p, "{kaputt").unwrap();
        let s = FtpState::load_from(&p);
        assert!(s.learned.is_empty());
        let backups = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("ftp.json.broken-")).count();
        assert_eq!(backups, 1);
    }
}

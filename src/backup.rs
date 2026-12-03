//! Backups: a folder with the sessions, settings, macros and tunnels (state.json) and the
//! encrypted password vault, written on demand or every time the app closes. Older backups beyond the chosen count are
//! removed. Also the password manager's exports (encrypted copy or plain CSV).

use std::path::{Path, PathBuf};

use crate::store::Store;

const PREFIX: &str = "osulzer-connect-backup-";
/// Backups made under the app's earlier name; they still count for "keep N".
const OLD_PREFIX: &str = "omniterm-backup-";

/// The name part of a backup made at this time (UTC, seconds since 1970).
pub fn stamp_at(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).unwrap_or_default().format("%Y-%m-%d_%H-%M-%S").to_string()
}

pub fn stamp() -> String {
    stamp_at(chrono::Utc::now().timestamp())
}

pub fn default_dir() -> PathBuf {
    crate::store::config_dir().join("backups")
}

pub fn dir_for(setting: &str) -> PathBuf {
    if setting.trim().is_empty() { default_dir() } else { PathBuf::from(setting.trim()) }
}

/// Write one backup folder into `dir` and keep only the newest `keep` backups there.
pub fn backup(store: &Store, dir: &Path, keep: u32) -> Result<PathBuf, String> {
    let target = dir.join(format!("{PREFIX}{}", stamp()));
    std::fs::create_dir_all(&target).map_err(|e| crate::i18n::tf("backup.err.create", &[("path", &target.display()), ("error", &e)]))?;

    let state = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    std::fs::write(target.join("state.json"), state).map_err(|e| e.to_string())?;
    let vault = crate::vault::path();
    if vault.is_file() {
        std::fs::copy(&vault, target.join("passwords.vault")).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        target.join("README.txt"),
        "OSULZER Connect backup\r\n\r\nstate.json            sessions, folders, macros, tunnels and settings\r\npasswords.vault       saved passwords, encrypted with your master password (readable by anyone if you chose to have none)\r\n\r\nTo restore: copy state.json and passwords.vault into the settings folder (~/.config/osulzer-connect).\r\n",
    )
    .map_err(|e| e.to_string())?;
    prune(dir, keep.max(1));
    Ok(target)
}

/// Remove the oldest backup folders (only folders this app made) beyond `keep`.
fn prune(dir: &Path, keep: u32) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    // (time stamp, folder): sorted by the stamp, so old-name and new-name backups mix correctly.
    let mut found: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter_map(|p| {
            let n = p.file_name()?.to_string_lossy().to_string();
            let stamp = n.strip_prefix(PREFIX).or_else(|| n.strip_prefix(OLD_PREFIX))?.to_string();
            Some((stamp, p))
        })
        .collect();
    found.sort();
    while found.len() > keep as usize {
        let (_, old) = found.remove(0);
        // Only the files a backup holds, then the empty folder.
        for f in ["state.json", "passwords.vault", "README.txt"] {
            let _ = std::fs::remove_file(old.join(f));
        }
        let _ = std::fs::remove_dir(&old);
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// The vault's contents as plain-text CSV (passwords readable!).
pub fn vault_csv(v: &crate::vault::VaultData) -> String {
    let mut out = String::from("type,name_or_protocol,username,server,port,password\r\n");
    for e in &v.passwords {
        out.push_str(&format!("password,{},{},{},{},{}\r\n", csv_field(&e.protocol), csv_field(&e.user), csv_field(&e.server), e.port, csv_field(&e.password)));
    }
    for c in &v.credentials {
        out.push_str(&format!("credential,{},{},,,{}\r\n", csv_field(&c.name), csv_field(&c.user), csv_field(&c.password)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_prune_counts_legacy_prefix() {
        let dir = std::env::temp_dir().join(format!("osulzer-connect-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for n in ["omniterm-backup-2026-11-01_10-00-00", "osulzer-connect-backup-2026-11-24_10-00-00", "other-folder"] {
            std::fs::create_dir_all(dir.join(n)).unwrap();
        }
        prune(&dir, 1);
        assert!(!dir.join("omniterm-backup-2026-11-01_10-00-00").exists());
        assert!(dir.join("osulzer-connect-backup-2026-11-24_10-00-00").exists());
        assert!(dir.join("other-folder").exists());
    }
    #[test]
    fn a_backup_is_named_after_its_time() {
        assert_eq!(stamp_at(0), "1970-01-01_00-00-00");
        assert_eq!(stamp_at(1_795_000_000), "2026-11-18_11-06-40");
    }
    #[test]
    fn csv_quotes() {
        let mut v = crate::vault::VaultData::default();
        v.credentials.push(crate::vault::Credential { name: "a,b".into(), user: "u".into(), password: "p\"w".into() });
        assert!(vault_csv(&v).contains("credential,\"a,b\",u,,,\"p\"\"w\""));
    }
}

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
    /// The folders of this computer the person marked for the local list.
    pub favs: LocalFavs,
}

/// Favourite folders of the local list, and the folder a file tab starts in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalFavs {
    pub dirs: Vec<PathBuf>,
    /// The folder a file tab shows first when its session names none.
    pub start: Option<PathBuf>,
    /// The folder rail left of the local list is folded away.
    pub rail_hidden: bool,
    /// The rail (and the menu in its place) leaves out the usual places, the drives, or single ones of them.
    pub hide_places: bool,
    pub hide_drives: bool,
    pub hidden: Vec<PathBuf>,
    /// Height and folding of the server's folder tree, in the tab and in the sidebar.
    pub tree: TreeLayout,
}

/// Where the folder tree of a server stands: its height above the list, or folded to its header.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreeLayout {
    pub tab_h: f32,
    pub tab_folded: bool,
    pub side_h: f32,
    pub side_folded: bool,
    pub local_h: f32,
    pub local_folded: bool,
}

impl Default for TreeLayout {
    fn default() -> Self {
        TreeLayout { tab_h: 160.0, tab_folded: false, side_h: 180.0, side_folded: false, local_h: 160.0, local_folded: false }
    }
}

impl LocalFavs {
    pub fn contains(&self, dir: &Path) -> bool {
        self.dirs.iter().any(|d| d == dir)
    }
    /// Marks a folder; false if it was marked already.
    pub fn add(&mut self, dir: &Path) -> bool {
        if dir.as_os_str().is_empty() || self.contains(dir) {
            return false;
        }
        self.dirs.push(dir.to_path_buf());
        true
    }
    /// Unmarks a folder; it is no longer the start folder either.
    pub fn remove(&mut self, dir: &Path) {
        self.dirs.retain(|d| d != dir);
        if self.start.as_deref() == Some(dir) {
            self.start = None;
        }
    }
    /// Whether a place or drive shows (not left out by itself).
    pub fn shows(&self, dir: &Path) -> bool {
        !self.hidden.iter().any(|d| d == dir)
    }
    /// The start folder, if it is still there.
    pub fn start_dir(&self) -> Option<PathBuf> {
        self.start.clone().filter(|d| d.is_dir())
    }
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
    fn favourite_folders_are_kept_once_and_the_start_folder_goes_with_its_folder() {
        let mut f = LocalFavs::default();
        let (a, b) = (PathBuf::from("C:/a"), PathBuf::from("C:/b"));
        assert!(f.add(&a) && f.add(&b));
        assert!(!f.add(&a) && !f.add(Path::new("")));
        f.start = Some(a.clone());
        f.remove(&a);
        assert_eq!((f.dirs.clone(), f.start.clone()), (vec![b], None));
        // saved and read back; a file from before the favourites reads as none
        let p = tempdir().join("ftp.json");
        FtpState { favs: f.clone(), ..Default::default() }.save_to(&p).unwrap();
        assert_eq!(FtpState::load_from(&p).favs, f);
        std::fs::write(&p, "{}").unwrap();
        assert_eq!(FtpState::load_from(&p).favs, LocalFavs::default());
    }

    #[test]
    fn the_folder_tree_layout_has_defaults_and_is_kept() {
        let f: LocalFavs = serde_json::from_str("{}").unwrap();
        assert_eq!(f.tree, TreeLayout { tab_h: 160.0, tab_folded: false, side_h: 180.0, side_folded: false, local_h: 160.0, local_folded: false });
        let mut f = LocalFavs::default();
        f.tree.tab_h = 222.0;
        f.tree.side_folded = true;
        let p = tempdir().join("ftp.json");
        FtpState { favs: f.clone(), ..Default::default() }.save_to(&p).unwrap();
        assert_eq!(FtpState::load_from(&p).favs.tree, f.tree);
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

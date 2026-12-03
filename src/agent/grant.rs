//! Access keys and the pure checks of what a key may do.

use crate::ftp::model::Protocol;
use crate::i18n::{t, tf};
use crate::session::Session;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// What a key may do.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    Read,
    Upload,
    Overwrite,
    Rename,
    Delete,
    Chmod,
}

impl Right {
    pub const ALL: [Right; 6] = [Right::Read, Right::Upload, Right::Overwrite, Right::Rename, Right::Delete, Right::Chmod];
    pub fn label(self) -> &'static str {
        match self {
            Right::Read => t("agents.right.read"),
            Right::Upload => t("agents.right.upload"),
            Right::Overwrite => t("agents.right.overwrite"),
            Right::Rename => t("agents.right.rename"),
            Right::Delete => t("agents.right.delete"),
            Right::Chmod => t("agents.right.chmod"),
        }
    }
}

/// A saved session as a key knows it. Sessions have no id, so the grant names the session and what it points to:
/// when a session of the same name points somewhere else, the grant no longer matches.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct ServerRef {
    pub folder: String,
    pub name: String,
    /// Short protocol name ("ftp", "ftpes", "ftps", "sftp"); an SSH session counts as "sftp".
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl ServerRef {
    /// The file access of a session. An empty user becomes `default_login`, port 0 the protocol's default.
    pub fn of(s: &Session, default_login: &str) -> ServerRef {
        let protocol = crate::ftp::convert::protocol_of(s);
        let user = if s.anonymous && protocol != Protocol::Sftp {
            "anonymous".to_string()
        } else if s.user.trim().is_empty() {
            default_login.to_string()
        } else {
            s.user.clone()
        };
        ServerRef {
            folder: s.folder.clone(),
            name: s.name.clone(),
            protocol: protocol.short().to_string(),
            host: s.host.trim().to_lowercase(),
            port: if s.port == 0 { protocol.default_port() } else { s.port },
            user,
        }
    }
    /// The same session pointing to the same place (the host without regard to case).
    pub fn same(&self, o: &ServerRef) -> bool {
        self.folder == o.folder
            && self.name == o.name
            && self.protocol == o.protocol
            && self.host.trim().eq_ignore_ascii_case(o.host.trim())
            && self.port == o.port
            && self.user == o.user
    }
}

/// One server a key may use, optionally only below a folder.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct ServerGrant {
    pub server: ServerRef,
    /// "" = the whole server.
    #[serde(default)]
    pub start_path: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Servers {
    All,
    Only(Vec<ServerGrant>),
}

impl Servers {
    /// A session was renamed or moved: grants for `old` now name `new`. True if anything changed.
    pub fn follow_rename(&mut self, old: &ServerRef, new: &ServerRef) -> bool {
        let Servers::Only(list) = self else { return false };
        let mut changed = false;
        for g in list.iter_mut().filter(|g| g.server.same(old)) {
            g.server = new.clone();
            changed = true;
        }
        changed
    }
    /// A session was deleted: its grants go. True if anything changed.
    pub fn drop_server(&mut self, server: &ServerRef) -> bool {
        let Servers::Only(list) = self else { return false };
        let before = list.len();
        list.retain(|g| !g.server.same(server));
        list.len() != before
    }
}

/// An access key. Only the SHA-256 of the secret is kept.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct AgentKey {
    pub id: u64,
    pub name: String,
    pub hash: String,
    pub created: DateTime<Local>,
    /// Kept in `agents-used.json` (written by the command line and MCP only), filled in by `Agents::load`.
    #[serde(skip)]
    pub last_used: Option<DateTime<Local>>,
    pub enabled: bool,
    pub rights: BTreeSet<Right>,
    pub servers: Servers,
    #[serde(default)]
    pub local_dirs: Vec<PathBuf>,
}

impl AgentKey {
    /// A new key: may only read, on no server yet (the person grants them), no local folders.
    pub fn new(id: u64, name: &str, secret: &str) -> AgentKey {
        AgentKey {
            id,
            name: name.to_string(),
            hash: hash_secret(secret),
            created: Local::now(),
            last_used: None,
            enabled: true,
            rights: BTreeSet::from([Right::Read]),
            servers: Servers::Only(vec![]),
            local_dirs: vec![],
        }
    }
    pub fn allows_server(&self, server: &ServerRef) -> bool {
        self.grant_for(server).is_some()
    }
    /// The start path for a server ("" = whole server); None = not allowed.
    pub fn grant_for(&self, server: &ServerRef) -> Option<&str> {
        match &self.servers {
            Servers::All => Some(""),
            Servers::Only(list) => list.iter().find(|g| g.server.same(server)).map(|g| g.start_path.as_str()),
        }
    }
}

/// All keys (`agents.json` in the settings folder).
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Agents {
    pub keys: Vec<AgentKey>,
    pub next_id: u64,
}

impl Agents {
    /// The keys; a missing file is an empty list. A file that cannot be read is an error, and one that cannot be
    /// understood is kept as `agents.json.broken-<time>` first: never save over it after this failed.
    pub fn try_load() -> Result<Agents, String> {
        Agents::try_load_in(&crate::store::config_dir())
    }
    /// Like `try_load`, for the settings folder `dir`.
    pub fn try_load_in(dir: &Path) -> Result<Agents, String> {
        let p = path_in(dir);
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Agents::default()),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        let mut a: Agents = match serde_json::from_str(&text) {
            Ok(a) => a,
            Err(e) => {
                // named after when the file was last written: loading it again (every two
                // seconds while the page is open, on every agent call) makes no further copy
                let written: chrono::DateTime<Local> = std::fs::metadata(&p).and_then(|m| m.modified()).map(Into::into).unwrap_or_else(|_| Local::now());
                let copy = p.with_file_name(format!("agents.json.broken-{}", written.format("%Y%m%d-%H%M%S")));
                if !copy.exists() {
                    let _ = std::fs::copy(&p, copy);
                }
                return Err(format!("{}: {e}", p.display()));
            }
        };
        let used = load_used(dir);
        for k in &mut a.keys {
            k.last_used = used.get(&k.id.to_string()).copied();
        }
        Ok(a)
    }
    /// For reading only (finding a key): an unreadable file counts as no keys, so access fails closed.
    pub fn load() -> Agents {
        Agents::try_load().unwrap_or_default()
    }
    #[cfg(test)]
    pub fn load_in(dir: &Path) -> Agents {
        Agents::try_load_in(dir).unwrap_or_default()
    }
    /// Written atomically (own temporary file, then rename).
    pub fn save(&self) -> Result<(), String> {
        self.save_in(&crate::store::config_dir())
    }
    pub fn save_in(&self, dir: &Path) -> Result<(), String> {
        crate::store::write_whole(&path_in(dir), &serde_json::to_string_pretty(self).map_err(|e| e.to_string())?, true)
    }
    /// Adds a read-only key for `secret` and returns it.
    pub fn add(&mut self, name: &str, secret: &str) -> AgentKey {
        self.next_id = self.next_id.max(self.keys.iter().map(|k| k.id).max().unwrap_or(0)) + 1;
        let k = AgentKey::new(self.next_id, name, secret);
        self.keys.push(k.clone());
        k
    }
    /// The enabled key with this secret.
    pub fn find(&self, secret: &str) -> Option<&AgentKey> {
        let h = hash_secret(secret);
        self.keys.iter().find(|k| k.enabled && same(&k.hash, &h))
    }
}

fn path_in(dir: &Path) -> PathBuf {
    dir.join("agents.json")
}

fn used_path(dir: &Path) -> PathBuf {
    dir.join("agents-used.json")
}

fn load_used(dir: &Path) -> std::collections::HashMap<String, DateTime<Local>> {
    std::fs::read_to_string(used_path(dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Notes the use of a key in `agents-used.json`. `agents.json` is never touched here, so switching a key
/// off in the window cannot be undone by a running MCP process.
pub fn touch(id: u64) {
    touch_in(&crate::store::config_dir(), id);
}

pub fn touch_in(dir: &Path, id: u64) {
    let mut used = load_used(dir);
    used.insert(id.to_string(), Local::now());
    if let Ok(text) = serde_json::to_string_pretty(&used) {
        let _ = crate::store::write_whole(&used_path(dir), &text, false);
    }
}

/// Comparison that takes the same time wherever the texts differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A new secret: `oconn_` + 32 random bytes, base64url without padding.
pub fn new_secret() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("system random generator");
    format!("oconn_{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

pub fn hash_secret(s: &str) -> String {
    use sha2::{Digest, Sha256};
    crate::vault::hex(&Sha256::digest(s.as_bytes()))
}

/// Why a key may not do something.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Denied {
    NoKey,
    BadKey,
    Right(Right),
    Server(ServerRef),
    Path(String),
    NoLocalDirs,
}

impl Denied {
    pub fn message(&self) -> String {
        match self {
            Denied::NoKey => t("agents.denied.no_key").to_string(),
            Denied::BadKey => t("agents.denied.bad_key").to_string(),
            Denied::Right(r) => tf("agents.denied.right", &[("right", &r.label())]),
            Denied::Server(_) => t("agents.denied.server").to_string(),
            Denied::Path(p) => tf("agents.denied.path", &[("path", p)]),
            Denied::NoLocalDirs => t("agents.denied.no_local_dirs").to_string(),
        }
    }
}

pub fn need(key: &AgentKey, r: Right) -> Result<(), Denied> {
    if key.rights.contains(&r) { Ok(()) } else { Err(Denied::Right(r)) }
}

/// Backslashes become `/`, a leading `/` is added, `.` and empty segments go, `..` is resolved.
/// Control characters (a server may cut the path at NUL) and names made only of dots and spaces
/// (Windows servers read "... " like "..") are refused.
pub fn normalize_remote(path: &str) -> Result<String, Denied> {
    let denied = || Denied::Path(path.escape_debug().to_string());
    if path.chars().any(|c| c.is_control()) {
        return Err(denied());
    }
    let mut segs: Vec<&str> = vec![];
    let p = path.replace('\\', "/");
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if segs.pop().is_none() {
                    return Err(denied());
                }
            }
            s if s.chars().all(|c| c == '.' || c == ' ') => return Err(denied()),
            s => segs.push(s),
        }
    }
    Ok(format!("/{}", segs.join("/")))
}

/// The normalized path on a server, if the key may use the server and the path lies below its start path.
/// Relative paths count from the start path.
pub fn check_remote(key: &AgentKey, server: &ServerRef, path: &str) -> Result<String, Denied> {
    let start = key.grant_for(server).ok_or_else(|| Denied::Server(server.clone()))?;
    let start = normalize_remote(start)?;
    let p = path.replace('\\', "/");
    let full = if p.starts_with('/') { p } else { format!("{start}/{p}") };
    let norm = normalize_remote(&full).map_err(|_| Denied::Path(path.to_string()))?;
    let below = start == "/" || norm == start || norm.starts_with(&format!("{start}/"));
    if below { Ok(norm) } else { Err(Denied::Path(path.to_string())) }
}

/// The real local path (links resolved), if it lies inside one of the key's local folders. For a path that
/// does not exist yet (`must_exist == false`), the nearest existing parent is resolved and the rest appended.
pub fn check_local(key: &AgentKey, path: &Path, must_exist: bool) -> Result<PathBuf, Denied> {
    if key.local_dirs.is_empty() {
        return Err(Denied::NoLocalDirs);
    }
    let denied = || Denied::Path(path.display().to_string());
    if !path.is_absolute() {
        return Err(denied());
    }
    // written outside every folder (a share, another drive): refused before anything there is looked up, so a
    // dead drive or a far share never holds us up. Folders reached through a link are found by their real place.
    if !lexically_inside(path, &key.local_dirs) {
        let real_roots: Vec<PathBuf> = key.local_dirs.iter().filter(|d| d.is_absolute()).filter_map(|d| std::fs::canonicalize(d).ok()).collect();
        if !lexically_inside(path, &real_roots) {
            return Err(denied());
        }
    }
    let real = if must_exist {
        std::fs::canonicalize(path).map_err(|_| denied())?
    } else {
        // the part that does not exist yet may only hold plain names; a link counts as existing
        // even when it points nowhere (it is then resolved below and refused)
        let mut base = path.to_path_buf();
        let mut rest: Vec<std::ffi::OsString> = vec![];
        while base.symlink_metadata().is_err() {
            let last = base.components().next_back();
            match last {
                Some(Component::Normal(n)) => rest.push(n.to_os_string()),
                _ => return Err(denied()),
            }
            base.pop();
        }
        let mut real = std::fs::canonicalize(&base).map_err(|_| denied())?;
        for n in rest.iter().rev() {
            real.push(n);
        }
        real
    };
    if inside_roots(key, &real) {
        Ok(real)
    } else {
        Err(denied())
    }
}

/// The path as plain text for comparing, without touching the disk: `\\?\` dropped, `.` and `..` worked out,
/// on Windows `\` separators and no case. None for a relative path or `..` above the top.
fn lexical(path: &Path) -> Option<Vec<String>> {
    let mut text = path.to_string_lossy().to_string();
    if cfg!(windows) {
        text = text.replace('/', "\\");
        if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            text = format!("\\\\{rest}");
        } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
            text = rest.to_string();
        }
        text = text.to_lowercase();
    }
    let p = Path::new(&text);
    if !p.is_absolute() {
        return None;
    }
    let mut out: Vec<String> = vec![];
    for c in p.components() {
        match c {
            Component::Prefix(x) => out.push(x.as_os_str().to_string_lossy().to_string()),
            Component::RootDir => out.push(String::from("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                if out.last().is_none_or(|l| l == "/") {
                    return None;
                }
                out.pop();
            }
            Component::Normal(n) => out.push(n.to_string_lossy().to_string()),
        }
    }
    Some(out)
}

/// Is a path, read as written, inside one of `roots` (segment by segment)?
pub fn lexically_inside(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(p) = lexical(path) else { return false };
    roots.iter().filter_map(|r| lexical(r)).any(|r| p.len() >= r.len() && p[..r.len()] == r[..])
}

/// Is a real (resolved) path inside one of the key's folders? Relative folders count for nothing:
/// they would mean a different place for every program that starts us.
fn inside_roots(key: &AgentKey, real: &Path) -> bool {
    key.local_dirs.iter().filter(|d| d.is_absolute()).filter_map(|d| std::fs::canonicalize(d).ok()).any(|root| real.starts_with(&root))
}

/// Why a local file could not be opened.
#[derive(Debug)]
pub enum LocalOpen {
    Denied(Denied),
    Exists(PathBuf),
    Io(String),
}

impl From<Denied> for LocalOpen {
    fn from(d: Denied) -> Self {
        LocalOpen::Denied(d)
    }
}

/// The real path of an open file (where the handle points, whatever happened to the path meanwhile).
#[cfg(windows)]
fn real_path_of(file: &std::fs::File, _path: &Path) -> Option<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(handle: *mut std::ffi::c_void, buf: *mut u16, len: u32, flags: u32) -> u32;
    }
    let mut buf = vec![0u16; 32768];
    // flags 0 = FILE_NAME_NORMALIZED
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// The real path of an open file: the resolved path, if it is the same file as the handle.
#[cfg(unix)]
fn real_path_of(file: &std::fs::File, path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let real = std::fs::canonicalize(path).ok()?;
    let (a, b) = (file.metadata().ok()?, std::fs::metadata(&real).ok()?);
    (a.dev() == b.dev() && a.ino() == b.ino()).then_some(real)
}

fn verify_open(key: &AgentKey, file: &std::fs::File, path: &Path) -> Result<(), LocalOpen> {
    match real_path_of(file, path) {
        Some(real) if inside_roots(key, &real) => Ok(()),
        _ => Err(Denied::Path(path.display().to_string()).into()),
    }
}

/// A local file opened for a download.
pub struct LocalDownload {
    pub file: std::fs::File,
    /// Where it really is.
    real: PathBuf,
    /// The download made it (it was not there before).
    created: bool,
}

impl LocalDownload {
    /// The download failed: a file it made is removed again, a file that was there is left as it is now.
    pub fn discard(self) {
        drop(self.file);
        if self.created {
            let _ = std::fs::remove_file(&self.real);
        }
    }
}

/// Like `open_local_write`, and notes whether the file is new (so a failed download can take it back).
pub fn open_local_download(key: &AgentKey, path: &Path, overwrite: bool) -> Result<LocalDownload, LocalOpen> {
    let real = check_local(key, path, false)?;
    // without overwrite the file is made new or refused; with it, it is new when nothing was there
    let created = !overwrite || std::fs::symlink_metadata(&real).is_err();
    let file = open_local_write(key, path, overwrite)?;
    Ok(LocalDownload { file, real, created })
}

/// Opens a local file for writing inside the key's folders (missing folders are created). Without
/// `overwrite` an existing file is refused. The open file itself is checked, so swapping a folder for a
/// link between check and opening does not lead outside.
pub fn open_local_write(key: &AgentKey, path: &Path, overwrite: bool) -> Result<std::fs::File, LocalOpen> {
    let real = check_local(key, path, false)?;
    if let Some(dir) = real.parent() {
        std::fs::create_dir_all(dir).map_err(|e| LocalOpen::Io(e.to_string()))?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    if overwrite {
        o.create(true).truncate(false);
    } else {
        o.create_new(true);
    }
    let file = o.open(&real).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { LocalOpen::Exists(real.clone()) } else { LocalOpen::Io(e.to_string()) })?;
    verify_open(key, &file, &real)?;
    file.set_len(0).map_err(|e| LocalOpen::Io(e.to_string()))?;
    Ok(file)
}

/// Opens an existing local file for reading inside the key's folders (the open file itself is checked).
pub fn open_local_read(key: &AgentKey, path: &Path) -> Result<std::fs::File, LocalOpen> {
    let real = check_local(key, path, true)?;
    let file = std::fs::File::open(&real).map_err(|e| LocalOpen::Io(e.to_string()))?;
    verify_open(key, &file, &real)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn tempdir() -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("oconn-grant-{nanos}-{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sr(name: &str) -> ServerRef {
        ServerRef { folder: "web".into(), name: name.into(), protocol: "sftp".into(), host: "h1".into(), port: 22, user: "bob".into() }
    }

    fn key(servers: Servers, local: Vec<PathBuf>) -> AgentKey {
        let mut k = AgentKey::new(1, "test", "oconn_x");
        k.servers = servers;
        k.local_dirs = local;
        k
    }

    #[test]
    fn normalize_remote_cases() {
        assert_eq!(normalize_remote("a/./b//c"), Ok("/a/b/c".to_string()));
        assert_eq!(normalize_remote("/www/../etc"), Ok("/etc".to_string()));
        assert_eq!(normalize_remote(r"\www\x"), Ok("/www/x".to_string()));
        assert_eq!(normalize_remote("/"), Ok("/".to_string()));
        assert!(normalize_remote("/..").is_err());
    }

    #[test]
    fn start_path_contains_only_below() {
        let k = key(Servers::Only(vec![ServerGrant { server: sr("prod"), start_path: "/www".into() }]), vec![]);
        assert_eq!(check_remote(&k, &sr("prod"), "/www/a"), Ok("/www/a".to_string()));
        assert_eq!(check_remote(&k, &sr("prod"), "/www"), Ok("/www".to_string()));
        assert_eq!(check_remote(&k, &sr("prod"), "a/b"), Ok("/www/a/b".to_string()));
        assert!(check_remote(&k, &sr("prod"), "/www2/a").is_err());
        assert!(check_remote(&k, &sr("prod"), "/etc").is_err());
        assert!(check_remote(&k, &sr("prod"), "/www/../etc").is_err());
        assert!(check_remote(&k, &sr("prod"), "../etc").is_err());
    }

    #[test]
    fn all_servers_allow_everything_from_root() {
        let k = key(Servers::All, vec![]);
        assert_eq!(check_remote(&k, &sr("any"), "x"), Ok("/x".to_string()));
    }

    #[test]
    fn server_not_granted_is_denied() {
        let k = key(Servers::Only(vec![ServerGrant { server: sr("prod"), start_path: String::new() }]), vec![]);
        assert_eq!(check_remote(&k, &sr("other"), "/"), Err(Denied::Server(sr("other"))));
        assert!(k.allows_server(&sr("prod")) && !k.allows_server(&sr("other")));
    }

    #[test]
    fn local_dir_checks() {
        let t = tempdir();
        std::fs::create_dir_all(t.join("proj")).unwrap();
        std::fs::create_dir_all(t.join("other")).unwrap();
        std::fs::create_dir_all(t.join("proj2")).unwrap();
        std::fs::write(t.join("proj/f.txt"), "x").unwrap();
        std::fs::write(t.join("other/f.txt"), "x").unwrap();
        let k = key(Servers::All, vec![t.join("proj")]);
        assert!(check_local(&k, &t.join("proj/f.txt"), true).is_ok());
        assert!(check_local(&k, &t.join("other/f.txt"), true).is_err());
        assert!(check_local(&k, &t.join("proj/../other/f.txt"), true).is_err());
        assert!(check_local(&k, &t.join("proj/neu/x.bin"), false).is_ok());
        assert!(check_local(&k, &t.join("proj/neu/../../other/x.bin"), false).is_err());
        assert!(check_local(&k, &t.join("proj2/x"), false).is_err());
        assert!(check_local(&k, Path::new("relative.txt"), false).is_err());
    }

    #[test]
    fn local_link_escape_is_denied() {
        let t = tempdir();
        std::fs::create_dir_all(t.join("proj")).unwrap();
        std::fs::create_dir_all(t.join("other")).unwrap();
        std::fs::write(t.join("other/f.txt"), "x").unwrap();
        let link = t.join("proj").join("link");
        #[cfg(windows)]
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(t.join("other")).output().unwrap().status.success();
        #[cfg(unix)]
        let ok = std::os::unix::fs::symlink(t.join("other"), &link).is_ok();
        assert!(ok, "link created");
        let k = key(Servers::All, vec![t.join("proj")]);
        assert!(check_local(&k, &link.join("f.txt"), true).is_err());
        assert!(check_local(&k, &link.join("new.txt"), false).is_err());
    }

    #[test]
    fn dangling_link_in_allowed_folder_is_denied() {
        let t = tempdir();
        std::fs::create_dir_all(t.join("proj")).unwrap();
        std::fs::create_dir_all(t.join("other")).unwrap();
        // a link to a place that does not exist yet (outside the allowed folder)
        let link = t.join("proj").join("x");
        let target = t.join("other").join("not-yet");
        #[cfg(windows)]
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&target).output().unwrap().status.success();
        #[cfg(unix)]
        let ok = std::os::unix::fs::symlink(&target, &link).is_ok();
        assert!(ok, "link created");
        let k = key(Servers::All, vec![t.join("proj")]);
        assert!(check_local(&k, &link, false).is_err());
        assert!(check_local(&k, &link.join("f.txt"), false).is_err());
    }

    #[test]
    fn opened_file_outside_the_folders_is_denied() {
        // the check of the path passes, then the folder is swapped for a link: the opened file decides
        let t = tempdir();
        std::fs::create_dir_all(t.join("proj")).unwrap();
        std::fs::create_dir_all(t.join("other")).unwrap();
        let link = t.join("proj").join("j");
        #[cfg(windows)]
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(t.join("other")).output().unwrap().status.success();
        #[cfg(unix)]
        let ok = std::os::unix::fs::symlink(t.join("other"), &link).is_ok();
        assert!(ok);
        let k = key(Servers::All, vec![t.join("proj")]);
        assert!(open_local_write(&k, &link.join("x.txt"), true).is_err());
        std::fs::write(t.join("other").join("secret.txt"), "geheim").unwrap();
        assert!(open_local_read(&k, &link.join("secret.txt")).is_err());
        // inside: fine, and nothing is replaced without overwrite
        let mut f = open_local_write(&k, &t.join("proj").join("ok.txt"), false).unwrap();
        std::io::Write::write_all(&mut f, b"x").unwrap();
        drop(f);
        assert!(open_local_write(&k, &t.join("proj").join("ok.txt"), false).is_err());
        assert!(open_local_read(&k, &t.join("proj").join("ok.txt")).is_ok());
    }

    #[test]
    fn control_characters_and_dot_names_are_denied() {
        assert!(normalize_remote("/www/\u{0}x").is_err());
        assert!(normalize_remote("/www/a\nb").is_err());
        assert!(normalize_remote("/www/...").is_err());
        assert!(normalize_remote("/www/. ").is_err());
        assert!(normalize_remote("/www/.. /etc").is_err());
        assert_eq!(normalize_remote("/www/.htaccess"), Ok("/www/.htaccess".to_string()));
    }

    #[test]
    fn relative_local_folder_grants_nothing() {
        let t = tempdir();
        std::fs::write(t.join("f.txt"), "x").unwrap();
        let k = key(Servers::All, vec![PathBuf::from(".")]);
        assert!(check_local(&k, &std::env::current_dir().unwrap().join("Cargo.toml"), true).is_err());
    }

    #[test]
    fn no_local_dirs_denies_local_access() {
        let t = tempdir();
        let k = key(Servers::All, vec![]);
        assert_eq!(check_local(&k, &t.join("x"), false), Err(Denied::NoLocalDirs));
    }

    #[test]
    fn a_failed_download_takes_back_only_its_own_file() {
        let t = tempdir();
        std::fs::create_dir_all(t.join("proj")).unwrap();
        let k = key(Servers::All, vec![t.join("proj")]);
        let new = open_local_download(&k, &t.join("proj").join("new.txt"), false).unwrap();
        std::fs::write(t.join("proj").join("new.txt"), "half").unwrap();
        new.discard();
        assert!(!t.join("proj").join("new.txt").exists());
        // a file that was there before stays (with overwrite)
        std::fs::write(t.join("proj").join("old.txt"), "old").unwrap();
        open_local_download(&k, &t.join("proj").join("old.txt"), true).unwrap().discard();
        assert!(t.join("proj").join("old.txt").exists());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn secret_format_and_hash() {
        let a = new_secret();
        let b = new_secret();
        assert!(a.starts_with("oconn_") && a.len() == 6 + 43, "{a}");
        assert_ne!(a, b);
        let h = hash_secret(&a);
        assert_eq!(h.len(), 64);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
        let mut agents = Agents::default();
        let mut k = AgentKey::new(1, "k", &a);
        agents.keys.push(k.clone());
        assert!(agents.find(&a).is_some());
        assert!(agents.find(&b).is_none());
        k.enabled = false;
        agents.keys[0] = k;
        assert!(agents.find(&a).is_none());
    }

    #[test]
    fn new_key_defaults_to_read_only() {
        let k = AgentKey::new(1, "k", "oconn_x");
        assert_eq!(k.rights.iter().copied().collect::<Vec<_>>(), vec![Right::Read]);
        assert!(k.enabled);
        // no server until the person grants one: the first token opens no password
        assert_eq!(k.servers, Servers::Only(vec![]));
        assert_eq!(need(&k, Right::Read), Ok(()));
        assert_eq!(need(&k, Right::Delete), Err(Denied::Right(Right::Delete)));
    }

    #[test]
    fn agents_json_roundtrip() {
        let d = tempdir();
        let secret = new_secret();
        let mut a = Agents::default();
        let mut k = a.add("Claude", &secret);
        k.rights.insert(Right::Upload);
        k.servers = Servers::Only(vec![ServerGrant { server: sr("prod"), start_path: "/www".into() }]);
        k.local_dirs = vec![d.join("proj")];
        a.keys[0] = k;
        a.save_in(&d).unwrap();
        let text = std::fs::read_to_string(d.join("agents.json")).unwrap();
        let b = Agents::load_in(&d);
        touch_in(&d, b.keys[0].id);
        let c = Agents::load_in(&d);
        assert!(!text.contains(&secret));
        assert_eq!(b.keys, a.keys);
        assert!(c.keys[0].last_used.is_some());
    }

    #[test]
    fn touch_never_changes_agents_json() {
        let d = tempdir();
        let mut a = Agents::default();
        a.add("k", "oconn_x");
        a.keys[0].enabled = false;
        a.save_in(&d).unwrap();
        let before = std::fs::read(d.join("agents.json")).unwrap();
        touch_in(&d, a.keys[0].id);
        let after = std::fs::read(d.join("agents.json")).unwrap();
        let loaded = Agents::load_in(&d);
        assert_eq!(before, after);
        assert!(loaded.keys[0].last_used.is_some() && !loaded.keys[0].enabled);
    }

    #[test]
    fn unreadable_agents_json_is_kept_and_reported() {
        let d = tempdir();
        std::fs::write(d.join("agents.json"), "{ kaputt").unwrap();
        let r = Agents::try_load_in(&d);
        let none = Agents::try_load_in(&d).ok();
        assert!(r.is_err() && none.is_none());
        assert_eq!(std::fs::read_to_string(d.join("agents.json")).unwrap(), "{ kaputt");
        let copies = || std::fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("agents.json.broken-")).count();
        assert_eq!(copies(), 1);
        // loading the same broken file later makes no second copy
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let _ = Agents::try_load_in(&d);
        assert_eq!(copies(), 1);
    }

    #[test]
    fn grant_fails_when_session_changed() {
        let k = key(Servers::Only(vec![ServerGrant { server: sr("prod"), start_path: "/www".into() }]), vec![]);
        assert_eq!(k.grant_for(&sr("prod")), Some("/www"));
        // host compared without regard to case
        let upper = ServerRef { host: "H1".into(), ..sr("prod") };
        assert_eq!(k.grant_for(&upper), Some("/www"));
        // the session of the same name now points to another host, port, user, protocol or folder
        for changed in [
            ServerRef { host: "h2".into(), ..sr("prod") },
            ServerRef { port: 2222, ..sr("prod") },
            ServerRef { user: "alice".into(), ..sr("prod") },
            ServerRef { protocol: "ftp".into(), ..sr("prod") },
            ServerRef { folder: "other".into(), ..sr("prod") },
        ] {
            assert_eq!(k.grant_for(&changed), None, "{changed:?}");
            assert_eq!(check_remote(&k, &changed, "/www"), Err(Denied::Server(changed.clone())));
        }
    }

    #[test]
    fn rename_follows_and_delete_drops() {
        let mut a = Agents::default();
        a.add("k1", "oconn_a");
        a.add("k2", "oconn_b");
        a.keys[1].servers = Servers::All;
        a.keys[0].servers = Servers::Only(vec![
            ServerGrant { server: sr("prod"), start_path: "/www".into() },
            ServerGrant { server: sr("test"), start_path: String::new() },
        ]);
        let renamed = ServerRef { folder: "live".into(), name: "prod2".into(), ..sr("prod") };
        let follow = |a: &mut Agents, o: &ServerRef, n: &ServerRef| a.keys.iter_mut().fold(false, |c, k| k.servers.follow_rename(o, n) | c);
        let drop = |a: &mut Agents, r: &ServerRef| a.keys.iter_mut().fold(false, |c, k| k.servers.drop_server(r) | c);
        assert!(follow(&mut a, &sr("prod"), &renamed));
        assert_eq!(a.keys[0].grant_for(&renamed), Some("/www"));
        assert_eq!(a.keys[0].grant_for(&sr("prod")), None);
        assert_eq!(a.keys[0].grant_for(&sr("test")), Some(""));
        assert_eq!(a.keys[1].servers, Servers::All);
        assert!(!follow(&mut a, &sr("nope"), &renamed));
        assert!(drop(&mut a, &renamed));
        assert_eq!(a.keys[0].grant_for(&renamed), None);
        assert_eq!(a.keys[0].grant_for(&sr("test")), Some(""));
        assert!(!drop(&mut a, &renamed));
    }

    #[test]
    fn server_ref_of_session_fills_user_and_port() {
        use crate::session::{Kind, Session};
        let s = Session { kind: Kind::Ssh, folder: "web".into(), name: "prod".into(), host: " H1 ".into(), port: 0, user: String::new(), ..Default::default() };
        assert_eq!(ServerRef::of(&s, "bob"), sr("prod"));
        let f = Session { kind: Kind::Ftp, folder: "web".into(), name: "f".into(), host: "h1".into(), port: 0, user: "u".into(), ..Default::default() };
        let r = ServerRef::of(&f, "bob");
        assert_eq!((r.protocol.as_str(), r.port, r.user.as_str()), ("ftp", 21, "u"));
    }

    #[test]
    fn lexical_check_keeps_paths_outside_the_roots_away() {
        let roots = [PathBuf::from(if cfg!(windows) { "C:\\data\\site" } else { "/data/site" })];
        let p = |s: &str| PathBuf::from(s);
        if cfg!(windows) {
            assert!(lexically_inside(&p("C:\\data\\site\\a.txt"), &roots));
            assert!(lexically_inside(&p("c:/DATA/site/sub/b.txt"), &roots));
            assert!(lexically_inside(&p("\\\\?\\C:\\data\\site\\a.txt"), &roots));
            assert!(!lexically_inside(&p("\\\\server\\share\\a.txt"), &roots));
            assert!(!lexically_inside(&p("\\\\?\\UNC\\server\\share\\a.txt"), &roots));
            assert!(!lexically_inside(&p("C:\\data\\site\\..\\other\\a.txt"), &roots));
            assert!(!lexically_inside(&p("C:\\data\\site2\\a.txt"), &roots));
        } else {
            assert!(lexically_inside(&p("/data/site/a.txt"), &roots));
            assert!(!lexically_inside(&p("/data/site/../other/a.txt"), &roots));
            assert!(!lexically_inside(&p("/data/site2/a.txt"), &roots));
        }
        assert!(!lexically_inside(&p("relative/a.txt"), &roots));
        // a path outside every root is refused by check_local before anything is looked up
        let mut k = AgentKey::new(1, "k", "s");
        k.local_dirs = roots.to_vec();
        let unc = p(if cfg!(windows) { "\\\\192.0.2.1\\share\\a.txt" } else { "/net/192.0.2.1/a.txt" });
        let started = std::time::Instant::now();
        assert!(matches!(check_local(&k, &unc, false), Err(Denied::Path(_))));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}

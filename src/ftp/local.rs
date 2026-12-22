//! Local file system side.

use crate::i18n::{fmt_decimal, t, tf};
use crate::ftp::remote::Entry;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Lists a local folder. An empty path lists the drives (Windows) or "/".
pub fn list(dir: &Path, show_hidden: bool) -> Result<Vec<Entry>, String> {
    if dir.as_os_str().is_empty() {
        return Ok(drives());
    }
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let ft = e.file_type().ok();
        let is_link = ft.map(|f| f.is_symlink()).unwrap_or(false);
        // the entry's own data comes with the listing; only a link needs a second look (at its target)
        let meta = if is_link { std::fs::metadata(e.path()).or_else(|_| e.metadata()) } else { e.metadata() };
        let (is_dir, size, modified) = match meta {
            Ok(m) => (
                m.is_dir(),
                if m.is_dir() { 0 } else { m.len() },
                m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
            ),
            Err(_) => (false, 0, None),
        };
        out.push(Entry { name, is_dir, is_link, size, modified, perms: String::new(), owner: String::new() });
    }
    Ok(out)
}

#[cfg(windows)]
fn drives() -> Vec<Entry> {
    let mut v = Vec::new();
    for c in b'A'..=b'Z' {
        let p = format!("{}:\\", c as char);
        if Path::new(&p).exists() {
            v.push(Entry { name: p, is_dir: true, ..Default::default() });
        }
    }
    v
}

#[cfg(not(windows))]
fn drives() -> Vec<Entry> {
    vec![Entry { name: "/".into(), is_dir: true, ..Default::default() }]
}

/// Folder above `p`; on Windows "C:\" goes to the drive list (empty path).
pub fn up(p: &Path) -> PathBuf {
    match p.parent() {
        Some(par) if !par.as_os_str().is_empty() => par.to_path_buf(),
        _ => {
            if cfg!(windows) {
                PathBuf::new()
            } else {
                PathBuf::from("/")
            }
        }
    }
}

/// A local path the way the system writes it. Windows: "x:" is the drive's root `X:\`, "/" becomes
/// `\`, no doubled or trailing separators (a network path keeps its `\\` start). Elsewhere the path
/// stays as it is.
pub fn normalize(p: &Path) -> PathBuf {
    let s = p.as_os_str().to_string_lossy().trim().to_string();
    if !cfg!(windows) || s.is_empty() {
        return p.to_path_buf();
    }
    let t = s.replace('/', "\\");
    let collapse = |x: &str| {
        let mut out = String::new();
        for c in x.chars() {
            if !(c == '\\' && out.ends_with('\\')) {
                out.push(c);
            }
        }
        out
    };
    let mut out = if let Some(rest) = t.strip_prefix("\\\\") { format!("\\\\{}", collapse(rest)) } else { collapse(&t) };
    let b = out.as_bytes();
    let drive = b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic();
    if drive {
        out.replace_range(0..1, &out[0..1].to_ascii_uppercase());
        if out.len() == 2 {
            out.push('\\');
        }
    }
    let root_len = if drive { 3 } else if out.starts_with("\\\\") { 2 } else { 1 };
    while out.len() > root_len && out.ends_with('\\') {
        out.pop();
    }
    PathBuf::from(out)
}

/// The usual places to jump to: (name, folder) for Desktop, Documents, Downloads and the home folder,
/// only those that exist.
pub fn places() -> Vec<(String, PathBuf)> {
    [
        (t("ftp.local.place.desktop"), dirs::desktop_dir()),
        (t("ftp.local.place.documents"), dirs::document_dir()),
        (t("ftp.local.place.downloads"), dirs::download_dir()),
        (t("ftp.local.place.home"), dirs::home_dir()),
    ]
    .into_iter()
    .filter_map(|(n, d)| d.filter(|d| d.is_dir()).map(|d| (n.to_string(), d)))
    .collect()
}

/// The drives there are (Windows: `C:\`, `D:\`, …; elsewhere "/").
pub fn drive_roots() -> Vec<PathBuf> {
    drives().into_iter().map(|e| child(Path::new(""), &e.name)).collect()
}

pub fn child(dir: &Path, name: &str) -> PathBuf {
    if dir.as_os_str().is_empty() {
        // a drive entry ("C:\\", or "C:" typed)
        normalize(Path::new(name))
    } else {
        dir.join(name)
    }
}

/// This run's folder for the copies of server files opened for viewing or editing.
pub fn temp_root() -> PathBuf {
    temp_base().join(std::process::id().to_string())
}

fn temp_base() -> PathBuf {
    std::env::temp_dir().join("OSULZER-Connect")
}

/// Where the copy of one server file goes.
pub fn temp_copy(root: &Path, tab: u64, remote_dir: &str, name: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    // one folder per server folder: files of the same name elsewhere keep their own copy
    let mut h = std::collections::hash_map::DefaultHasher::new();
    remote_dir.hash(&mut h);
    root.join(format!("tab{tab}")).join(format!("{:08x}", h.finish() as u32)).join(name)
}

/// Removes this run's copies (at exit) and what earlier runs left behind more than two days ago.
pub fn clear_temp_copies() {
    let _ = std::fs::remove_dir_all(temp_root());
    sweep_temp(&temp_base(), std::time::Duration::from_secs(2 * 86400));
}

fn sweep_temp(base: &Path, older_than: std::time::Duration) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= older_than);
        if old {
            let _ = if e.path().is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        }
    }
}

/// Lets something asked for many times a second happen at most once per `every`: at once the
/// first time, and once more after the pause when it was asked for in between.
#[derive(Default)]
pub struct Throttle {
    last: Option<std::time::Instant>,
    waiting: bool,
}

impl Throttle {
    /// Whether to do it now. `asked`: it was asked for since the last call.
    pub fn due(&mut self, now: std::time::Instant, asked: bool, every: std::time::Duration) -> bool {
        self.waiting |= asked;
        let free = self.last.is_none_or(|l| now.duration_since(l) >= every);
        if self.waiting && free {
            self.waiting = false;
            self.last = Some(now);
            return true;
        }
        false
    }
    /// Something asked for is still to be done.
    pub fn waiting(&self) -> bool {
        self.waiting
    }
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Opens a file with the program Windows (or the desktop) uses for it.
pub fn open_with_default(p: &Path) -> Result<(), String> {
    #[cfg(windows)]
    let r = crate::console::quiet(std::process::Command::new("cmd").args(["/C", "start", ""]).arg(p)).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(p).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(p).spawn();
    r.map(|_| ()).map_err(|e| e.to_string())
}

pub fn file_type(name: &str, is_dir: bool) -> String {
    if is_dir {
        return t("ftp.local.type_folder").into();
    }
    match name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() => tf("ftp.local.type_ext", &[("ext", &ext.to_uppercase())]),
        _ => t("ftp.local.type_file").into(),
    }
}

pub fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{} {}", fmt_decimal(v, 1), U[i])
    }
}

pub fn exact_size(b: u64) -> String {
    let s = b.to_string();
    let sep = if crate::i18n::lang() == crate::i18n::Lang::De { '.' } else { ',' };
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

pub fn fmt_time(t: Option<i64>) -> String {
    use chrono::TimeZone;
    match t.and_then(|s| chrono::Local.timestamp_opt(s, 0).single()) {
        Some(d) => crate::i18n::fmt_datetime(&d, false),
        None => String::new(),
    }
}

/// Creates an empty file `name` in `dir`; an existing file is left alone (error).
pub fn create_file(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let p = child(dir, name);
    std::fs::OpenOptions::new().write(true).create_new(true).open(&p)?;
    Ok(p)
}

/// Rename inside `dir`. Never replaces another file or folder, and the new name is a name,
/// not a path: with a separator in it the entry would move somewhere else.
pub fn rename(dir: &Path, old: &str, new: &str) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    if new.contains('/') || new.contains('\\') || new == "." || new == ".." {
        return Err(Error::new(ErrorKind::InvalidInput, t("ftp.err.rename_name")));
    }
    let (from, to) = (child(dir, old), child(dir, new));
    // only another capitalisation of the same entry may "exist" already
    if to.exists() && !old.eq_ignore_ascii_case(new) {
        return Err(Error::new(ErrorKind::AlreadyExists, tf("ftp.err.rename_exists", &[("name", &new)])));
    }
    std::fs::rename(from, to)
}

/// Moves entries of `dir` into `target`, one result per name. Never replaces an entry of the
/// same name (whatever its case), and never moves a folder into itself.
pub fn move_into(dir: &Path, names: &[String], target: &Path) -> Vec<(String, std::io::Result<()>)> {
    use std::io::{Error, ErrorKind};
    // a target that cannot be read is no target: what is in it is unknown, and a rename replaces
    let there: Vec<String> = match std::fs::read_dir(target) {
        Ok(rd) => rd.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect(),
        Err(e) => return names.iter().map(|n| (n.clone(), Err(Error::new(e.kind(), format!("{}: {e}", target.display()))))).collect(),
    };
    names
        .iter()
        .map(|name| {
            let from = child(dir, name);
            let r = if target == dir || target.starts_with(&from) {
                Err(Error::new(ErrorKind::InvalidInput, t("ftp.err.move_into_itself")))
            } else if there.contains(&name.to_lowercase()) {
                Err(Error::new(ErrorKind::AlreadyExists, tf("ftp.err.move_exists", &[("name", &name)])))
            } else {
                std::fs::rename(&from, target.join(name))
            };
            (name.clone(), r)
        })
        .collect()
}

/// A local folder as a path of the folder tree: "/" and the parts joined by "/". On Windows the
/// drives sit below an invisible "/" (`C:\Users` is "/C:/Users", a network share `\\srv\share` is
/// one part); elsewhere the path stays as it is.
pub fn tree_path(p: &Path) -> String {
    if !cfg!(windows) {
        let s = p.to_string_lossy().to_string();
        return if s.is_empty() { "/".into() } else { s };
    }
    let s = normalize(p).to_string_lossy().to_string();
    if s.is_empty() {
        return "/".into();
    }
    let (root, rest) = if let Some(unc) = s.strip_prefix("\\\\") {
        // the server and share together are the top part
        let mut it = unc.splitn(3, '\\');
        let (srv, share, rest) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
        (format!("\\\\{srv}\\{share}"), rest.to_string())
    } else {
        let (d, rest) = s.split_once('\\').unwrap_or((&s, ""));
        (d.to_string(), rest.to_string())
    };
    let mut out = format!("/{root}");
    for part in rest.split('\\').filter(|x| !x.is_empty()) {
        out.push('/');
        out.push_str(part);
    }
    out
}

/// The local folder of a tree path (see `tree_path`).
pub fn from_tree_path(s: &str) -> PathBuf {
    if !cfg!(windows) {
        return PathBuf::from(s);
    }
    let mut parts = s.split('/').filter(|x| !x.is_empty());
    let Some(root) = parts.next() else { return PathBuf::new() };
    let rest: Vec<&str> = parts.collect();
    let root = if root.ends_with(':') { format!("{root}\\") } else { root.to_string() };
    if rest.is_empty() {
        return PathBuf::from(root);
    }
    let sep = if root.ends_with('\\') { "" } else { "\\" };
    PathBuf::from(format!("{root}{sep}{}", rest.join("\\")))
}

/// Only the folders in `dir`, by name (for the tree: no sizes or times are read).
pub fn subdirs(dir: &Path) -> Result<Vec<Entry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|f| f.is_dir()))
        .map(|e| Entry { name: e.file_name().to_string_lossy().to_string(), is_dir: true, ..Default::default() })
        .collect())
}

/// The top of the local tree: the drives (Windows) as tree entries, or nothing ("/" is the root).
pub fn tree_roots() -> Vec<Entry> {
    if !cfg!(windows) {
        return vec![];
    }
    drives().into_iter().map(|e| Entry { name: e.name.trim_end_matches('\\').to_string(), is_dir: true, ..Default::default() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdirs_lists_only_folders() {
        let d = scratch("subdirs");
        std::fs::create_dir_all(d.join("x")).unwrap();
        std::fs::write(d.join("f.txt"), "x").unwrap();
        let names: Vec<String> = subdirs(&d).unwrap().into_iter().map(|e| e.name).collect();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(names, ["x"]);
    }

    #[test]
    fn local_folders_map_to_tree_paths_and_back() {
        if cfg!(windows) {
            for (p, t) in [("C:\\Users\\demo", "/C:/Users/demo"), ("C:\\", "/C:"), ("\\\\srv\\share\\x", "/\\\\srv\\share/x"), ("", "/")] {
                assert_eq!(tree_path(Path::new(p)), t, "{p}");
                assert_eq!(from_tree_path(t), PathBuf::from(p), "{t}");
            }
            assert!(tree_roots().iter().all(|e| e.is_dir && !e.name.contains(['/', '\\']) && e.name.ends_with(':')));
        } else {
            assert_eq!(tree_path(Path::new("/home/demo")), "/home/demo");
            assert_eq!(from_tree_path("/home/demo"), PathBuf::from("/home/demo"));
            assert_eq!(tree_path(Path::new("/")), "/");
        }
    }

    #[test]
    fn move_into_moves_files_and_folders() {
        let d = scratch("move-ok");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        std::fs::create_dir_all(d.join("sub/inner")).unwrap();
        std::fs::create_dir_all(d.join("dst")).unwrap();
        let r = move_into(&d, &["a.txt".into(), "sub".into()], &d.join("dst"));
        assert!(r.iter().all(|(_, r)| r.is_ok()), "{r:?}");
        assert!(d.join("dst/a.txt").is_file() && d.join("dst/sub/inner").is_dir());
        assert!(!d.join("a.txt").exists() && !d.join("sub").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn move_into_never_replaces() {
        let d = scratch("move-clash");
        std::fs::create_dir_all(d.join("dst")).unwrap();
        std::fs::write(d.join("dst/A.txt"), "old").unwrap();
        std::fs::write(d.join("a.txt"), "new").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        let r = move_into(&d, &["a.txt".into(), "b.txt".into()], &d.join("dst"));
        assert_eq!(r[0].1.as_ref().unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert!(r[1].1.is_ok());
        assert_eq!(std::fs::read_to_string(d.join("dst/A.txt")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn move_into_refuses_a_folder_into_itself() {
        let d = scratch("move-self");
        std::fs::create_dir_all(d.join("x/y")).unwrap();
        let r = move_into(&d, &["x".into()], &d.join("x/y"));
        assert_eq!(r[0].1.as_ref().unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        let r = move_into(&d, &["x".into()], &d);
        assert_eq!(r[0].1.as_ref().unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert!(d.join("x/y").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_throttle_does_it_at_once_and_then_once_per_pause() {
        use std::time::{Duration, Instant};
        let every = Duration::from_millis(500);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut t = Throttle::default();
        assert!(!t.due(at(0), false, every));
        // the first request is served at once
        assert!(t.due(at(10), true, every));
        // more of them inside the pause wait
        assert!(!t.due(at(100), true, every));
        assert!(!t.due(at(300), true, every));
        assert!(t.waiting());
        // and are served together when it is over, without being asked again
        assert!(!t.due(at(400), false, every));
        assert!(t.due(at(520), false, every));
        assert!(!t.waiting());
        assert!(!t.due(at(2000), false, every));
    }

    #[test]
    fn two_server_files_of_one_name_get_separate_copies() {
        let root = Path::new("root");
        let a = temp_copy(root, 3, "/etc/nginx", "default.conf");
        let b = temp_copy(root, 3, "/etc/apache", "default.conf");
        assert_ne!(a, b);
        // the same file again reuses its place, and the copy keeps its name for the editor's title
        assert_eq!(a, temp_copy(root, 3, "/etc/nginx", "default.conf"));
        assert_eq!(a.file_name().unwrap(), "default.conf");
        assert!(a.starts_with(root.join("tab3")));
    }

    #[test]
    fn old_copies_are_swept_and_fresh_ones_stay() {
        let base = std::env::temp_dir().join(format!("oc-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("111/tab1")).unwrap();
        std::fs::write(base.join("111/tab1/a.txt"), b"x").unwrap();
        sweep_temp(&base, std::time::Duration::from_secs(3600));
        assert!(base.join("111/tab1/a.txt").exists());
        sweep_temp(&base, std::time::Duration::ZERO);
        assert!(!base.join("111").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oconn-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_rename_never_replaces_another_file() {
        let d = scratch("rename");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        let e = rename(&d, "a.txt", "b.txt").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "b");
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "a");
        rename(&d, "a.txt", "c.txt").unwrap();
        assert!(d.join("c.txt").is_file() && !d.join("a.txt").exists());
        rename(&d, "c.txt", "C.txt").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_rename_stays_in_its_folder() {
        let d = scratch("rename-sep");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        assert!(rename(&d, "a.txt", "sub/a.txt").is_err());
        assert!(rename(&d, "a.txt", "sub\\a.txt").is_err());
        assert!(rename(&d, "a.txt", "..").is_err());
        assert!(d.join("a.txt").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_are_written_the_windows_way() {
        let n = |s: &str| normalize(Path::new(s)).display().to_string();
        assert_eq!(n("X:"), "X:\\");
        assert_eq!(n("x:"), "X:\\");
        assert_eq!(n("X:\\"), "X:\\");
        assert_eq!(n("C:/Users/demo/"), r"C:\Users\demo");
        assert_eq!(n(r"C:\Users\\demo\"), r"C:\Users\demo");
        assert_eq!(n(r"\\server\share\dir"), r"\\server\share\dir");
        assert_eq!(n(""), "", "the drive list stays the drive list");
        // a folder below a drive root
        assert_eq!(child(&normalize(Path::new("X:")), "ssh").display().to_string(), r"X:\ssh");
    }

    #[test]
    fn the_places_exist_and_the_home_folder_is_one() {
        let p = places();
        assert!(p.iter().all(|(_, d)| d.is_dir()));
        assert!(p.iter().any(|(_, d)| *d == home()));
        assert!(!drive_roots().is_empty());
    }

    #[test]
    fn a_new_file_is_empty_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("oc-newfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = create_file(&dir, "notiz.txt").unwrap();
        assert_eq!(std::fs::read(&p).unwrap().len(), 0);
        std::fs::write(&p, b"inhalt").unwrap();
        assert!(create_file(&dir, "notiz.txt").is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"inhalt");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Everything the app remembers between runs, saved as JSON in the user's config folder.

use serde::{Deserialize, Serialize};

use crate::session::Session;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// UI language: "system" (follows the operating system), "en" or "de".
    pub language: String,
    pub dark: bool,
    pub font_size: f32,
    pub shell: String,
    pub home_dir: String,
    pub term_type: String,
    pub cursor: String,
    pub scrollback: usize,
    pub paste_right_click: bool,
    pub copy_on_select: bool,
    pub warn_multiline_paste: bool,
    pub backspace_ctrl_h: bool,
    pub confirm_close: bool,
    /// Open the tabs of the last run again at start: "ask" (asked when closing), "always" or "never".
    pub reopen_sessions: String,
    /// The flight through stars behind the start page.
    pub home_animation: bool,
    /// A deliberately unfunny line under the name on the start page.
    pub home_quips: bool,
    pub ssh_keepalive: bool,
    /// Program for "Edit with external editor" (empty: the desktop's default program).
    /// Write the debug log (settings folder, debug.log).
    pub debug_log: bool,
    /// Remote control by `osulzer-connect ctl` and MCP clients: "off", "ask" or "allow".
    pub remote_mode: String,
    /// AI assistant: "openai" (any OpenAI-compatible API), "anthropic" or "claude_cli".
    pub ai_provider: String,
    pub ai_base_url: String,
    pub ai_model: String,
    /// Command that starts Claude Code for the "claude_cli" provider.
    pub ai_claude_cmd: String,
    /// Ask before the assistant runs a command in agent mode.
    pub ai_confirm: bool,
    /// How many terminal lines the assistant sees.
    pub ai_context_lines: usize,
    /// Most commands the agent runs for one request.
    pub ai_max_steps: u32,
    pub remote_monitoring: bool,
    /// Save session passwords: "Always", "Never" or "Ask".
    pub save_passwords: String,
    /// When to ask for the master password: "startup" or "needed".
    pub master_prompt: String,
    /// Write a backup of sessions, settings and the password vault when the app closes.
    pub backup_on_exit: bool,
    /// Folder for backups (empty: the settings folder's "backups").
    pub backup_dir: String,
    /// How many backups to keep (older ones are removed).
    pub backup_keep: u32,
    /// Settings format revision (older saved settings are updated on start).
    #[serde(default)]
    pub settings_rev: u32,
    pub default_login: String,
    pub log_dir: String,
    pub log_output: bool,
    pub sidebar_right: bool,
    pub show_sidebar: bool,
    pub show_menu: bool,
    pub show_buttons: bool,
    pub button_captions: bool,
    pub show_tab_numbers: bool,
    pub show_close_button: bool,
    pub sidebar_width: f32,
    /// The filter chip above the session list: "all", "ssh", "files", "ftp" or "sftp".
    pub session_filter: String,
    /// What new SSH tabs with a file view show: "terminal" or "both".
    pub ssh_default_view: String,
    // File transfer (FTP/FTPS/SFTP)
    pub ftp_transfers_per_tab: u32,
    /// Connections to one server, all tabs together (0 = no limit).
    pub ftp_max_connections: u32,
    /// KiB/s, 0 = unlimited.
    pub ftp_speed_down: u32,
    pub ftp_speed_up: u32,
    /// What to do when the target exists: an `ExistsAction` name ("Ask", "Overwrite", ...).
    pub ftp_exists_download: String,
    pub ftp_exists_upload: String,
    pub ftp_show_hidden: bool,
    pub ftp_clear_successful: bool,
    /// The sound when a file tab's transfers are done: "off", a tone of `sound::TONES`, or "file".
    pub ftp_done_sound: String,
    /// The sound file for "file".
    pub ftp_done_sound_file: String,
    pub ftp_timeout_secs: u64,
    pub ftp_reconnect_count: u32,
    pub ftp_reconnect_delay_secs: u64,
    /// Ask GitHub once a day for a new version.
    pub update_check: bool,
    /// When that was last done (Unix seconds).
    pub last_update_check: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "system".into(),
            dark: false,
            font_size: crate::settingsui::FONT_DEFAULT,
            shell: String::new(),
            home_dir: String::new(),
            term_type: "xterm-256color".into(),
            cursor: "Block".into(),
            scrollback: 6000,
            paste_right_click: true,
            copy_on_select: true,
            warn_multiline_paste: true,
            backspace_ctrl_h: false,
            confirm_close: true,
            reopen_sessions: "ask".into(),
            home_animation: true,
            home_quips: true,
            ssh_keepalive: true,
            debug_log: false,
            remote_mode: "off".into(),
            ai_provider: "openai".into(),
            ai_base_url: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_claude_cmd: "claude".into(),
            ai_confirm: true,
            ai_context_lines: 120,
            ai_max_steps: 8,
            remote_monitoring: true,
            save_passwords: "Ask".into(),
            master_prompt: "startup".into(),
            backup_on_exit: false,
            backup_dir: String::new(),
            backup_keep: 10,
            settings_rev: 3,
            default_login: String::new(),
            log_dir: String::new(),
            log_output: false,
            sidebar_right: false,
            show_sidebar: true,
            show_menu: true,
            show_buttons: true,
            button_captions: true,
            show_tab_numbers: false,
            show_close_button: true,
            sidebar_width: 240.0,
            session_filter: "all".into(),
            ssh_default_view: "terminal".into(),
            ftp_transfers_per_tab: 2,
            ftp_max_connections: 0,
            ftp_speed_down: 0,
            ftp_speed_up: 0,
            ftp_exists_download: "Ask".into(),
            ftp_exists_upload: "Ask".into(),
            ftp_show_hidden: true,
            ftp_clear_successful: false,
            ftp_done_sound: "chime".into(),
            ftp_done_sound_file: String::new(),
            ftp_timeout_secs: 20,
            ftp_reconnect_count: 2,
            ftp_reconnect_delay_secs: 5,
            update_check: true,
            last_update_check: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Macro {
    pub name: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TunnelKind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Tunnel {
    pub name: String,
    pub kind: TunnelKind,
    pub listen_port: u16,
    pub ssh_host: String,
    pub ssh_port: u16,
    pub ssh_user: String,
    pub dest_host: String,
    pub dest_port: u16,
    pub autostart: bool,
}

impl Default for Tunnel {
    fn default() -> Self {
        Tunnel { name: "New tunnel".into(), kind: TunnelKind::Local, listen_port: 8080, ssh_host: String::new(), ssh_port: 22, ssh_user: String::new(), dest_host: "localhost".into(), dest_port: 80, autostart: false }
    }
}

impl Tunnel {
    pub fn ssh_args(&self) -> Vec<String> {
        let mut a = vec!["-N".to_string(), "-o".into(), "ExitOnForwardFailure=yes".into(), "-o".into(), "ServerAliveInterval=30".into()];
        if self.ssh_port != 22 {
            a.extend(["-p".into(), self.ssh_port.to_string()]);
        }
        match self.kind {
            TunnelKind::Local => a.extend(["-L".into(), format!("{}:{}:{}", self.listen_port, self.dest_host, self.dest_port)]),
            TunnelKind::Remote => a.extend(["-R".into(), format!("{}:{}:{}", self.listen_port, self.dest_host, self.dest_port)]),
            TunnelKind::Dynamic => a.extend(["-D".into(), self.listen_port.to_string()]),
        }
        a.push(if self.ssh_user.is_empty() { self.ssh_host.clone() } else { format!("{}@{}", self.ssh_user, self.ssh_host) });
        a
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Store {
    #[serde(deserialize_with = "known_sessions")]
    pub sessions: Vec<Session>,
    /// Empty folders the person created in the session tree.
    pub folders: Vec<String>,
    /// Colors the person gave folders in the session tree, by folder path.
    pub folder_colors: std::collections::BTreeMap<String, [u8; 3]>,
    pub macros: Vec<Macro>,
    pub tunnels: Vec<Tunnel>,
    pub settings: Settings,
    /// Recently started sessions, newest first.
    #[serde(deserialize_with = "known_sessions")]
    pub recent: Vec<Session>,
    /// Tabs open when the app was last closed, to be connected again at the next start
    /// (empty when the person chose not to).
    #[serde(deserialize_with = "known_open_tabs")]
    pub reopen: Vec<OpenTab>,
    /// Which of `reopen` was the tab in front.
    pub reopen_active: usize,
    /// Team connections: what this computer shares and what it takes over.
    pub team: crate::team::TeamState,
}

/// A session list from the settings file without the sessions the app can no longer read, such as
/// the connection types it dropped (Telnet, Rsh, Xdmcp, Serial, Mosh). One such entry would
/// otherwise make the whole file unreadable, and the app would start without any sessions.
fn known_sessions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Session>, D::Error> {
    let raw: Vec<serde_json::Value> = Deserialize::deserialize(d)?;
    let all = raw.len();
    let known: Vec<Session> = raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    if known.len() < all {
        crate::dlog!("store", "{} of {all} stored sessions could not be read and are left out", all - known.len());
    }
    Ok(known)
}

/// A tab to connect again at start: its session and the folders its file view showed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct OpenTab {
    pub session: Session,
    /// Server folder of the file view (FTP, SFTP, the SFTP sidebar of an SSH tab); empty: none.
    pub remote_dir: String,
    /// Local folder of the file view; empty: none.
    pub local_dir: String,
}

/// Like `known_sessions`, for the tabs to open again.
fn known_open_tabs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<OpenTab>, D::Error> {
    let raw: Vec<serde_json::Value> = Deserialize::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// What closing the window asks.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ExitAsk {
    /// Nothing: close at once.
    None,
    /// "Close all tabs and exit?" as before.
    Plain,
    /// Whether to open the sessions again at the next start.
    Reopen,
}

/// The question when the window is closed: `reopen` is the setting, `restorable` the tabs with a
/// session, `open` the terminal and file tabs, `busy` the running transfers.
pub fn exit_question(reopen: &str, restorable: usize, open: usize, confirm_close: bool, busy: usize) -> ExitAsk {
    if reopen == "ask" && restorable > 0 {
        ExitAsk::Reopen
    } else if (open > 0 && confirm_close) || busy > 0 {
        ExitAsk::Plain
    } else {
        ExitAsk::None
    }
}

/// Settings folder name, and the one of the app's earlier name (copied over once).
const DIR_NAME: &str = "osulzer-connect";
const OLD_DIR_NAME: &str = "omniterm";

pub fn config_dir() -> std::path::PathBuf {
    // OSULZER_CONNECT_CONFIG_DIR picks another settings folder (portable use, tests).
    if let Some(d) = std::env::var_os("OSULZER_CONNECT_CONFIG_DIR") {
        return std::path::PathBuf::from(d);
    }
    // Tests never touch the person's real settings (keys, vault, control file).
    #[cfg(test)]
    return std::env::temp_dir().join(format!("osulzer-connect-test-config-{}", std::process::id()));
    #[cfg(not(test))]
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    #[cfg(not(test))]
    DIR.get_or_init(|| resolve_config_dir(&dirs::config_dir().unwrap_or_else(|| std::path::PathBuf::from(".")))).clone()
}

/// `base/osulzer-connect`; the first time, the old `base/omniterm` folder is copied there (it stays
/// as a backup). Each call copies into its own temporary folder that is renamed only when
/// complete, so parallel first starts (the window and `mcp` launched by an agent) never leave a
/// half folder that looks finished; whoever renames first wins, the others drop their copy.
/// If copying fails, the half copy is removed and this run keeps using the old folder.
pub fn resolve_config_dir(base: &std::path::Path) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    migrate_into(base, &format!("{DIR_NAME}.migrating-{}-{n}", std::process::id()))
}

fn migrate_into(base: &std::path::Path, tmp_name: &str) -> std::path::PathBuf {
    let new = base.join(DIR_NAME);
    let old = base.join(OLD_DIR_NAME);
    if new.exists() || !old.is_dir() {
        return new;
    }
    let tmp = base.join(tmp_name);
    let result = copy_dir(&old, &tmp, true).and_then(|_| std::fs::rename(&tmp, &new));
    if tmp.is_dir() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    match result {
        Ok(()) => new,
        // Another start finished the copy first: use its folder.
        Err(_) if new.is_dir() => new,
        Err(e) => {
            eprintln!("could not copy the settings from {} to {}: {e}", old.display(), new.display());
            old
        }
    }
}

/// What is not carried over to the new folder: logs, backups and debug logs can be large and
/// stay in the old folder; control.json belongs to a running old app.
const NOT_MIGRATED: [&str; 5] = ["logs", "backups", "debug.log", "debug.old.log", "control.json"];

fn copy_dir(from: &std::path::Path, to: &std::path::Path, top: bool) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if top && NOT_MIGRATED.iter().any(|n| e.file_name() == *n) {
            continue;
        }
        let target = to.join(e.file_name());
        // Links (and Windows junctions) are followed; a broken link is skipped.
        let meta = match std::fs::metadata(e.path()) {
            Ok(m) => m,
            Err(err) if e.file_type().map(|t| t.is_symlink()).unwrap_or(false) => {
                eprintln!("skipping broken link {}: {err}", e.path().display());
                continue;
            }
            Err(err) => return Err(err),
        };
        if meta.is_dir() {
            copy_dir(&e.path(), &target, false)?;
        } else {
            std::fs::copy(e.path(), &target)?;
        }
    }
    Ok(())
}

impl Store {
    /// True when `path` is `folder` itself or lies below it.
    fn in_folder(path: &str, folder: &str) -> bool {
        path == folder || path.strip_prefix(folder).is_some_and(|r| r.starts_with('/'))
    }

    /// Puts the sessions at these positions into `folder` ("" for none) and returns the positions
    /// of those that were somewhere else. A folder emptied this way stays in the tree.
    pub fn move_to_folder(&mut self, at: &[usize], folder: &str) -> Vec<usize> {
        let mut moved = Vec::new();
        for &i in at {
            let Some(s) = self.sessions.get_mut(i) else { continue };
            if s.folder == folder || moved.contains(&i) {
                continue;
            }
            let old = std::mem::replace(&mut s.folder, folder.to_string());
            if !old.is_empty() && !self.folders.contains(&old) {
                self.folders.push(old);
            }
            moved.push(i);
        }
        moved
    }

    /// Deletes the sessions at these positions (any order, repeats ignored) and returns them.
    pub fn remove_sessions(&mut self, at: &[usize]) -> Vec<Session> {
        let mut at: Vec<usize> = at.iter().copied().filter(|&i| i < self.sessions.len()).collect();
        at.sort_unstable();
        at.dedup();
        let mut gone: Vec<Session> = at.iter().rev().map(|&i| self.sessions.remove(i)).collect();
        gone.reverse();
        gone
    }

    /// Deletes a folder with its sub-folders and colors; its sessions move to the top level.
    pub fn remove_folder(&mut self, folder: &str) {
        self.folders.retain(|f| !Self::in_folder(f, folder));
        self.folder_colors.retain(|f, _| !Self::in_folder(f, folder));
        for s in self.sessions.iter_mut() {
            if Self::in_folder(&s.folder, folder) {
                s.folder.clear();
            }
        }
    }

    /// Number of sessions in `folder` and its sub-folders that match `filter`.
    #[cfg(test)]
    pub fn folder_count(&self, folder: &str, filter: &str) -> usize {
        self.folder_count_by(folder, |s| s.matches(filter))
    }
    /// Sessions in `folder` (and its sub-folders) that `show` lets through.
    #[cfg(test)]
    pub fn folder_count_by(&self, folder: &str, show: impl Fn(&Session) -> bool) -> usize {
        self.sessions.iter().filter(|s| Self::in_folder(&s.folder, folder) && show(s)).count()
    }

    /// Every folder there is, sorted: the ones made by hand, the ones sessions lie in, and the
    /// folders above those.
    pub fn folder_tree(&self) -> Vec<String> {
        let mut all: std::collections::BTreeSet<&str> = self.folders.iter().map(String::as_str).collect();
        all.extend(self.sessions.iter().map(|s| s.folder.as_str()).filter(|f| !f.is_empty()));
        for f in all.clone() {
            let mut p = f;
            while let Some((above, _)) = p.rsplit_once('/') {
                all.insert(above);
                p = above;
            }
        }
        all.into_iter().map(str::to_string).collect()
    }

    /// For every folder, how many sessions in it and its sub-folders `show` lets through, in
    /// one pass over the sessions (the sidebar asks for each folder, every frame).
    pub fn folder_counts(&self, show: impl Fn(&Session) -> bool) -> std::collections::HashMap<String, usize> {
        let mut counts = std::collections::HashMap::new();
        for s in self.sessions.iter().filter(|s| !s.folder.is_empty() && show(s)) {
            let mut f = s.folder.as_str();
            loop {
                match counts.get_mut(f) {
                    Some(n) => *n += 1,
                    None => drop(counts.insert(f.to_string(), 1)),
                }
                match f.rsplit_once('/') {
                    Some((parent, _)) => f = parent,
                    None => break,
                }
            }
        }
        counts
    }

    pub fn load() -> Store {
        let p = config_dir().join("state.json");
        std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<(), String> {
        self.save_in(&config_dir())
    }
    /// The save when the program ends. A screenshot run only shows things (it may be started with `--dark`
    /// or `--light`), so it never writes the person's settings.
    pub fn save_at_exit(&self, screenshot_run: bool) -> Result<(), String> {
        self.save_at_exit_in(&config_dir(), screenshot_run)
    }
    pub fn save_at_exit_in(&self, dir: &std::path::Path, screenshot_run: bool) -> Result<(), String> {
        if screenshot_run { Ok(()) } else { self.save_in(dir) }
    }
    pub fn save_in(&self, dir: &std::path::Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_whole(&dir.join("state.json"), &text, false)
    }
    pub fn add_recent(&mut self, s: &Session) {
        self.recent.retain(|r| r != s);
        self.recent.insert(0, s.clone());
        self.recent.truncate(12);
    }
}

/// Writes a file so that a crash never leaves half of it: into a temporary file beside it, then
/// renamed over the target. The temporary file carries the process and the time in its name, so
/// two programs writing the same file (the app and an agent's command) never share it.
/// `private` keeps the file to its owner where the system knows such rights.
pub fn write_whole(path: &std::path::Path, text: &str, private: bool) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.{}-{nanos}.tmp", std::process::id()));
    let written = std::fs::write(&tmp, text).and_then(|_| {
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = private;
        std::fs::rename(&tmp, path)
    });
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_written_whole_and_leaves_nothing_else_behind() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("oconn-write-whole-{nanos}"));
        let file = dir.join("deep").join("data.json");
        // the folder is made, an older file replaced
        write_whole(&file, "one", false).unwrap();
        write_whole(&file, "two", true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        let names: Vec<String> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["data.json"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // a target that cannot be replaced: the error comes back and no temporary file stays
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        assert!(write_whole(&blocked, "x", false).is_err());
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tmp")).collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_sessions_are_removed_at_once() {
        let mut st = Store::default();
        for n in ["a", "b", "c", "d", "e"] {
            st.sessions.push(Session { name: n.into(), ..Default::default() });
        }
        let gone = st.remove_sessions(&[3, 0, 3, 9]);
        let gone: Vec<&str> = gone.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(gone, vec!["a", "d"]);
        let left: Vec<&str> = st.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(left, vec!["b", "c", "e"]);
    }

    #[test]
    fn exit_save_is_a_no_op_in_a_screenshot_run() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("oconn-exit-save-{nanos}"));
        let mut store = Store::default();
        store.settings.dark = true;
        store.save_at_exit_in(&dir, true).unwrap();
        assert!(!dir.join("state.json").exists(), "a screenshot run must not write state.json");
        store.save_at_exit_in(&dir, false).unwrap();
        assert!(dir.join("state.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_with_ssh_browser_fields_load() {
        let s: Settings = serde_json::from_str(r#"{"sftp_browser":false,"auto_switch_sftp":true,"font_size":17.0,"dark":false}"#).unwrap();
        assert_eq!(s.font_size, 17.0);
        assert!(!s.dark);
        assert_eq!(s.ssh_default_view, "terminal");
    }

    #[test]
    fn the_folder_tree_names_every_folder_once_with_those_above() {
        let mut st = Store::default();
        st.folders = vec!["Empty".into(), "Work/Web".into()];
        st.sessions = vec![sess("Work/Web", "a"), sess("Work/Db/Old", "b"), sess("", "c"), sess("Home", "d"), sess("Home", "e")];
        assert_eq!(st.folder_tree(), ["Empty", "Home", "Work", "Work/Db", "Work/Db/Old", "Work/Web"]);
    }

    fn sess(folder: &str, host: &str) -> Session {
        Session { folder: folder.into(), host: host.into(), ..Default::default() }
    }

    fn tmp_base(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("osulzer-connect-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn tests_use_a_private_config_dir() {
        let d = config_dir();
        assert!(d.starts_with(std::env::temp_dir()), "{}", d.display());
    }

    #[test]
    fn migrates_old_folder() {
        let base = tmp_base("migrate");
        std::fs::create_dir_all(base.join("omniterm/keys")).unwrap();
        std::fs::write(base.join("omniterm/state.json"), "old").unwrap();
        std::fs::write(base.join("omniterm/keys/a"), "key").unwrap();
        let dir = resolve_config_dir(&base);
        assert_eq!(dir, base.join("osulzer-connect"));
        assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(dir.join("keys/a")).unwrap(), "key");
        assert!(base.join("omniterm/state.json").exists() && base.join("omniterm/keys/a").exists());
        assert!(!base.join("osulzer-connect.migrating").exists());
    }

    #[test]
    fn dropped_sessions_move_to_the_folder_and_only_the_moved_ones_are_named() {
        let mut st = Store::default();
        for (name, folder) in [("a", "X"), ("b", "Y"), ("c", "")] {
            st.sessions.push(Session { name: name.into(), folder: folder.into(), ..Session::default() });
        }
        assert_eq!(st.move_to_folder(&[0, 1, 2, 2, 9], "Y"), vec![0, 2], "b is there already, 9 does not exist");
        assert_eq!(st.sessions.iter().map(|s| s.folder.as_str()).collect::<Vec<_>>(), ["Y", "Y", "Y"]);
        assert_eq!(st.move_to_folder(&[1], ""), vec![1]);
        assert_eq!(st.sessions[1].folder, "");
    }

    #[test]
    fn keeps_existing_new_folder() {
        let base = tmp_base("keep");
        std::fs::create_dir_all(base.join("omniterm")).unwrap();
        std::fs::create_dir_all(base.join("osulzer-connect")).unwrap();
        std::fs::write(base.join("omniterm/state.json"), "old").unwrap();
        std::fs::write(base.join("osulzer-connect/state.json"), "new").unwrap();
        let dir = resolve_config_dir(&base);
        assert_eq!(std::fs::read_to_string(dir.join("state.json")).unwrap(), "new");
    }

    #[test]
    fn fresh_install() {
        let base = tmp_base("fresh");
        assert_eq!(resolve_config_dir(&base), base.join("osulzer-connect"));
        assert!(!base.join("osulzer-connect").exists() || std::fs::read_dir(base.join("osulzer-connect")).unwrap().next().is_none());
    }

    #[test]
    fn failed_copy_falls_back() {
        let base = tmp_base("fail");
        std::fs::create_dir_all(base.join("omniterm")).unwrap();
        std::fs::write(base.join("omniterm/state.json"), "old").unwrap();
        // A file where the temporary folder must go makes the copy fail.
        std::fs::write(base.join("blocked"), "x").unwrap();
        assert_eq!(migrate_into(&base, "blocked"), base.join("omniterm"));
        assert!(!base.join("osulzer-connect").exists());
    }

    #[test]
    fn skips_logs_backups_and_debug_files() {
        let base = tmp_base("skip");
        for d in ["omniterm/logs", "omniterm/backups/b1", "omniterm/keys"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in ["omniterm/state.json", "omniterm/passwords.vault", "omniterm/keys/k", "omniterm/logs/a.log", "omniterm/debug.log", "omniterm/debug.old.log", "omniterm/control.json"] {
            std::fs::write(base.join(f), "x").unwrap();
        }
        let dir = resolve_config_dir(&base);
        for f in ["state.json", "passwords.vault", "keys/k"] {
            assert!(dir.join(f).exists(), "{f} is copied");
        }
        for f in ["logs", "backups", "debug.log", "debug.old.log", "control.json"] {
            assert!(!dir.join(f).exists(), "{f} is left behind");
        }
    }

    #[test]
    fn two_first_starts_at_once_both_get_a_complete_folder() {
        let base = tmp_base("race");
        std::fs::create_dir_all(base.join("omniterm/keys")).unwrap();
        for i in 0..200 {
            std::fs::write(base.join(format!("omniterm/keys/k{i}")), "key").unwrap();
        }
        std::fs::write(base.join("omniterm/state.json"), "old").unwrap();
        std::fs::write(base.join("omniterm/passwords.vault"), "vault").unwrap();
        let handles: Vec<_> = (0..4).map(|_| {
            let b = base.clone();
            std::thread::spawn(move || resolve_config_dir(&b))
        }).collect();
        for h in handles {
            let dir = h.join().unwrap();
            assert!(dir == base.join("osulzer-connect") || dir == base.join("omniterm"));
        }
        let new = base.join("osulzer-connect");
        assert_eq!(std::fs::read_to_string(new.join("state.json")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(new.join("passwords.vault")).unwrap(), "vault");
        assert_eq!(std::fs::read_dir(new.join("keys")).unwrap().count(), 200);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_and_broken_links_skipped() {
        let base = tmp_base("links");
        std::fs::create_dir_all(base.join("elsewhere")).unwrap();
        std::fs::write(base.join("elsewhere/k"), "key").unwrap();
        std::fs::create_dir_all(base.join("omniterm")).unwrap();
        std::fs::write(base.join("omniterm/state.json"), "old").unwrap();
        std::os::unix::fs::symlink(base.join("elsewhere"), base.join("omniterm/keys")).unwrap();
        std::os::unix::fs::symlink(base.join("missing"), base.join("omniterm/broken")).unwrap();
        let dir = resolve_config_dir(&base);
        assert_eq!(dir, base.join("osulzer-connect"));
        assert_eq!(std::fs::read_to_string(dir.join("keys/k")).unwrap(), "key");
        assert!(!dir.join("broken").exists());
    }

    #[test]
    fn sessions_of_dropped_types_are_skipped_and_the_rest_loads() {
        let text = r#"{"sessions":[{"name":"a","kind":"Ssh","host":"h"},{"name":"t","kind":"Telnet","host":"h"},{"name":"s","kind":"Serial","device":"COM3","baud":9600}],
            "recent":[{"name":"m","kind":"Mosh","host":"h"}],"last_open":[{"name":"x","kind":"Xdmcp"},{"name":"f","kind":"Ftp","host":"h"}],"folders":["A"]}"#;
        let s: Store = serde_json::from_str(text).unwrap();
        assert_eq!(s.sessions.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(s.recent.is_empty());
        assert_eq!(s.folders, vec!["A".to_string()]);
    }

    #[test]
    fn reopen_entries_of_dropped_types_are_skipped() {
        let text = r#"{"reopen":[{"session":{"name":"x","kind":"Xdmcp"}},{"session":{"name":"f","kind":"Ftp","host":"h"},"remote_dir":"/www"}]}"#;
        let s: Store = serde_json::from_str(text).unwrap();
        assert_eq!(s.reopen.len(), 1);
        assert_eq!(s.reopen[0].session.name, "f");
        assert_eq!(s.reopen[0].remote_dir, "/www");
    }

    #[test]
    fn reopen_round_trips() {
        let mut s = Store::default();
        s.reopen = vec![OpenTab { session: Session { name: "a".into(), ..Default::default() }, remote_dir: "/r".into(), local_dir: "C:/l".into() }];
        s.reopen_active = 0;
        let back: Store = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.reopen, s.reopen);
    }

    #[test]
    fn exit_question_cases() {
        assert_eq!(Settings::default().reopen_sessions, "ask");
        assert_eq!(exit_question("ask", 2, 2, false, 0), ExitAsk::Reopen);
        assert_eq!(exit_question("ask", 0, 1, true, 0), ExitAsk::Plain);
        assert_eq!(exit_question("ask", 0, 0, false, 0), ExitAsk::None);
        assert_eq!(exit_question("always", 2, 2, false, 0), ExitAsk::None);
        assert_eq!(exit_question("never", 2, 2, true, 0), ExitAsk::Plain);
        assert_eq!(exit_question("never", 0, 0, false, 1), ExitAsk::Plain);
    }

    #[test]
    fn old_state_without_folder_colors_loads() {
        let s: Store = serde_json::from_str(r#"{"sessions":[],"folders":["A"]}"#).unwrap();
        assert!(s.folder_colors.is_empty());
        assert_eq!(s.folders, vec!["A".to_string()]);
    }

    #[test]
    fn remove_folder_respects_prefix() {
        let mut s = Store::default();
        s.folders = vec!["Bus".into(), "Bus/x".into(), "Business".into()];
        for f in ["Bus", "Bus/x", "Business"] {
            s.folder_colors.insert(f.into(), [1, 2, 3]);
        }
        s.sessions = vec![sess("Bus/x", "a.example"), sess("Business", "b.example")];
        s.remove_folder("Bus");
        assert_eq!(s.folders, vec!["Business".to_string()]);
        assert_eq!(s.folder_colors.keys().cloned().collect::<Vec<_>>(), vec!["Business".to_string()]);
        assert_eq!(s.sessions[0].folder, "");
        assert_eq!(s.sessions[1].folder, "Business");
    }

    #[test]
    fn folder_count_recursive_and_filtered() {
        let mut s = Store::default();
        s.sessions = vec![sess("A", "one.example"), sess("A/b", "two.example"), sess("C", "three.example"), sess("Ab", "four.example")];
        assert_eq!(s.folder_count("A", ""), 2);
        assert_eq!(s.folder_count("A", "two"), 1);
        assert_eq!(s.folder_count("A", "zzz-nomatch"), 0);
    }

    #[test]
    fn the_counts_of_all_folders_at_once_agree_with_counting_each() {
        let mut s = Store::default();
        s.sessions = vec![sess("A", "one.example"), sess("A/b", "two.example"), sess("A/b/c", "five.example"), sess("C", "three.example"), sess("Ab", "four.example"), sess("", "loose.example")];
        for filter in ["", "two", "example", "zzz-nomatch"] {
            let all = s.folder_counts(|x| x.matches(filter));
            for f in ["A", "A/b", "A/b/c", "C", "Ab", "nowhere"] {
                assert_eq!(all.get(f).copied().unwrap_or(0), s.folder_count(f, filter), "{f} with {filter:?}");
            }
            assert!(!all.contains_key(""), "sessions outside folders are not a folder");
        }
    }
}

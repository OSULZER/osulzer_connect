//! Main window: menu bar, button toolbar, sidebar, tab bar and the tab contents.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Child;

use egui::{Color32, Vec2};

use crate::session::{self, Kind, Launch, Session};
use crate::store::{Macro, Store, Tunnel};
use crate::term::{Palette, TermOptions, Terminal};
pub use crate::pwui::VaultDialog;

pub enum TabKind {
    Home,
    Term(Box<Terminal>),
    Files(Box<crate::ftp::view::FileTab>),
    Editor(Box<crate::editor::Editor>),
    /// The server's screen (RDP).
    Rdp(Box<crate::rdp::RdpTab>),
}

pub struct Tab {
    pub id: u64,
    pub title: String,
    pub custom_title: Option<String>,
    pub kind: TabKind,
    pub session: Option<Session>,
    pub color: Option<Color32>,
    pub monitor: Option<crate::monitor::Monitor>,
    /// The server overview card on an SSH terminal.
    pub overview: Overview,
    /// A connection problem explained in plain words, and whether the person closed it.
    pub hint: Option<crate::diag::Hint>,
    pub hint_closed: bool,
    pub detached: bool,
    /// Characters typed after a password prompt (to reuse the password for the file view).
    pub pw_capture: Option<String>,
    /// The file view (SFTP) of an SSH tab.
    pub files: Option<Box<crate::ftp::view::FileTab>>,
    /// What an SSH tab with a file view shows.
    pub view: TabView,
    /// "Both": the terminal's share of the height.
    pub both_split: f32,
    /// "Both": the file view was clicked last, so it gets the keyboard (not the terminal).
    pub files_focus: bool,
    /// The sidebar section open while this tab was active (brought back when it is again).
    pub side: Option<Side>,
}

/// Terminal / Files / Both: what an SSH tab with a file view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabView {
    Terminal,
    Files,
    Both,
}

impl TabView {
    /// The "default view of SSH tabs" setting: "both" or "terminal" (anything else).
    pub fn from_setting(v: &str) -> TabView {
        if v == "both" { TabView::Both } else { TabView::Terminal }
    }
}

impl Tab {
    pub fn new(id: u64, title: String, kind: TabKind, session: Option<Session>) -> Tab {
        Tab { id, title, custom_title: None, kind, session, color: None, monitor: None, overview: Overview::Waiting, hint: None, hint_closed: false, detached: false, pw_capture: None, files: None, view: TabView::Terminal, both_split: 0.45, files_focus: false, side: None }
    }

    /// The tab's file view: a file tab's own, or the one attached to an SSH tab.
    pub fn file_tab(&self) -> Option<&crate::ftp::view::FileTab> {
        match &self.kind {
            TabKind::Files(f) => Some(f),
            _ => self.files.as_deref(),
        }
    }
    pub fn file_tab_mut(&mut self) -> Option<&mut crate::ftp::view::FileTab> {
        match &mut self.kind {
            TabKind::Files(f) => Some(f),
            _ => self.files.as_deref_mut(),
        }
    }
    /// The terminal takes the keyboard (not when the file view is shown, or clicked last in "Both").
    pub fn terminal_gets_keys(&self) -> bool {
        !self.has_switch() || match self.view {
            TabView::Terminal => true,
            TabView::Files => false,
            TabView::Both => !self.files_focus,
        }
    }

    /// An SSH tab with a file view shows the Terminal / Files / Both switch.
    pub fn has_switch(&self) -> bool {
        self.files.is_some() && !matches!(self.kind, TabKind::Files(_))
    }

    /// Closing it would lose something (unsaved text, running transfers): ask first.
    pub fn must_ask_before_closing(&self) -> bool {
        match &self.kind {
            TabKind::Editor(e) => e.modified(),
            _ => self.file_tab().is_some_and(|f| f.busy()),
        }
    }

    pub fn label(&self) -> String {
        if let Some(t) = &self.custom_title {
            return t.clone();
        }
        match &self.kind {
            TabKind::Home => crate::i18n::t("app.tab.home").into(),
            TabKind::Term(t) => {
                if let Some(s) = &self.session {
                    if s.lock_title || t.title.is_empty() {
                        return self.title.clone();
                    }
                }
                if t.title.is_empty() { self.title.clone() } else { t.title.clone() }
            }
            TabKind::Files(_) | TabKind::Rdp(_) => self.title.clone(),
            TabKind::Editor(e) => format!("{}{}", if e.modified() { "● " } else { "" }, e.title),
        }
    }
    pub fn term(&mut self) -> Option<&mut Terminal> {
        match &mut self.kind {
            TabKind::Term(t) => Some(t),
            _ => None,
        }
    }
}

/// The server overview card shown on an SSH terminal right after login.
#[derive(Clone, Copy, PartialEq)]
pub enum Overview {
    /// Waiting for the first complete figures.
    Waiting,
    /// Shown until this moment (it stays while the pointer is on it).
    Until(std::time::Instant),
    Closed,
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Side {
    Sessions,
    Macros,
    Tabs,
    Log,
    /// The server files of the active tab's file view.
    Sftp,
}

/// The sidebar section when a tab becomes the active one: the one it had, else the open one,
/// except SFTP for a tab without a file view (then Sessions).
/// The local terminals the "+" after the tabs offers. What is installed is looked up once: a
/// search of the whole PATH per frame is felt on long or network paths.
pub fn new_tab_choices() -> Vec<Session> {
    static HAS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let has = HAS.get_or_init(|| ["pwsh", "bash", "zsh", "fish"].into_iter().filter(|p| crate::session::which(p).is_some()).collect());
    crate::session::local_shells(cfg!(windows), &|p| has.contains(&p), &crate::session::wsl_systems(), &std::env::var("SHELL").unwrap_or_default())
}

pub fn side_for_tab(remembered: Option<Side>, current: Side, has_files: bool) -> Side {
    match remembered.unwrap_or(current) {
        Side::Sftp if !has_files => Side::Sessions,
        s => s,
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum Split {
    Single,
    Vertical,
    Horizontal,
    Four,
}

/// A tunnel's background ssh and what it wrote to stderr so far (the last few KB).
pub struct TunnelProc {
    pub child: Child,
    pub err: std::sync::Arc<std::sync::Mutex<String>>,
}

pub enum Action {
    Open(Session),
    NewLocal,
    Close(u64),
    CloseOthers(u64),
    CloseLeft(u64),
    CloseRight(u64),
    CloseAll,
    Duplicate(u64),
    Restart(u64),
    EditSession(Option<usize>, Option<Kind>),
    /// Delete these sessions (asked before).
    DeleteSessions(Vec<usize>),
    DuplicateSession(usize),
    ImportSshConfig,
    ImportFileZilla,
    DesktopShortcut(usize),
    SaveOutput(u64),
    ClearScrollback(u64),
    PlayMacro(usize),
    ToggleRecord,
    StartTunnel(usize),
    StopTunnel(usize),
    TunnelInTerminal(usize),
    Detach(u64, bool),
    Exit,
    OpenEditor(PathBuf, Option<(crate::editor::RemoteHandle, String)>, String),
    OpenLocalEditor,
    ForceClose(u64),
}

#[derive(Default)]
pub struct Windows {
    pub settings: bool,
    pub tunnels: bool,
    pub shortcuts: bool,
    pub about: bool,
    pub find: bool,
    pub confirm_exit: bool,
    /// The question before all settings go back to their defaults.
    pub confirm_reset: bool,
    /// The first question about resetting was answered with yes: the second one shows.
    pub confirm_reset_sure: bool,
    pub passwords: bool,
    /// The question for a new folder: the folder it goes into ("" for none) and its name.
    pub new_folder: Option<(String, String)>,
    /// The question before deleting sessions: their positions in the list.
    pub delete_sessions: Option<Vec<usize>>,
    pub rename_tab: Option<(u64, String)>,
    pub macro_name: Option<String>,
    pub tab_color: Option<(u64, Color32)>,
    /// Folder whose custom color is being picked.
    pub folder_color: Option<(String, Color32)>,
    pub error: Option<String>,
    pub confirm_close_editor: Option<u64>,
    /// A file tab with transfers still running, waiting for "close anyway?".
    pub confirm_close_files: Option<u64>,
}

/// The macros (recording what is typed and playing it back) are switched off for now: nothing
/// in the window leads to them while this is false.
pub const MACROS: bool = false;
/// MultiExec (typing into all terminals at once) is switched off for now, like the macros.
pub const MULTIEXEC: bool = false;
/// The SSH tunnels are switched off for now: nothing leads to their window, and saved tunnels
/// do not start with the app, as nobody could see or stop them.
pub const TUNNELS: bool = false;

pub struct Editor {
    pub index: Option<usize>,
    pub s: Session,
    /// The session as it was when the editor opened (what its access key grants refer to).
    pub orig: Option<Session>,
    /// A password typed in the window; it goes to the password manager when the connection is saved.
    pub password: zeroize::Zeroizing<String>,
}

impl Editor {
    pub fn open(index: Option<usize>, s: Session) -> Editor {
        let orig = index.map(|_| s.clone());
        Editor { index, s, orig, password: Default::default() }
    }
}

pub struct App {
    pub store: Store,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    pub side: Side,
    /// Marked sessions in the sidebar list, and the order the list showed them last frame.
    pub marks: crate::marks::Marks,
    pub marks_order: Vec<usize>,
    /// This frame: the order rows were drawn.
    pub marks_seen: Vec<usize>,
    /// Sessions being dragged in the list (their positions); empty when none are.
    pub drag_sessions: Vec<usize>,
    /// The row clicked last in the session list and when (a second, slow click renames it).
    pub row_click: Option<(usize, f64)>,
    /// The session whose name is typed in its row: position, the text, and whether the field
    /// still has to get the keyboard.
    pub rename_session: Option<(usize, String, bool)>,
    /// The folder under the pointer while sessions are dragged, found anew every frame.
    pub drop_folder: Option<String>,
    /// Per folder, the sessions the list filter shows in it and below it (built once a frame).
    pub list_counts: HashMap<String, usize>,
    /// The session list was clicked last (Delete deletes the marked ones, the terminal waits);
    /// cleared by a press anywhere else, by opening a session, or when the list is not shown.
    pub marks_active: bool,
    /// The SFTP sidebar list was clicked last: its keys (F5, Delete, Enter, arrows ...) go to it, the
    /// terminal waits; cleared by a press anywhere else or when the SFTP section is not shown.
    pub sftp_side_active: bool,
    /// The tab that was active last frame (its sidebar section is saved and brought back).
    pub side_tab: u64,
    pub split: Split,
    pub multiexec: bool,
    pub filter: String,
    pub editor: Option<Editor>,
    pub log: Vec<String>,
    pub actions: Vec<Action>,
    pub clipboard: Option<arboard::Clipboard>,
    /// Passwords known in this run, by "user@host:port" (typed, or from the unlocked vault).
    pub passwords: HashMap<String, String>,
    /// The password vault, once unlocked with the master password.
    pub vault: Option<crate::vault::Vault>,
    pub vault_dialog: Option<VaultDialog>,
    /// Settings page "Agents": access keys.
    pub agents_ui: crate::agentui::AgentsUi,
    /// Passwords typed at a login prompt, waiting to see whether the login worked.
    pub pending_pw: Vec<(u64, Session, String, std::time::Instant)>,
    /// Imported passwords waiting for the vault to be open.
    pub pending_vault: Vec<crate::importui::Pending>,
    /// "Do you want to save this password?"
    pub save_prompt: Option<(crate::vault::PwEntry, bool)>,
    pub pw_show: bool,
    pub pw_tab: u8,
    pub pw_selected: Option<usize>,
    pub cred_edit: Option<(Option<usize>, crate::vault::Credential)>,
    pub vault_declined: bool,
    /// The full-window unlock screen at start.
    pub lock_screen: bool,
    /// Team connections: the settings forms and the sync.
    pub team_ui: crate::teamui::TeamUi,
    /// AI assistant: one conversation per terminal tab.
    pub chats: HashMap<u64, crate::ai::Chat>,
    pub ai_open: bool,
    /// API key for the AI service (kept in the password vault when it is unlocked).
    pub ai_key: String,
    pub ctx: Option<egui::Context>,
    /// Remote control (control port, approvals, waits).
    pub remote: crate::remote::Remote,
    /// Remote control mode for this run only (`--remote-control ask|allow`), not saved.
    pub remote_override: Option<String>,
    pub lock_pw: String,
    pub lock_error: String,
    applied_dark: Option<bool>,
    backup_done: bool,
    last_snapshot: std::time::Instant,
    last_hint_check: std::time::Instant,
    pub pw_action: Option<crate::pwui::PwAction>,
    pub win: Windows,
    pub tunnel_procs: HashMap<usize, TunnelProc>,
    pub tunnel_edit: Option<(Option<usize>, Tunnel)>,
    pub tunnel_errors: HashMap<usize, String>,
    pub recording: Option<String>,
    pub screenshot: Option<PathBuf>,
    /// The window was sized to the screen at the start (once per run).
    window_sized: bool,
    frames: u32,
    shot_requested: bool,
    pub find_text: String,
    pub find_case: bool,
    pub fullscreen: bool,
    pub compact: bool,
    pub dirty: bool,
    /// When the changed store is written: a moment after the first change, so a slider being
    /// dragged or a field being typed in writes the file once, not on every frame.
    save_at: Option<std::time::Instant>,
    pub exit_ok: bool,
    /// The answer of the exit window to "open these sessions again at the next start?" (None: not asked).
    pub exit_reopen: Option<bool>,
    /// The tabs of the last run are still to be opened (once the lock screen is gone).
    reopen_pending: bool,
    /// What all file tabs share: connection budgets, accepted keys, learned values, settings.
    pub ftp: std::sync::Arc<crate::ftp::session::Globals>,
    /// When ftp.json was last checked for changes to save.
    pub ftp_saved_at: std::time::Instant,
    /// The file transfer settings last handed to `ftp` (to notice changes).
    ftp_settings: String,
    ftp_settings_at: std::time::Instant,
    /// The update check, download and restart.
    pub update: crate::updateui::Updater,
}

/// The tabs to keep for the next start: `setting` is "ask", "always" or "never", `answer` the
/// exit window's (None when it did not ask).
fn reopen_list(setting: &str, answer: Option<bool>, tabs: Vec<crate::store::OpenTab>) -> Vec<crate::store::OpenTab> {
    if answer.unwrap_or(setting == "always") { tabs } else { Vec::new() }
}

/// The stored tabs after this exit: while the last run's tabs have not come back yet (closed at
/// the master password question), nothing is open and the stored ones stay.
fn reopen_at_exit(pending: bool, stored: Vec<crate::store::OpenTab>, now: Vec<crate::store::OpenTab>) -> Vec<crate::store::OpenTab> {
    if pending { stored } else { now }
}

/// Whether this start brings the last run's tabs back: not when it was started to open one
/// session (a shortcut, `--session` or `--local`).
fn reopen_due(stored: bool, setting: &str, opens_a_session: bool) -> bool {
    stored && setting != "never" && !opens_a_session
}

/// What to do about the tabs of the last run in this frame.
#[derive(Debug, PartialEq, Eq)]
enum ReopenStep {
    /// Nothing yet (or nothing at all): not due, the lock screen or the vault window is up.
    Wait,
    /// Ask for the master password first: the tabs need saved passwords.
    AskVault,
    Open,
}

fn reopen_step(pending: bool, lock_screen: bool, vault_window: bool, needs_vault: bool) -> ReopenStep {
    if !pending || lock_screen || vault_window {
        ReopenStep::Wait
    } else if needs_vault {
        ReopenStep::AskVault
    } else {
        ReopenStep::Open
    }
}

/// Whether a tab's session comes back at the next start: an unnamed local terminal is no stored session.
pub fn reopens(s: &Session) -> bool {
    !(s.kind == Kind::Shell && s.name.is_empty())
}

/// An update's restart brings the tabs back unless the setting says never.
pub fn update_restart_reopens(setting: &str) -> bool {
    setting != "never"
}

pub fn session_key(s: &Session) -> String {
    format!("{}@{}:{}", s.user, s.host, s.port)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>, open: Option<String>) -> Self {
        let store = Store::load();
        // A language given with --lang (checking aid) wins over the saved one for this run.
        crate::i18n::apply_setting(&std::env::var("OSULZER_CONNECT_LANG").unwrap_or_else(|_| store.settings.language.clone()));
        let mut fonts = egui::FontDefinitions::default();
        // Prefer the system's DejaVu Sans Mono for the terminal when it is there (Linux).
        for p in ["/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono.ttf", "/usr/share/fonts/dejavu/DejaVuSansMono.ttf", "C:\\Windows\\Fonts\\consola.ttf"] {
            if let Ok(bytes) = std::fs::read(p) {
                fonts.font_data.insert("termfont".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
                if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                    f.insert(0, "termfont".into());
                }
                break;
            }
        }
        // Last in line for the terminal: a font with many symbols (⚕, ❯, arrows, shapes) that neither the
        // terminal font nor egui's own fonts have; else they show as an empty box.
        for p in ["C:\\Windows\\Fonts\\seguisym.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/dejavu/DejaVuSans.ttf"] {
            if let Ok(bytes) = std::fs::read(p) {
                fonts.font_data.insert("termsymbols".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
                if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                    f.push("termsymbols".into());
                }
                break;
            }
        }
        crate::theme::install_fonts(&mut fonts);
        cc.egui_ctx.set_fonts(fonts);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let store_settings = store.settings.clone();
        let mut app = App {
            store,
            tabs: vec![Tab::new(0, "Home".into(), TabKind::Home, None)],
            active: 0,
            next_id: 1,
            side: Side::Sessions,
            marks: Default::default(),
            marks_order: Vec::new(),
            marks_seen: Vec::new(),
            drag_sessions: Vec::new(),
            row_click: None,
            rename_session: None,
            drop_folder: None,
            list_counts: HashMap::new(),
            marks_active: false,
            sftp_side_active: false,
            side_tab: 0,
            split: Split::Single,
            multiexec: false,
            filter: String::new(),
            editor: None,
            log: Vec::new(),
            actions: Vec::new(),
            clipboard: arboard::Clipboard::new().ok(),
            passwords: HashMap::new(),
            vault: None,
            vault_dialog: None,
            agents_ui: Default::default(),
            pending_pw: Vec::new(),
            pending_vault: Vec::new(),
            save_prompt: None,
            pw_show: false,
            pw_tab: 0,
            pw_selected: None,
            cred_edit: None,
            vault_declined: false,
            lock_screen: false,
            team_ui: Default::default(),
            chats: HashMap::new(),
            ai_open: false,
            ai_key: String::new(),
            ctx: None,
            remote: Default::default(),
            remote_override: std::env::args().collect::<Vec<_>>().windows(2).find(|w| w[0] == "--remote-control").map(|w| w[1].clone()),
            lock_pw: String::new(),
            lock_error: String::new(),
            applied_dark: None,
            backup_done: false,
            last_snapshot: std::time::Instant::now(),
            last_hint_check: std::time::Instant::now(),
            pw_action: None,
            win: Windows::default(),
            tunnel_procs: HashMap::new(),
            tunnel_edit: None,
            tunnel_errors: HashMap::new(),
            recording: None,
            window_sized: screenshot.is_some(),
            screenshot,
            frames: 0,
            shot_requested: false,
            find_text: String::new(),
            find_case: false,
            fullscreen: false,
            compact: false,
            dirty: false,
            save_at: None,
            exit_ok: false,
            exit_reopen: None,
            reopen_pending: false,
            ftp: crate::ftp::session::Globals::new(cc.egui_ctx.clone(), crate::ftp::convert::core_settings(&store_settings), &crate::ftp::state::FtpState::load()),
            ftp_saved_at: std::time::Instant::now(),
            ftp_settings: String::new(),
            ftp_settings_at: std::time::Instant::now() - std::time::Duration::from_secs(1),
            update: Default::default(),
        };
        app.log("Application started".into());
        if app.screenshot.is_none() {
            crate::ftp::local::clear_temp_copies();
        }
        // Settings saved by older versions: selecting copies, right click pastes
        // (Ctrl or Shift + right click opens the menu).
        if app.store.settings.debug_log {
            crate::debuglog::set_enabled(true);
        }
        if app.store.settings.settings_rev < 3 {
            app.store.settings.paste_right_click = true;
            app.store.settings.copy_on_select = true;
            app.store.settings.settings_rev = 3;
            app.dirty = true;
        }
        let preview_lock = std::env::args().any(|a| a == "--show") && std::env::args().any(|a| a == "lock");
        // a vault without a master password is open from the start, without a question
        if app.screenshot.is_none() {
            app.auto_unlock();
        }
        app.reopen_pending = reopen_due(!app.store.reopen.is_empty(), &app.store.settings.reopen_sessions, open.is_some()) && app.screenshot.is_none();
        if (crate::vault::exists() && app.vault.is_none() && app.store.settings.master_prompt == "startup" && app.screenshot.is_none()) || preview_lock {
            app.lock_screen = true;
        }
        if std::env::args().any(|a| a == "--dark") {
            app.store.settings.dark = true;
        }
        // Preview a dialog in screenshots: --show editor|settings|passwords|tunnels|tools.
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == "--show") {
            match args.get(i + 1).map(|s| s.as_str()) {
                Some("multiexec") => app.multiexec = true,
                Some("term-demo") => app.demo_terminal(&cc.egui_ctx),
                Some("rename") => {
                    if let Some(i) = app.store.sessions.iter().position(|s| s.folder.is_empty()) {
                        let name = app.store.sessions[i].display_name();
                        app.marks.set.insert(i);
                        app.rename_session = Some((i, name, true));
                    }
                }
                Some("new-folder") => app.win.new_folder = Some(Default::default()),
                Some("editor") => app.actions.push(Action::EditSession(None, None)),
                Some("editor-ftp") => app.actions.push(Action::EditSession(None, Some(Kind::Ftp))),
                Some("settings-ftp") => {
                    app.win.settings = true;
                    cc.egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("settings_page"), 3u8));
                }
                Some("settings") => app.win.settings = true,
                Some("menu") => {
                    cc.egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("menubar_demo"), true));
                }
                Some(v @ ("settings-look" | "settings-terminal" | "settings-security" | "settings-ai" | "settings-team" | "settings-reset")) => {
                    app.win.settings = true;
                    let area = match v {
                        "settings-look" => 1u8,
                        "settings-terminal" => 2,
                        "settings-security" => 4,
                        "settings-team" => 6,
                        "settings-reset" => 7,
                        _ => 5,
                    };
                    cc.egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("settings_page"), area));
                }
                Some(v @ ("agents" | "agent-new" | "agent-edit")) => {
                    app.win.settings = true;
                    cc.egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("settings_page"), 5u8));
                    app.agents_ui.demo(v == "agent-new");
                    if v == "agent-edit" {
                        // the editor of the first made-up key: its two servers are no sessions here
                        app.agents_ui.edit = app.agents_ui.keys.keys.first().cloned();
                    }
                }
                Some(v @ ("ftp-demo" | "ftp-exists" | "ftp-hostkey" | "ftp-password")) => {
                    let id = app.next_id;
                    let mut ft = crate::ftp::view::FileTab::demo(id, app.ftp.clone());
                    ft.demo_question(v);
                    app.new_tab("web01".into(), TabKind::Files(Box::new(ft)), None); // i18n-ok
                }
                Some("ssh-both") => {
                    // a made-up terminal with a made-up file view, shown as "Both"
                    app.demo_terminal(&cc.egui_ctx);
                    let id = app.tabs.last().map(|t| t.id).unwrap_or(0);
                    let ft = crate::ftp::view::FileTab::demo(id, app.ftp.clone());
                    if let Some(t) = app.tabs.last_mut() {
                        t.files = Some(Box::new(ft));
                        t.view = TabView::Both;
                    }
                }
                Some("term-colors") => {
                    // a terminal with colored backgrounds, inverse text and non-ASCII characters
                    let line = "Write-Host ('{0}[41;97m RED RED {0}[44m BLUE {0}[42;30m GREEN {0}[0m plain {0}[7m inverse {0}[0m' -f [char]27); Write-Host ('{0}[45m          {0}[0m  gap  {0}[46;30m wide: \u{4e2d}\u{6587} {0}[0m \u{e4}\u{f6}\u{fc} \u{2500}\u{2502}\u{250c}' -f [char]27); Write-Host ('\u{2695} braille: \u{28ff}\u{28ff}\u{2847}\u{28b8}\u{2836}\u{2801}\u{2808}\u{2840}\u{2880}\u{2800}| \u{2591}\u{2592}\u{2593}\u{2588} \u{276f}')";
                    let (program, args) = if cfg!(windows) {
                        ("powershell".to_string(), vec!["-NoProfile".to_string(), "-NoExit".into(), "-Command".into(), line.into()])
                    } else {
                        ("sh".to_string(), vec!["-c".into(), "printf '\\033[41;97m RED RED \\033[44m BLUE \\033[42;30m GREEN \\033[0m plain \\033[7m inverse \\033[0m\\n'; sleep 30".into()])
                    };
                    let opts = app.term_options(None);
                    if let Ok(t) = Terminal::spawn(&cc.egui_ctx, "colors", &program, &args, app.home_dir(), &opts) {
                        app.new_tab("colors".into(), TabKind::Term(Box::new(t)), None); // i18n-ok
                    }
                }
                Some("exit") => {
                    // the question before closing, with a file tab still sending
                    app.open_local(&cc.egui_ctx);
                    app.win.confirm_exit = true;
                }
                Some("delete-sessions") => app.win.delete_sessions = Some((0..7).collect()),
                Some("ftp-menu") => {
                    // the file view with the server list's right-click menu open
                    app.open_local(&cc.egui_ctx);
                    let id = app.tabs.last().map(|t| t.id).unwrap_or(0);
                    let mut ft = crate::ftp::view::FileTab::demo(id, app.ftp.clone());
                    ft.demo_menu(egui::pos2(900.0, 420.0));
                    if let Some(t) = app.tabs.last_mut() {
                        t.files = Some(Box::new(ft));
                        t.view = TabView::Files;
                    }
                }
                Some("ftp-tree") => {
                    // the file view with the folder tree above the server list, and in the sidebar
                    app.open_local(&cc.egui_ctx);
                    let id = app.tabs.last().map(|t| t.id).unwrap_or(0);
                    let ft = crate::ftp::view::FileTab::demo(id, app.ftp.clone());
                    if let Some(t) = app.tabs.last_mut() {
                        t.files = Some(Box::new(ft));
                        t.view = TabView::Files;
                        t.side = Some(Side::Sftp);
                    }
                }
                Some("sftp-side") => {
                    // a made-up terminal with a made-up file view, its server files in the sidebar
                    app.demo_terminal(&cc.egui_ctx);
                    let id = app.tabs.last().map(|t| t.id).unwrap_or(0);
                    let ft = crate::ftp::view::FileTab::demo(id, app.ftp.clone());
                    if let Some(t) = app.tabs.last_mut() {
                        t.files = Some(Box::new(ft));
                        t.side = Some(Side::Sftp);
                    }
                }
                Some("agent-tab") => app.agent_demo(),
                Some(n @ ("rdp" | "rdp-cert" | "rdp-cert-changed")) => {
                    // a made-up remote desktop (no network), or its certificate question
                    let host = "srv-app01.example.local"; // i18n-ok
                    let tab = match n {
                        "rdp" => crate::rdp::RdpTab::demo(&cc.egui_ctx, host),
                        "rdp-cert" => crate::rdp::RdpTab::demo_cert(&cc.egui_ctx, host),
                        _ => crate::rdp::RdpTab::demo_cert_changed(&cc.egui_ctx, host),
                    };
                    let s = Session { kind: Kind::Rdp, name: "srv-app01".into(), host: host.into(), port: 3389, user: "anna".into(), ..Default::default() }; // i18n-ok
                    app.new_tab("srv-app01".into(), TabKind::Rdp(Box::new(tab)), Some(s));
                }
                Some("update") => app.update_demo(false),
                Some("update-ready") => app.update_demo(true),
                Some("passwords") => app.win.passwords = true,
                Some("tunnels") => app.win.tunnels = true,
                Some("ai") => app.ai_open = true,
                Some("code") => {
                    if let Some(p) = args.get(i + 2) {
                        let p = PathBuf::from(p);
                        let t = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        app.actions.push(Action::OpenEditor(p, None, t));
                    }
                }
                _ => {}
            }
        }
        app.update_start(&cc.egui_ctx);
        if std::env::args().any(|a| a == "--light") {
            app.store.settings.dark = false;
        }
        if open.as_deref() == Some("__local__") {
            app.actions.push(Action::NewLocal);
        } else if let Some(name) = open {
            if let Some(s) = app.store.sessions.iter().find(|s| s.display_name() == name).cloned() {
                app.actions.push(Action::Open(s));
            }
        }
        for (i, t) in app.store.tunnels.clone().iter().enumerate() {
            if TUNNELS && t.autostart && app.screenshot.is_none() {
                app.actions.push(Action::StartTunnel(i));
            }
        }
        app
    }

    pub fn log(&mut self, msg: String) {
        crate::dlog!("app", "{msg}");
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) % 86400;
        self.log.push(format!("[{:02}:{:02}:{:02}] {msg}", secs / 3600, (secs / 60) % 60, secs % 60));
        if self.log.len() > 2000 {
            self.log.remove(0);
        }
    }

    pub fn palette(&self) -> Palette {
        let mut p = Palette::standard();
        if self.store.settings.dark {
            // A deeper terminal background so it stands apart from the dark panels.
            p.bg = Color32::from_rgb(13, 15, 17);
            p.fg = Color32::from_rgb(232, 236, 241);
        }
        p
    }

    pub fn term_options(&self, s: Option<&Session>) -> TermOptions {
        let st = &self.store.settings;
        let cursor = s.map(|s| s.cursor.as_str()).unwrap_or(st.cursor.as_str());
        let cursor = match cursor {
            "Underline" | "Blinking underline" => alacritty_terminal::vte::ansi::CursorShape::Underline,
            "Line" | "Blinking line" => alacritty_terminal::vte::ansi::CursorShape::Beam,
            _ => alacritty_terminal::vte::ansi::CursorShape::Block,
        };
        let font = s.map(|s| s.font_size).filter(|f| *f > 4.0).unwrap_or(st.font_size);
        let tt = s.map(|s| s.term_type.clone()).filter(|t| !t.is_empty()).unwrap_or(st.term_type.clone());
        TermOptions {
            scrollback: st.scrollback,
            cursor,
            font_size: font,
            term_type: tt,
            backspace_ctrl_h: st.backspace_ctrl_h,
            paste_right_click: st.paste_right_click,
            copy_on_select: st.copy_on_select,
            warn_multiline: st.warn_multiline_paste,
        }
    }

    fn new_tab(&mut self, title: String, kind: TabKind, session: Option<Session>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let color = session.as_ref().and_then(|s| s.tab_color).map(|c| Color32::from_rgb(c[0], c[1], c[2]));
        let detached = session.as_ref().map(|s| s.start_in.starts_with("Detached") || s.start_in.starts_with("Maximized")).unwrap_or(false);
        self.tabs.push(Tab { color, detached, ..Tab::new(id, title, kind, session) });
        self.active = self.tabs.len() - 1;
        id
    }

    fn home_dir(&self) -> Option<PathBuf> {
        let h = self.store.settings.home_dir.trim();
        if h.is_empty() { dirs::home_dir() } else { Some(PathBuf::from(h)) }
    }

    /// Start a session in a new tab (or hand it to the desktop).
    pub fn open_session(&mut self, ctx: &egui::Context, s: Session) {
        self.open_session_at(ctx, s, "", "");
    }

    /// The open tabs with a session, for the next start, and which of them is in front.
    fn open_tabs(&self) -> (Vec<crate::store::OpenTab>, usize) {
        let mut out = Vec::new();
        let mut active = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            let Some(s) = t.session.as_ref().filter(|s| reopens(s)) else { continue };
            if i == self.active {
                active = out.len();
            }
            let (remote_dir, local_dir) = t.file_tab().map(|f| (f.remote_dir().to_string(), f.local_dir().to_string_lossy().into_owned())).unwrap_or_default();
            out.push(crate::store::OpenTab { session: s.clone(), remote_dir, local_dir });
        }
        (out, active)
    }

    /// The tabs of the last run need saved passwords and the vault is still locked.
    fn reopen_needs_vault(&self) -> bool {
        self.vault.is_none() && crate::vault::exists() && self.screenshot.is_none() && !self.vault_declined
            && self.store.reopen.iter().any(|o| o.session.kind.saves_password() && !self.passwords.contains_key(&session_key(&o.session)))
    }

    /// Open the tabs of the last run again, in their order, with the one in front again in front
    /// (with their stored logins, like a click on the session).
    fn reopen_last(&mut self, ctx: &egui::Context) {
        let list = std::mem::take(&mut self.store.reopen);
        let front = self.store.reopen_active;
        let mut front_id = None;
        for (i, o) in list.into_iter().enumerate() {
            let before = self.tabs.len();
            let s = self.apply_credential(o.session);
            self.open_session_at(ctx, s, &o.remote_dir, &o.local_dir);
            if i == front && self.tabs.len() > before {
                front_id = self.tabs.last().map(|t| t.id);
            }
        }
        if let Some(i) = front_id.and_then(|id| self.index_of(id)) {
            self.active = i;
        }
    }

    /// Like `open_session`; a file view starts in `remote_dir` and `local_dir` when they are given.
    pub fn open_session_at(&mut self, ctx: &egui::Context, s: Session, remote_dir: &str, local_dir: &str) {
        let launch = match s.launch(self.store.settings.ssh_keepalive, &self.store.settings.default_login) {
            Ok(l) => l,
            Err(e) => {
                crate::dlog!("session", "{} {}: cannot start: {e}", s.kind.label(), s.display_name());
                self.win.error = Some(e);
                return;
            }
        };
        self.store.add_recent(&s);
        self.dirty = true;
        let name = s.display_name();
        crate::dlog!("session", "open {} \"{name}\" host={} port={} user={:?} key={:?} jump={:?} x11={} compression={} sftp_browser={} monitoring={}", s.kind.label(), s.host, s.port, s.user, s.key_path(), s.jump_host, s.x11, s.compression, s.sftp_browser, self.store.settings.remote_monitoring);
        self.log(crate::i18n::tf("log.starting", &[("kind", &s.kind.label()), ("name", &name)]));
        let opts = self.term_options(Some(&s));
        match launch {
            Launch::Terminal { program, args } => {
                let cwd = if s.workdir.trim().is_empty() { self.home_dir() } else { Some(PathBuf::from(s.workdir.trim())) };
                match Terminal::spawn(ctx, &name, &program, &args, cwd, &opts) {
                    Ok(mut t) => {
                        t.lock_title = s.lock_title;
                        if s.kind == Kind::Ssh {
                            // Drawn on the first frame, when the terminal knows its width.
                            let (s2, st2, prog2) = (s.clone(), self.store.settings.clone(), program.clone());
                            t.pending_banner = Some(Box::new(move |cols| connection_banner(&s2, &st2, &prog2, cols)));
                        }
                        if s.kind == Kind::Ssh {
                            t.login_user = if s.user.is_empty() { crate::sshlogin::whoami() } else { s.user.clone() };
                            t.login_host = s.host.clone();
                            if let Some(pw) = self.passwords.get(&session_key(&s)) {
                                t.auto_password = Some(pw.clone());
                            }
                        }
                        if s.kind == Kind::Shell && !s.startup.trim().is_empty() {
                            let cmds = format!("{}\r", s.startup.trim().replace('\n', "\r"));
                            t.write(cmds.as_bytes());
                        }
                        let kind = s.kind;
                        let id = self.new_tab(name, TabKind::Term(Box::new(t)), Some(s.clone()));
                        if kind == Kind::Ssh && self.store.settings.remote_monitoring && self.screenshot.is_none() {
                            let m = crate::monitor::Monitor::new(ctx, self.ssh_login_for(&s));
                            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                                tab.monitor = Some(m);
                            }
                        }
                        // the file view (SFTP) of the SSH tab: same server, same key or password
                        if kind == Kind::Ssh && s.sftp_browser && self.screenshot.is_none() {
                            let mut site = crate::ftp::convert::site_from_ssh(&s, &self.store.settings.default_login, self.passwords.get(&session_key(&s)).cloned());
                            if !remote_dir.is_empty() {
                                site.remote_dir = remote_dir.to_string();
                            }
                            let local = if local_dir.is_empty() { s.local_dir.trim() } else { local_dir };
                            let ft = crate::ftp::view::FileTab::new(id, site, self.ftp.clone(), PathBuf::from(local), &self.store.settings.save_passwords);
                            let view = TabView::from_setting(&self.store.settings.ssh_default_view);
                            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                                tab.files = Some(Box::new(ft));
                                tab.view = view;
                                // connecting shows the server's files in the sidebar
                                tab.side = Some(Side::Sftp);
                            }
                        }
                    }
                    Err(e) => {
                        let hint = if session::which(&program).is_none() { format!("\n\n{}", crate::i18n::tf("app.err.not_installed", &[("program", &program)])) } else { String::new() };
                        self.log(e.clone());
                        self.win.error = Some(format!("{e}{hint}"));
                    }
                }
            }
            Launch::Files => {
                let mut site = crate::ftp::convert::site_from_session(&s, self.passwords.get(&session_key(&s)).cloned());
                if !remote_dir.is_empty() {
                    site.remote_dir = remote_dir.to_string();
                }
                let local_dir = PathBuf::from(if local_dir.is_empty() { s.local_dir.trim() } else { local_dir });
                let id = self.next_id;
                let ft = crate::ftp::view::FileTab::new(id, site, self.ftp.clone(), local_dir, &self.store.settings.save_passwords);
                self.new_tab(name, TabKind::Files(Box::new(ft)), Some(s));
            }
            Launch::Rdp => self.open_rdp(ctx, s, name),
            Launch::Desktop(target) => {
                if let Err(e) = session::open_with_desktop(&target) {
                    self.win.error = Some(e);
                }
            }
        }
    }

    /// An RDP tab: user and domain from the session, the password from the vault (asked in the tab
    /// when there is none), the certificate accepted before from the trust store.
    fn open_rdp(&mut self, ctx: &egui::Context, s: Session, name: String) {
        let user = if s.user.trim().is_empty() { self.store.settings.default_login.clone() } else { s.user.clone() };
        let (user, domain) = crate::rdp::map::split_user(&user);
        let port = if s.port == 0 { 3389 } else { s.port };
        let password = self.passwords.get(&session_key(&s)).cloned().unwrap_or_default();
        let fixed = crate::rdp::map::fixed_resolution(&s.resolution);
        let cfg = crate::rdp::driver::RdpConfig { host: s.host.trim().to_string(), port, user, domain, password, size: fixed.unwrap_or((1280, 800)), scale: (ctx.pixels_per_point() * 100.0).round() as u32 };
        let trusted = self.ftp.trusted(&crate::rdp::map::trust_key(s.host.trim(), port));
        crate::dlog!("session", "rdp tab {} port={port} user={:?} fixed={fixed:?} known_cert={}", cfg.host, cfg.user, trusted.is_some());
        let tab = crate::rdp::RdpTab::new(cfg, fixed, trusted, ctx);
        self.new_tab(name, TabKind::Rdp(Box::new(tab)), Some(s));
    }

    /// What an RDP tab asks the app for.
    pub fn rdp_acts(&mut self, id: u64, acts: Vec<crate::rdp::RdpAct>) {
        for a in acts {
            match a {
                crate::rdp::RdpAct::Trust { key, fingerprint } => self.ftp.trust(&key, &fingerprint),
                crate::rdp::RdpAct::Untrust { key } => self.ftp.untrust(&key),
                crate::rdp::RdpAct::PasswordWorked(pw) => {
                    let Some(s) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.session.clone()) else { continue };
                    self.passwords.insert(session_key(&s), pw.clone());
                    self.offer_save(&s, &pw);
                }
            }
        }
    }

    /// The agent tab of an access key for a server, brought to the front: the open one of the same key and server,
    /// or a new file tab logged in with the key's login. Never a tab of the person, never a shell.
    pub fn agent_tab(&mut self, key: &crate::agent::grant::AgentKey, server: &crate::agent::grant::ServerRef, site: crate::ftp::model::Site, start: &str) -> usize {
        let marks = self.tabs.iter().map(|t| match &t.kind {
            TabKind::Files(f) => f.agent.as_ref(),
            _ => None,
        });
        if let Some(i) = crate::agent::uimode::find_agent_tab(marks, key.id, server) {
            self.active = i;
            return i;
        }
        let id = self.next_id;
        let local = key.local_dirs.first().cloned().or_else(|| self.home_dir()).unwrap_or_default();
        // the key's password is never offered for saving
        let mut ft = crate::ftp::view::FileTab::new(id, site, self.ftp.clone(), local, "Never");
        ft.agent = Some(crate::agent::uimode::AgentMark { key_id: key.id, key_name: key.name.clone(), server: server.clone() });
        if !start.is_empty() && start != "/" {
            ft.show_remote(start);
        }
        let title = crate::i18n::tf("agents.ui.tab_title", &[("server", &crate::agent::ops::label(server)), ("key", &key.name)]);
        self.new_tab(title, TabKind::Files(Box::new(ft)), None);
        self.active
    }

    /// A made-up agent tab with the remote control banner asking for an upload (screenshots, no network).
    fn agent_demo(&mut self) {
        let key = "Claude Code"; // i18n-ok
        let server = crate::agent::grant::ServerRef { folder: "web".into(), name: "web01".into(), protocol: "sftp".into(), host: "web01.example.com".into(), port: 22, user: "deploy".into() }; // i18n-ok
        let mut ft = crate::ftp::view::FileTab::demo(self.next_id, self.ftp.clone());
        ft.agent = Some(crate::agent::uimode::AgentMark { key_id: 1, key_name: key.into(), server: server.clone() });
        let title = crate::i18n::tf("agents.ui.tab_title", &[("server", &crate::agent::ops::label(&server)), ("key", &key)]);
        self.new_tab(title, TabKind::Files(Box::new(ft)), None);
        let who = crate::i18n::tf("agents.ui.who", &[("key", &key)]);
        let list = crate::agent::ops::Request::List { server: "web/web01".into(), path: "/var/www/html".into() }; // i18n-ok
        self.remote.last = Some((std::time::Instant::now(), who.clone(), crate::agent::uimode::describe(crate::i18n::lang(), &list)));
        let put = crate::agent::ops::Request::Put { server: "web/web01".into(), locals: vec![PathBuf::from(if cfg!(windows) { "C:\\Users\\demo\\Projects\\website\\index.html" } else { "/home/demo/projects/website/index.html" })], remote_dir: "/var/www/html".into(), overwrite: true }; // i18n-ok
        let (reply, _) = std::sync::mpsc::channel();
        self.remote.approvals.push_back(crate::control::Request { client: who, cmd: "ftp".into(), args: serde_json::json!({ "request": put }), reply });
        self.remote.demo = true;
    }

    /// A terminal that looks like a session on a server, for pictures: it shows a made-up text
    /// and connects to nothing.
    pub fn demo_terminal(&mut self, ctx: &egui::Context) {
        let p = "{E}[1;32mdeploy@web01{E}[0m:{E}[1;34m~{E}[0m$ ";
        let text = [
            "{E}]0;deploy@web01: ~{BEL}Welcome to Ubuntu 24.04.1 LTS (GNU/Linux 6.8.0-49-generic x86_64)",
            "",
            "  System load:  0.08              Processes:             132",
            "  Usage of /:   41.2% of 78.6GB   Users logged in:       1",
            "  Memory usage: 23%               IPv4 address for eth0: 203.0.113.24",
            "",
            "Last login: Mon Nov 30 09:14:02 2026 from 198.51.100.7",
            "{P}systemctl status nginx --no-pager",
            "{E}[1;32m●{E}[0m nginx.service - A high performance web server and a reverse proxy server",
            "     Loaded: loaded (/usr/lib/systemd/system/nginx.service; {E}[1;32menabled{E}[0m)",
            "     Active: {E}[1;32mactive (running){E}[0m since Mon 2026-11-23 06:25:11 UTC; 1 week 0 days ago",
            "   Main PID: 1042 (nginx)",
            "      Tasks: 5 (limit: 9443)",
            "     Memory: 18.4M",
            "{P}df -h /var/www",
            "Filesystem      Size  Used Avail Use% Mounted on",
            "/dev/sda1        79G   33G   43G  44% /",
            "{P}tail -n 3 /var/log/nginx/access.log",
            "198.51.100.7 - - [30/Nov/2026:09:14:31 +0000] {E}[33m{Q}GET / HTTP/2.0{Q}{E}[0m 200 18204",
            "198.51.100.7 - - [30/Nov/2026:09:14:31 +0000] {E}[33m{Q}GET /css/site.css HTTP/2.0{Q}{E}[0m 200 4286",
            "203.0.113.80 - - [30/Nov/2026:09:15:02 +0000] {E}[33m{Q}GET /about.html HTTP/2.0{Q}{E}[0m 200 9871",
        ]
        .join("\r\n")
        .replace("{P}", p)
        .replace("{E}", "\u{1b}")
        .replace("{BEL}", "\u{7}")
        .replace("{Q}", "\"")
            + "\r\n"
            + &p.replace("{E}", "\u{1b}");
        let file = std::env::temp_dir().join("osulzer-connect-demo-terminal.txt");
        if std::fs::write(&file, text).is_err() {
            return;
        }
        let path = file.to_string_lossy().to_string();
        let (program, args) = if cfg!(windows) {
            let cmd = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; [Console]::Write([IO.File]::ReadAllText('{path}')); Start-Sleep 300");
            ("powershell".to_string(), vec!["-NoProfile".to_string(), "-NoLogo".into(), "-Command".into(), cmd])
        } else {
            ("sh".to_string(), vec!["-c".into(), format!("cat '{path}'; sleep 300")])
        };
        let opts = self.term_options(None);
        if let Ok(t) = Terminal::spawn(ctx, "web01", &program, &args, self.home_dir(), &opts) {
            self.new_tab("web01".into(), TabKind::Term(Box::new(t)), None); // i18n-ok
        }
    }

    pub fn open_local(&mut self, ctx: &egui::Context) {
        let mut s = Session { kind: Kind::Shell, name: String::new(), ..Default::default() };
        if !self.store.settings.shell.trim().is_empty() {
            s.shell = self.store.settings.shell.clone();
        }
        let launch = s.launch(false, "");
        if let Ok(Launch::Terminal { program, args }) = launch {
            let opts = self.term_options(None);
            let n = self.tabs.iter().filter(|t| matches!(t.kind, TabKind::Term(_))).count() + 1;
            let title = crate::i18n::tf("app.tab.local_terminal", &[("n", &n)]);
            match Terminal::spawn(ctx, &title, &program, &args, self.home_dir(), &opts) {
                Ok(t) => {
                    self.new_tab(title, TabKind::Term(Box::new(t)), Some(s));
                }
                Err(e) => self.win.error = Some(e),
            }
        }
    }

    fn run_in_tab(&mut self, ctx: &egui::Context, title: String, program: String, args: Vec<String>) {
        let opts = self.term_options(None);
        match Terminal::spawn(ctx, &title, &program, &args, self.home_dir(), &opts) {
            Ok(t) => {
                self.new_tab(title, TabKind::Term(Box::new(t)), None);
            }
            Err(e) => {
                let hint = if session::which(&program).is_none() { format!("\n\n{}", crate::i18n::tf("app.err.not_installed", &[("program", &program)])) } else { String::new() };
                self.win.error = Some(format!("{e}{hint}"));
            }
        }
    }

    /// Closes several tabs; the ones that would lose something stay open and ask
    /// (one question at a time, through the single-tab close).
    fn close_many(&mut self, ids: Vec<u64>) {
        for x in ids {
            let Some(i) = self.index_of(x) else { continue };
            if self.tabs[i].must_ask_before_closing() {
                self.actions.push(Action::Close(x));
            } else {
                self.close_tab_at(i);
            }
        }
    }

    fn close_tab_at(&mut self, i: usize) {
        if i == 0 || i >= self.tabs.len() {
            return;
        }
        let mut tab = self.tabs.remove(i);
        if let Some(f) = tab.file_tab() {
            f.close();
        }
        if let TabKind::Rdp(r) = &mut tab.kind {
            r.close();
        }
        if let TabKind::Term(t) = &tab.kind {
            if self.store.settings.log_output {
                self.write_log(&tab.label(), &t.all_text());
            }
            t.shutdown();
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if self.active > i {
            self.active -= 1;
        }
    }

    fn write_log(&mut self, name: &str, lines: &[String]) {
        let dir = if self.store.settings.log_dir.trim().is_empty() { crate::store::config_dir().join("logs") } else { PathBuf::from(self.store.settings.log_dir.trim()) };
        let _ = std::fs::create_dir_all(&dir);
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
        let p = dir.join(format!("{safe}_{secs}.log"));
        let _ = std::fs::write(&p, lines.join("\n"));
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn active_term(&mut self) -> Option<&mut Terminal> {
        let a = self.active;
        self.tabs.get_mut(a).and_then(|t| t.term())
    }

    /// Send typed bytes to the active terminal, or to every terminal in multi-exec mode.
    pub fn send_typed(&mut self, from: usize, bytes: &[u8]) {
        // A macro being recorded never gets what is typed at a password prompt.
        let secret = self.tabs.get(from).map(|t| t.pw_capture.is_some() || matches!(&t.kind, TabKind::Term(x) if x.at_secret_prompt())).unwrap_or(false);
        if let (Some(rec), false) = (self.recording.as_mut(), secret) {
            rec.push_str(&String::from_utf8_lossy(bytes));
        }
        // Capture a password typed at a password prompt, to reuse it for the SSH-browser.
        if let Some(tab) = self.tabs.get_mut(from) {
            let is_ssh = tab.session.as_ref().map(|s| s.kind == Kind::Ssh).unwrap_or(false);
            if is_ssh {
                if tab.pw_capture.is_none() {
                    if let TabKind::Term(t) = &tab.kind {
                        if t.at_login_prompt(&t.login_user, &t.login_host) {
                            tab.pw_capture = Some(String::new());
                            crate::dlog!("auth", "{}: password/passphrase prompt seen; what is typed next is kept for the SSH browser and monitoring (not logged)", tab.label());
                        }
                    }
                }
                if let Some(buf) = tab.pw_capture.as_mut() {
                    let text = String::from_utf8_lossy(bytes).to_string();
                    let mut finished = false;
                    for c in text.chars() {
                        match c {
                            '\r' | '\n' => finished = true,
                            '\x7f' | '\x08' => {
                                buf.pop();
                            }
                            '\x03' => {
                                buf.clear();
                                finished = true
                            }
                            c if !c.is_control() => buf.push(c),
                            _ => {}
                        }
                    }
                    if finished {
                        let pw = tab.pw_capture.take().unwrap_or_default();
                        if !pw.is_empty() {
                            if let Some(s) = &tab.session {
                                let key = session_key(s);
                                self.passwords.insert(key, pw.clone());
                                // Offer to save it once the login looks successful.
                                self.pending_pw.push((tab.id, s.clone(), pw.clone(), std::time::Instant::now()));
                            }
                            if let Some(f) = tab.files.as_mut() {
                                f.supply_password(pw);
                            }
                        }
                    }
                }
            }
        }
        if self.multiexec {
            for t in self.tabs.iter_mut() {
                if let TabKind::Term(term) = &mut t.kind {
                    if term.exited.is_none() {
                        term.write(bytes);
                    }
                }
            }
        } else if let Some(t) = self.tabs.get_mut(from).and_then(|t| t.term()) {
            if t.exited.is_some() && (bytes == b"r" || bytes == b"R") {
                let id = self.tabs[from].id;
                self.actions.push(Action::Restart(id));
            } else {
                t.write(bytes);
            }
        }
    }

    fn process_actions(&mut self, ctx: &egui::Context) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            match a {
                Action::Open(s) => {
                    // Saved passwords are needed: unlock the vault first.
                    let needs = s.kind.saves_password();
                    if needs && self.vault.is_none() && crate::vault::exists() && self.screenshot.is_none() && !self.passwords.contains_key(&session_key(&s)) && self.vault_dialog.is_none() && !self.vault_declined {
                        self.vault_dialog = Some(VaultDialog::unlock(Some(s)));
                    } else {
                        let s = self.apply_credential(s);
                        self.open_session(ctx, s)
                    }
                }
                Action::NewLocal => self.open_local(ctx),
                Action::Close(id) => {
                    if let Some(i) = self.index_of(id) {
                        if matches!(&self.tabs[i].kind, TabKind::Editor(e) if e.modified()) {
                            self.win.confirm_close_editor = Some(id);
                        } else if self.tabs[i].file_tab().is_some_and(|f| f.busy()) {
                            self.win.confirm_close_files = Some(id);
                        } else {
                            self.close_tab_at(i)
                        }
                    }
                }
                Action::ForceClose(id) => {
                    if let Some(i) = self.index_of(id) {
                        self.close_tab_at(i)
                    }
                }
                Action::OpenEditor(local, remote, title) => match crate::editor::Editor::open(&local, remote, title.clone()) {
                    Ok(e) => {
                        self.new_tab(title, TabKind::Editor(Box::new(e)), None);
                    }
                    Err(e) => self.win.error = Some(e),
                },
                Action::OpenLocalEditor => {
                    // the editor itself, with a new text; it has a button to open a file
                    let title = crate::i18n::t("editor.untitled").to_string();
                    self.new_tab(title.clone(), TabKind::Editor(Box::new(crate::editor::Editor::empty(title))), None);
                }
                Action::CloseOthers(id) => {
                    let ids: Vec<u64> = self.tabs.iter().skip(1).filter(|t| t.id != id).map(|t| t.id).collect();
                    self.close_many(ids);
                }
                Action::CloseLeft(id) => {
                    if let Some(p) = self.index_of(id) {
                        let ids: Vec<u64> = self.tabs[1..p].iter().map(|t| t.id).collect();
                        self.close_many(ids);
                    }
                }
                Action::CloseRight(id) => {
                    if let Some(p) = self.index_of(id) {
                        let ids: Vec<u64> = self.tabs[p + 1..].iter().map(|t| t.id).collect();
                        self.close_many(ids);
                    }
                }
                Action::CloseAll => {
                    let ids: Vec<u64> = self.tabs.iter().skip(1).map(|t| t.id).collect();
                    self.close_many(ids);
                }
                Action::Duplicate(id) => {
                    if let Some(i) = self.index_of(id) {
                        match self.tabs[i].session.clone() {
                            Some(s) if s.kind == Kind::Shell && s.name.is_empty() => self.open_local(ctx),
                            Some(s) => self.open_session(ctx, s),
                            None => {}
                        }
                    }
                }
                Action::Restart(id) => {
                    if let Some(i) = self.index_of(id) {
                        if let Some(s) = self.tabs[i].session.clone() {
                            self.close_tab_at(i);
                            let before = self.tabs.len();
                            if s.kind == Kind::Shell && s.name.is_empty() {
                                self.open_local(ctx);
                            } else {
                                self.open_session(ctx, s);
                            }
                            // Move the new tab to where the old one was. When it could not be
                            // opened there is no new tab, and the others stay where they are.
                            if self.tabs.len() > before {
                                if let Some(t) = self.tabs.pop() {
                                    let at = i.min(self.tabs.len());
                                    self.tabs.insert(at, t);
                                    self.active = at;
                                }
                            }
                        }
                    }
                }
                // a session taken over from a team is replaced at the next sync: not changed here
                Action::EditSession(Some(i), _) if self.store.sessions.get(i).is_some_and(|s| !s.team.is_empty()) => {
                    self.win.error = Some(crate::i18n::t("team.readonly").into());
                }
                Action::EditSession(idx, kind) => {
                    let s = match idx {
                        Some(i) => self.store.sessions.get(i).cloned().unwrap_or_default(),
                        None => {
                            let mut s = Session::default();
                            if let Some(k) = kind {
                                crate::connui::switch_kind(&mut s, k);
                            }
                            s
                        }
                    };
                    self.editor = Some(Editor::open(idx, s));
                }
                Action::DeleteSessions(at) => {
                    let all = at.len();
                    let at: Vec<usize> = at.into_iter().filter(|&i| self.store.sessions.get(i).is_some_and(|s| s.team.is_empty())).collect();
                    if at.len() < all {
                        self.win.error = Some(crate::i18n::t("team.readonly").into());
                    }
                    // an open editor keeps editing its own session (or closes when it was deleted)
                    if let Some(i) = self.editor.as_ref().and_then(|e| e.index) {
                        match crate::marks::index_after_delete(i, &at) {
                            Some(n) => {
                                if let Some(e) = self.editor.as_mut() {
                                    e.index = Some(n);
                                }
                            }
                            None => self.editor = None,
                        }
                    }
                    for s in self.store.remove_sessions(&at) {
                        self.agents_follow(&s, None);
                        self.log(crate::i18n::tf("log.deleted", &[("name", &s.display_name())]));
                    }
                    self.marks.clear();
                    self.dirty = true;
                }
                Action::DuplicateSession(i) => {
                    if let Some(mut s) = self.store.sessions.get(i).cloned() {
                        s.name = crate::i18n::tf("app.session_copy", &[("name", &s.display_name())]);
                        // the copy of a team session is the person's own, outside the team's folders
                        if !s.team.is_empty() {
                            s.team.clear();
                            s.folder.clear();
                        }
                        self.store.sessions.insert(i + 1, s);
                        // an open editor keeps editing its own session
                        if let Some(e) = self.editor.as_mut() {
                            e.index = e.index.map(|n| crate::marks::index_after_insert(n, i + 1));
                        }
                        self.marks.clear();
                        self.dirty = true;
                    }
                }
                Action::ImportFileZilla => self.import_filezilla(),
                Action::ImportSshConfig => {
                    let p = dirs::home_dir().map(|h| h.join(".ssh").join("config"));
                    match p.and_then(|p| std::fs::read_to_string(p).ok()) {
                        Some(text) => {
                            let list = session::import_ssh_config(&text);
                            let n = list.len();
                            for s in list {
                                if !self.store.sessions.iter().any(|x| x.name == s.name && x.folder == s.folder) {
                                    self.store.sessions.push(s);
                                }
                            }
                            self.dirty = true;
                            self.win.error = Some(crate::i18n::tf("app.ssh_config_found", &[("n", &n)]));
                        }
                        None => self.win.error = Some(crate::i18n::t("app.ssh_config_missing").into()),
                    }
                }
                Action::DesktopShortcut(i) => {
                    if let Some(s) = self.store.sessions.get(i) {
                        let name = s.display_name();
                        let r = desktop_shortcut(&name);
                        self.win.error = Some(match r {
                            Ok(p) => crate::i18n::tf("app.shortcut_created", &[("path", &p.display())]),
                            Err(e) => e,
                        });
                    }
                }
                Action::SaveOutput(id) => {
                    if let Some(i) = self.index_of(id) {
                        let name = self.tabs[i].label();
                        if let Some(t) = self.tabs[i].term() {
                            let text = t.all_text().join("\n");
                            if let Some(p) = rfd::FileDialog::new().set_file_name(format!("{name}.txt")).save_file() {
                                if let Err(e) = std::fs::write(&p, text) {
                                    self.win.error = Some(e.to_string());
                                }
                            }
                        }
                    }
                }
                Action::ClearScrollback(id) => {
                    if let Some(i) = self.index_of(id) {
                        if let Some(t) = self.tabs[i].term() {
                            t.clear_scrollback();
                        }
                    }
                }
                Action::PlayMacro(i) => {
                    if let Some(m) = self.store.macros.get(i).cloned() {
                        let a = self.active;
                        let was = self.recording.take();
                        self.send_typed(a, m.text.as_bytes());
                        self.recording = was;
                    }
                }
                Action::ToggleRecord => match self.recording.take() {
                    None => self.recording = Some(String::new()),
                    Some(text) => {
                        if !text.is_empty() {
                            let n = self.store.macros.len() + 1;
                            let name = crate::i18n::tf("app.macro_name", &[("n", &n)]);
                            self.store.macros.push(Macro { name: name.clone(), text });
                            self.win.macro_name = Some(name);
                            self.dirty = true;
                        }
                    }
                },
                Action::StartTunnel(i) => self.start_tunnel(i),
                Action::StopTunnel(i) => {
                    if let Some(mut p) = self.tunnel_procs.remove(&i) {
                        let _ = p.child.kill();
                        let _ = p.child.wait();
                    }
                }
                Action::TunnelInTerminal(i) => {
                    if let Some(t) = self.store.tunnels.get(i).cloned() {
                        self.run_in_tab(ctx, format!("Tunnel {}", t.name), "ssh".into(), t.ssh_args());
                    }
                }
                Action::Detach(id, on) => {
                    if let Some(i) = self.index_of(id) {
                        self.tabs[i].detached = on;
                    }
                }
                Action::Exit => {
                    self.exit_ok = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// The questions of the file tabs' connections (the shown tab first), one at a time.
    fn file_questions(&mut self, ctx: &egui::Context) {
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        order.sort_by_key(|&i| i != self.active);
        for i in order {
            let id = self.tabs[i].id;
            if let Some(f) = self.tabs[i].file_tab_mut() {
                if f.has_question() {
                    let ev = f.question_ui(ctx);
                    self.file_events(id, ev);
                    return;
                }
            }
        }
    }

    /// File tabs whose transfers are still running or waiting.
    pub fn files_busy(&self) -> usize {
        self.tabs.iter().filter(|t| t.file_tab().is_some_and(|f| f.busy())).count()
    }

    /// Every frame for all file tabs (also those not shown): settings, scheduling, their requests.
    fn poll_files(&mut self) {
        // settings change at the speed of a person: looked at a few times a second, not per frame
        if self.ftp_settings_at.elapsed() >= std::time::Duration::from_millis(250) {
            self.ftp_settings_at = std::time::Instant::now();
            let st = crate::ftp::convert::core_settings(&self.store.settings);
            let json = serde_json::to_string(&st).unwrap_or_default();
            if json != self.ftp_settings {
                self.ftp_settings = json;
                self.ftp.set_settings(st);
            }
        }
        let mut events = Vec::new();
        for t in self.tabs.iter_mut() {
            let id = t.id;
            if let Some(f) = t.file_tab_mut() {
                let ev = f.poll();
                if !ev.is_empty() {
                    events.push((id, ev));
                }
            }
        }
        for (id, ev) in events {
            self.file_events(id, ev);
        }
    }

    /// Every frame: a newly active tab brings back its sidebar section; the open one is saved to it.
    fn sync_side(&mut self) {
        if self.side != Side::Sessions || !self.store.settings.show_sidebar || self.compact {
            self.marks_active = false;
        }
        if self.side != Side::Sftp || !self.store.settings.show_sidebar || self.compact {
            self.sftp_side_active = false;
        }
        let shown = self.store.settings.show_sidebar && !self.compact;
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if let Some(f) = tab.file_tab_mut() {
            f.keys_in_sidebar = self.sftp_side_active;
        }
        // the SFTP section not on screen: a menu opened there must not show up later
        if !(shown && self.side == Side::Sftp) && !matches!(tab.kind, TabKind::Files(_)) && tab.view == TabView::Terminal {
            if let Some(f) = tab.files.as_mut() {
                f.drop_menu();
            }
        }
        if tab.id != self.side_tab {
            self.side = side_for_tab(tab.side, self.side, tab.file_tab().is_some());
            self.side_tab = tab.id;
        }
        tab.side = Some(self.side);
    }

    pub fn file_events(&mut self, id: u64, events: Vec<crate::ftp::view::FileEvent>) {
        use crate::ftp::view::FileEvent;
        for e in events {
            match e {
                FileEvent::OpenEditor { local, remote, title } => self.actions.push(Action::OpenEditor(local, remote, title)),
                FileEvent::Error(m) => self.win.error = Some(m),
                FileEvent::TransfersDone => crate::sound::play(crate::sound::choice(&self.store.settings.ftp_done_sound, &self.store.settings.ftp_done_sound_file)),
                FileEvent::Password { password, save } => {
                    let Some(s) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.session.clone()) else { continue };
                    self.passwords.insert(session_key(&s), password.clone());
                    if save && self.store.settings.save_passwords != "Never" {
                        self.save_password(&s, &password);
                    }
                }
                FileEvent::SetExistsDefault { dir, action } => {
                    crate::ftp::dialogs::remember_exists(&mut self.store.settings, dir, action);
                    self.dirty = true;
                }
                FileEvent::ExistsAllTabs { dir, action } => {
                    for t in &self.tabs {
                        if let Some(f) = t.file_tab() {
                            f.answer_exists(dir, action);
                        }
                    }
                }
            }
        }
    }

    fn start_tunnel(&mut self, i: usize) {
        let Some(t) = self.store.tunnels.get(i).cloned() else { return };
        if self.tunnel_procs.contains_key(&i) {
            return;
        }
        let mut args = vec!["-o".to_string(), "BatchMode=yes".to_string()];
        args.extend(t.ssh_args());
        match crate::console::quiet(std::process::Command::new("ssh").args(&args)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn() {
            Ok(mut child) => {
                // read what ssh says as it comes: a full pipe would make ssh wait and the tunnel hang
                let err = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
                if let Some(mut pipe) = child.stderr.take() {
                    let err = err.clone();
                    let _ = std::thread::Builder::new().name("tunnel-stderr".into()).spawn(move || {
                        use std::io::Read;
                        let mut buf = [0u8; 1024];
                        while let Ok(n) = pipe.read(&mut buf) {
                            if n == 0 {
                                break;
                            }
                            let mut e = err.lock().unwrap_or_else(|p| p.into_inner());
                            e.push_str(&String::from_utf8_lossy(&buf[..n]));
                            // only the end matters for the message
                            if e.len() > 8192 {
                                let cut = (e.len() - 4096..e.len()).find(|i| e.is_char_boundary(*i)).unwrap_or(0);
                                e.drain(..cut);
                            }
                        }
                    });
                }
                self.tunnel_procs.insert(i, TunnelProc { child, err });
                self.log(crate::i18n::tf("log.tunnel_started", &[("name", &t.name)]));
            }
            Err(e) => self.win.error = Some(crate::i18n::tf("app.err.start_ssh", &[("error", &e)])),
        }
    }

    /// Status of a tunnel's background ssh: running, or how it ended.
    pub fn tunnel_status(&mut self, i: usize) -> (bool, String) {
        if let Some(p) = self.tunnel_procs.get_mut(&i) {
            match p.child.try_wait() {
                Ok(None) => return (true, crate::i18n::t("app.tunnel.running").into()),
                Ok(Some(st)) => {
                    let err = p.err.lock().unwrap_or_else(|p| p.into_inner()).clone();
                    self.tunnel_procs.remove(&i);
                    let msg = if err.to_lowercase().contains("permission denied") { crate::i18n::t("app.tunnel.needs_password").to_string() } else { crate::i18n::tf("app.tunnel.stopped_with", &[("status", &st), ("error", &err.lines().last().unwrap_or(""))]) };
                    self.tunnel_errors.insert(i, msg.clone());
                    return (false, msg);
                }
                Err(_) => {}
            }
        }
        (false, self.tunnel_errors.get(&i).cloned().unwrap_or_else(|| crate::i18n::t("app.tunnel.stopped").into()))
    }

    fn poll_tabs(&mut self, ctx: &egui::Context) {
        let pal = self.palette();
        for t in self.tabs.iter_mut() {
            if let TabKind::Term(term) = &mut t.kind {
                term.poll(ctx, &pal);
            }
            // A password known later (vault unlocked, credentials) reaches a waiting file view.
            if let (Some(f), Some(s)) = (t.files.as_mut(), &t.session) {
                if let Some(pw) = self.passwords.get(&session_key(s)) {
                    f.offer_known_password(pw);
                }
            }
        }
        if self.screenshot.is_some() && std::env::args().any(|a| a == "--demo-monitor") {
            for t in self.tabs.iter_mut() {
                if matches!(t.kind, TabKind::Term(_)) && t.monitor.is_none() {
                    t.monitor = Some(crate::monitor::Monitor::demo());
                    if let TabKind::Term(term) = &t.kind {
                        let demo = Session { host: "web01".into(), user: "admin".into(), ..Default::default() };
                        term.inject(connection_banner(&demo, &self.store.settings, "ssh", term.cols()).as_bytes());
                    }
                    // A sample conversation to preview the assistant's layout.
                    use crate::ai::{Chat, Msg, Role};
                    let mut chat = Chat::new();
                    chat.mode = crate::ai::AiMode::Auto;
                    chat.msgs.push(Msg { role: Role::User, text: "Why is /var so full?".into() });
                    chat.msgs.push(Msg { role: Role::Assistant, text: "Let's see which folders take the space:\n```bash\nsudo du -xh --max-depth=2 /var 2>/dev/null | sort -rh | head -n 15\n```".into() });
                    chat.msgs.push(Msg { role: Role::Output, text: "Output of `sudo du -xh --max-depth=2 /var 2>/dev/null | sort -rh | head -n 15`:\n```\n41G\t/var\n38G\t/var/log\n37G\t/var/log/journal/0123456789abcdef0123456789abcdef0123456789abcdef\n```".into() });
                    chat.msgs.push(Msg { role: Role::Assistant, text: "The system journal uses 37 GB. Shrinking it to 1 GB frees most of it:\n```bash\nsudo journalctl --vacuum-size=1G\n```".into() });
                    chat.ran.insert((1, 0));
                    chat.ran.insert((3, 0));
                    chat.last_ran = Some((3, 0));
                    self.chats.insert(t.id, chat);
                }
            }
        }
        // Debug log: what each terminal shows, every 10 s (sizes, modes, colours, last lines).
        if crate::debuglog::enabled() && self.last_snapshot.elapsed().as_secs() >= 10 {
            self.last_snapshot = std::time::Instant::now();
            for t in &self.tabs {
                if let TabKind::Term(term) = &t.kind {
                    crate::dlog!("screen", "{}: {}", t.label(), term.debug_snapshot());
                }
            }
        }
        // Connection problems in the first two minutes get a plain-language hint.
        if self.last_hint_check.elapsed().as_millis() >= 500 {
            self.last_hint_check = std::time::Instant::now();
            for t in self.tabs.iter_mut() {
                if t.hint.is_some() || t.hint_closed {
                    continue;
                }
                let is_remote = t.session.as_ref().map(|s| s.kind == Kind::Ssh).unwrap_or(false);
                if let (true, TabKind::Term(term)) = (is_remote, &t.kind) {
                    if term.started.elapsed().as_secs() < 120 {
                        t.hint = crate::diag::detect(&term.tail_text(60));
                    }
                }
            }
        }
        // Remote monitoring: start once a password is known, follow the setting.
        let enabled = self.store.settings.remote_monitoring && self.screenshot.is_none();
        for i in 0..self.tabs.len() {
            let Some(s) = self.tabs[i].session.clone() else { continue };
            if s.kind != Kind::Ssh || !matches!(self.tabs[i].kind, TabKind::Term(_)) {
                continue;
            }
            let exited = matches!(&self.tabs[i].kind, TabKind::Term(t) if t.exited.is_some());
            if !enabled || exited {
                self.tabs[i].monitor = None;
                continue;
            }
            if self.tabs[i].monitor.is_none() {
                let login = self.ssh_login_for(&s);
                self.tabs[i].monitor = Some(crate::monitor::Monitor::new(ctx, login));
                continue;
            }
            let pw = self.passwords.get(&session_key(&s)).cloned();
            if let Some(m) = self.tabs[i].monitor.as_mut() {
                if m.state() == crate::monitor::State::NeedPassword && pw.is_some() && m.login.password != pw {
                    m.login.password = pw;
                    m.restart(ctx);
                }
            }
        }
    }

    /// Login details of an SSH session for the background connections.
    pub fn ssh_login_for(&self, s: &Session) -> crate::sshlogin::Login {
        crate::sshlogin::Login {
            host: s.host.clone(),
            port: if s.port == 0 { 22 } else { s.port },
            user: if s.user.is_empty() { self.store.settings.default_login.clone() } else { s.user.clone() },
            password: self.passwords.get(&session_key(s)).cloned(),
            key: crate::keys::prepared_or_original(&s.key_path()),
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let cs = Modifiers::CTRL | Modifiers::SHIFT;
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        // a connected RDP tab gets every key; the app keeps only switching and closing tabs
        let rdp = matches!(self.tabs.get(self.active).map(|t| &t.kind), Some(TabKind::Rdp(r)) if r.state == crate::rdp::State::Connected) && !self.dialog_open();
        if rdp {
            if hit(cs, Key::W) {
                let id = self.tabs[self.active].id;
                self.actions.push(Action::Close(id));
            }
            if hit(cs, Key::Tab) {
                self.cycle_tab(false);
            }
            if hit(Modifiers::CTRL, Key::Tab) {
                self.cycle_tab(true);
            }
            return;
        }
        if hit(cs, Key::T) {
            self.actions.push(Action::NewLocal);
        }
        if hit(cs, Key::W) {
            if self.active > 0 {
                let id = self.tabs[self.active].id;
                self.actions.push(Action::Close(id));
            }
        }
        if hit(cs, Key::Tab) {
            self.cycle_tab(false);
        }
        if hit(Modifiers::CTRL, Key::Tab) {
            self.cycle_tab(true);
        }
        if hit(cs, Key::F) {
            self.win.find = true;
        }
        if hit(cs, Key::N) {
            self.actions.push(Action::EditSession(None, None));
        }
        if hit(cs, Key::D) {
            let id = self.tabs[self.active].id;
            self.actions.push(Action::Duplicate(id));
        }
        if hit(Modifiers::NONE, Key::F11) {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if hit(Modifiers::CTRL, Key::Plus) || hit(Modifiers::CTRL, Key::Equals) {
            self.zoom(1.0);
        }
        if hit(Modifiers::CTRL, Key::Minus) {
            self.zoom(-1.0);
        }
    }

    /// Goes to the tab after or before the active one, around the ends.
    pub fn cycle_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        self.active = if forward { (self.active + 1) % n } else { (self.active + n - 1) % n };
    }

    pub fn zoom(&mut self, d: f32) {
        if let Some(t) = self.active_term() {
            t.zoom(d);
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frames += 1;
        ctx.request_repaint();
        // OSULZER_CONNECT_SHOT_FRAMES waits longer, e.g. for a slow shell prompt.
        let wait = std::env::var("OSULZER_CONNECT_SHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        if self.frames >= wait && !self.shot_requested {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                if let Err(e) = buf.save(&path) {
                    eprintln!("could not save screenshot: {e}");
                }
            }
            self.exit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.frames > wait + 480 {
            self.exit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Apply the light or dark look when it changed.
    pub fn apply_theme(&mut self, ctx: &egui::Context) {
        let dark = self.store.settings.dark;
        if self.applied_dark != Some(dark) {
            self.applied_dark = Some(dark);
            crate::theme::apply(ctx, dark);
        }
    }
}

/// The box shown in the terminal when a connection starts.
pub fn connection_banner(s: &Session, st: &crate::store::Settings, program: &str, cols: usize) -> String {
    #[allow(non_snake_case)]
    let W: usize = cols.saturating_sub(6).clamp(36, 64);
    let vmax = W.saturating_sub(24);
    let cyan = "\x1b[38;5;75m";
    let dim = "\x1b[38;5;245m";
    let white = "\x1b[1;97m";
    let green = "\x1b[38;5;78m";
    let red = "\x1b[38;5;203m";
    let reset = "\x1b[0m";
    let yes = |b: bool| if b { format!("{green}✔{reset}") } else { format!("{red}✘{reset}") };
    let mut out = String::new();
    let line = |out: &mut String, text: &str, visible: usize| {
        let pad = W.saturating_sub(visible);
        out.push_str(&format!("  {cyan}│{reset} {text}{} {cyan}│{reset}\r\n", " ".repeat(pad)));
    };
    out.push_str(&format!("\r\n  {cyan}┌{}┐{reset}\r\n", "─".repeat(W + 2)));
    let title = format!("{} session to {}", s.kind.label(), s.target());
    let title = if title.chars().count() > W - 2 { format!("{}…", title.chars().take(W - 3).collect::<String>()) } else { title };
    line(&mut out, &format!("{white}➜ {title}{reset}"), title.chars().count() + 2);
    line(&mut out, "", 0);
    let row = |out: &mut String, label: &str, value: String, visible: usize| {
        let text = format!("{dim}•{reset} {label:<18}: {value}");
        line(out, &text, 2 + 18 + 2 + visible);
    };
    let port = if s.port == 0 { s.kind.default_port() } else { s.port };
    row(&mut out, "Port", port.to_string(), port.to_string().len());
    if s.kind == Kind::Ssh {
        let via = if s.jump_host.trim().is_empty() { "direct".to_string() } else { format!("via {}", s.jump_host.trim()) };
        let n = via.chars().count().min(vmax);
        row(&mut out, "Connection", via.chars().take(vmax).collect(), n);
        row(&mut out, "SSH compression", yes(s.compression), 1);
        let x11 = s.x11 && cfg!(unix) && std::env::var_os("DISPLAY").is_some();
        row(&mut out, "X11-forwarding", yes(x11), 1);
        row(&mut out, "File view (SFTP)", yes(s.sftp_browser), 1);
        row(&mut out, "Remote monitoring", yes(st.remote_monitoring), 1);
        if !s.private_key.trim().is_empty() {
            let k = s.private_key.rsplit(['/', '\\']).next().unwrap_or("").to_string();
            let n = k.chars().count().min(vmax);
            row(&mut out, "Private key", k.chars().take(vmax).collect(), n);
        }
    }
    let prog = program.rsplit(['/', '\\']).next().unwrap_or(program).to_string();
    let prog: String = prog.chars().take(vmax).collect();
    row(&mut out, "Client program", prog.clone(), prog.chars().count());
    line(&mut out, "", 0);
    let hint = if s.kind == Kind::Ssh && st.remote_monitoring { "Server overview follows after login." } else { "Connecting..." };
    line(&mut out, &format!("{dim}{hint}{reset}"), hint.chars().count());
    out.push_str(&format!("  {cyan}└{}┘{reset}\r\n\r\n", "─".repeat(W + 2)));
    out
}

/// A Linux desktop launcher that starts this app with the session.
/// What the shortcut file holds: a .cmd on Windows, a desktop entry elsewhere.
fn shortcut_text(windows: bool, exe: &str, name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    if windows {
        // inside quotes cmd still expands %VAR%, and a lone quote would end the argument
        let arg = name.replace('%', "%%").replace('"', "\"\"");
        return format!("@start \"\" \"{exe}\" --session \"{arg}\"\r\n");
    }
    // Desktop entry: inside a quoted argument these four take a backslash, every backslash of the
    // value is then doubled, and a percent sign would be read as a field code.
    let quoted = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.replace('\\', "\\\\").replace('%', "%%")
    };
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec=\"{}\" --session \"{}\"\nTerminal=false\nCategories=Network;System;\n", quoted(exe), quoted(&name))
}

fn desktop_shortcut(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    if cfg!(windows) {
        let dir = dirs::desktop_dir().ok_or(crate::i18n::t("app.err.no_desktop"))?;
        let p = dir.join(format!("{safe}.cmd"));
        std::fs::write(&p, shortcut_text(true, &exe.display().to_string(), name)).map_err(|e| e.to_string())?;
        return Ok(p);
    }
    let dir = dirs::data_dir().ok_or(crate::i18n::t("app.err.no_data_dir"))?.join("applications");

    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let p = dir.join(format!("osulzer-connect-{safe}.desktop"));
    std::fs::write(&p, shortcut_text(false, &exe.display().to_string(), name)).map_err(|e| e.to_string())?;
    Ok(p)
}

impl App {
    /// At the start: the window takes 80 % of the screen (at least its normal size), centered.
    fn size_window(&mut self, ctx: &egui::Context) {
        if self.window_sized {
            return;
        }
        let Some(m) = ctx.input(|i| i.viewport().monitor_size) else { return };
        self.window_sized = true;
        let size = window_size(m);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(((m.x - size.x) / 2.0).max(0.0), ((m.y - size.y) / 2.0).max(0.0))));
    }
}

/// The start size for a screen of `monitor` points: 80 %, not below the old 1123 x 768, never larger
/// than the screen.
pub fn window_size(monitor: egui::Vec2) -> egui::Vec2 {
    egui::vec2((monitor.x * 0.8).max(1123.0).min(monitor.x), (monitor.y * 0.8).max(768.0).min(monitor.y - 40.0))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.ctx = Some(ctx.clone());
        self.size_window(&ctx);
        self.ai_poll();
        self.remote_poll(&ctx);
        if crate::debuglog::enabled() {
            // Keep the periodic screen snapshots going while nothing else happens.
            ctx.request_repaint_after(std::time::Duration::from_secs(10));
        }
        if self.lock_screen {
            self.screenshot_step(&ctx);
            self.agents_ui.forget_secrets();
            self.lock_screen_ui(ui);
            return;
        }
        match reopen_step(self.reopen_pending, self.lock_screen, self.vault_dialog.is_some(), self.reopen_needs_vault()) {
            ReopenStep::Wait => {}
            ReopenStep::AskVault => self.vault_dialog = Some(crate::pwui::VaultDialog::unlock(None)),
            ReopenStep::Open => {
                self.reopen_pending = false;
                self.reopen_last(&ctx);
                // taken: a second window started meanwhile does not open them once more
                self.dirty = true;
            }
        }
        self.screenshot_step(&ctx);
        self.poll_tabs(&ctx);
        self.poll_files();
        self.shortcuts(&ctx);

        // Closing the window with sessions still open asks first (always while files are transferred).
        if ctx.input(|i| i.viewport().close_requested()) && self.update.applying() {
            // the program file is being replaced: closing waits until that is done
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // and the answer "yes, exit" is not kept: the window stays, so nothing may be shut down
            self.exit_ok = false;
        } else if ctx.input(|i| i.viewport().close_requested()) && !self.exit_ok {
            let open = self.tabs.iter().filter(|t| matches!(t.kind, TabKind::Term(_) | TabKind::Files(_))).count();
            let restorable = self.tabs.iter().filter(|t| t.session.as_ref().is_some_and(reopens)).count();
            if crate::store::exit_question(&self.store.settings.reopen_sessions, restorable, open, self.store.settings.confirm_close, self.files_busy()) == crate::store::ExitAsk::None {
                self.exit_ok = true;
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.win.confirm_exit = true;
            }
        }
        if self.exit_ok && !self.update.applying() {
            if self.screenshot.is_none() {
                let (tabs, active) = self.open_tabs();
                let pending = self.reopen_pending;
                let stored = std::mem::take(&mut self.store.reopen);
                self.store.reopen = reopen_at_exit(pending, stored, reopen_list(&self.store.settings.reopen_sessions, self.exit_reopen, tabs));
                if !pending {
                    self.store.reopen_active = active;
                }
            }
            for (_, mut p) in self.tunnel_procs.drain() {
                let _ = p.child.kill();
            }
            // file tabs stop their transfers; their threads do not keep the program alive
            for t in &self.tabs {
                if let Some(f) = t.file_tab() {
                    f.close();
                }
            }
            let _ = self.store.save_at_exit(self.screenshot.is_some());
            if self.screenshot.is_none() {
                // files still open in another program stay; the next start sweeps them
                crate::ftp::local::clear_temp_copies();
            }
            if self.screenshot.is_none() {
                if let Err(e) = self.ftp.to_state().save() {
                    eprintln!("ftp.json: {e}");
                }
            }
            self.update_spawn_restart();
            if self.store.settings.backup_on_exit && self.screenshot.is_none() && !self.backup_done {
                self.backup_done = true;
                let dir = crate::backup::dir_for(&self.store.settings.backup_dir);
                if let Err(e) = crate::backup::backup(&self.store, &dir, self.store.settings.backup_keep) {
                    eprintln!("backup failed: {e}");
                }
            }
        }

        self.top_bars(ui);
        self.update_poll();
        self.update_banner(ui);
        self.remote_banner(ui, &ctx);
        self.status_bar(ui);
        self.sync_side();
        if self.store.settings.show_sidebar && !self.compact {
            self.sidebar(ui);
        }
        if self.ai_open && !self.compact {
            self.ai_panel(ui);
        }
        let fill = ui.visuals().panel_fill;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(fill)).show(ui, |ui| {
            // No gap: the tab bar must sit directly on the content (only there, not inside the tabs).
            let gap = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            self.tab_bar(ui);
            ui.spacing_mut().item_spacing.y = gap;
            self.tab_content(ui);
        });
        self.detached_windows(&ctx);
        self.windows(&ctx);
        self.file_questions(&ctx);
        self.session_editor(&ctx);
        self.vault_step();
        self.team_step();
        self.flush_pending_vault();
        self.password_windows(&ctx);
        self.agents_step();
        self.escape_closes_window(&ctx);
        self.process_actions(&ctx);
        // What file transfer learned or the person accepted: saved within a few seconds.
        if self.ftp_saved_at.elapsed() > std::time::Duration::from_secs(5) && self.screenshot.is_none() {
            self.ftp_saved_at = std::time::Instant::now();
            if let Some(state) = self.ftp.changed_state() {
                if let Err(e) = state.save() {
                    self.log(crate::i18n::tf("log.save_failed", &[("error", &e)]));
                }
            }
        }
        if self.dirty {
            self.dirty = false;
            self.save_at.get_or_insert_with(|| std::time::Instant::now() + SAVE_DELAY);
        }
        if let Some(at) = self.save_at {
            let now = std::time::Instant::now();
            if now >= at {
                self.save_at = None;
                if self.screenshot.is_none() {
                    if let Err(e) = self.store.save() {
                        self.log(crate::i18n::tf("log.save_failed", &[("error", &e)]));
                    }
                }
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }
}

/// How long a change waits before the store is written (the exit writes it at once).
const SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(800);

pub fn big_button(ui: &mut egui::Ui, icon: &str, caption: &str, captions: bool, active: bool) -> egui::Response {
    big_button_wide(ui, icon, caption, captions, active, 0.0)
}

/// A toolbar button whose caption starts `inset` points after the button's left edge (the button
/// is as wide as that needs); 0 = the usual width.
pub fn big_button_wide(ui: &mut egui::Ui, icon: &str, caption: &str, captions: bool, active: bool, inset: f32) -> egui::Response {
    let p = crate::theme::pal();
    let mut size = if captions { Vec2::new(62.0, 50.0) } else { Vec2::new(34.0, 30.0) };
    if captions && inset > 0.0 {
        let text = ui.painter().layout_no_wrap(caption.to_string(), egui::FontId::proportional(11.5), p.text).size().x;
        size.x = size.x.max(text + 2.0 * inset);
    }
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = resp.hovered();
    let dark = crate::theme::is_dark();
    // Neutral icons; blue only on hover (filled, white content) and as the line under the active button.
    let (icon_fg, caption_fg) = if hovered {
        (Color32::WHITE, Color32::WHITE)
    } else if active {
        (p.text, p.text)
    } else if dark {
        (crate::theme::icon_rest(), Color32::from_rgb(154, 162, 174))
    } else {
        (crate::theme::icon_rest(), p.weak)
    };
    if hovered {
        let fill = if resp.is_pointer_button_down_on() { crate::theme::tint(p.accent, Color32::BLACK, 0.15) } else { p.accent };
        ui.painter().rect_filled(rect, 7.0, fill);
    } else if active {
        ui.painter().rect_filled(rect, 7.0, crate::theme::tint(p.toolbar, p.text, 0.07));
    }
    if active && !hovered {
        let line = egui::Rect::from_min_size(egui::pos2(rect.left() + 16.0, rect.bottom() - 2.5), Vec2::new(rect.width() - 32.0, 2.0));
        ui.painter().rect_filled(line, 1.0, p.accent);
    }
    let icon_pos = if captions { rect.center_top() + Vec2::new(0.0, 17.0) } else { rect.center() };
    ui.painter().text(icon_pos, egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(21.0), icon_fg);
    if captions {
        ui.painter().text(rect.center_bottom() - Vec2::new(0.0, 11.0), egui::Align2::CENTER_CENTER, caption, egui::FontId::proportional(11.5), caption_fg);
    }
    resp.on_hover_text(caption)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_tab(name: &str) -> crate::store::OpenTab {
        crate::store::OpenTab { session: Session { name: name.into(), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn exit_without_reopen_clears_the_list() {
        assert!(reopen_list("never", None, vec![open_tab("a")]).is_empty());
        assert!(reopen_list("ask", Some(false), vec![open_tab("a")]).is_empty());
        assert!(reopen_list("always", Some(false), vec![open_tab("a")]).is_empty());
        // an exit without an answer keeps nothing while the setting asks
        assert!(reopen_list("ask", None, vec![open_tab("a")]).is_empty());
    }

    #[test]
    fn an_exit_before_the_tabs_came_back_keeps_the_stored_ones() {
        let names = |v: Vec<crate::store::OpenTab>| v.into_iter().map(|t| t.session.name).collect::<Vec<_>>();
        // closed at the master password question: nothing is open yet, the list stays
        assert_eq!(names(reopen_at_exit(true, vec![open_tab("a")], vec![])), ["a"]);
        assert_eq!(names(reopen_at_exit(false, vec![open_tab("a")], vec![open_tab("b")])), ["b"]);
    }

    #[test]
    fn a_start_with_a_session_to_open_brings_no_tabs_back() {
        assert!(reopen_due(true, "ask", false));
        assert!(!reopen_due(true, "ask", true), "a shortcut's start opened all the last tabs too");
        assert!(!reopen_due(false, "always", false));
        assert!(!reopen_due(true, "never", false));
    }

    #[test]
    fn exit_with_reopen_keeps_order() {
        let names = |v: Vec<crate::store::OpenTab>| v.into_iter().map(|t| t.session.name).collect::<Vec<_>>();
        assert_eq!(names(reopen_list("always", None, vec![open_tab("a"), open_tab("b")])), ["a", "b"]);
        assert_eq!(names(reopen_list("ask", Some(true), vec![open_tab("b"), open_tab("a")])), ["b", "a"]);
    }

    #[test]
    fn reopen_waits_for_the_lock_screen() {
        assert_eq!(reopen_step(true, true, false, false), ReopenStep::Wait);
        assert_eq!(reopen_step(true, false, false, false), ReopenStep::Open);
        assert_eq!(reopen_step(false, false, false, false), ReopenStep::Wait);
    }

    #[test]
    fn reopen_asks_for_the_vault_first_and_waits_for_its_window() {
        assert_eq!(reopen_step(true, false, false, true), ReopenStep::AskVault);
        assert_eq!(reopen_step(true, false, true, true), ReopenStep::Wait);
        assert_eq!(reopen_step(true, false, true, false), ReopenStep::Wait);
    }

    #[test]
    fn unnamed_local_terminals_are_not_reopened() {
        assert!(!reopens(&Session { kind: Kind::Shell, ..Default::default() }));
        assert!(reopens(&Session { kind: Kind::Shell, name: "Build".into(), ..Default::default() }));
        assert!(reopens(&Session { kind: Kind::Ssh, host: "h".into(), ..Default::default() }));
    }

    #[test]
    fn an_update_restart_keeps_the_tabs_unless_the_setting_says_never() {
        assert!(update_restart_reopens("ask"));
        assert!(update_restart_reopens("always"));
        assert!(!update_restart_reopens("never"));
    }

    #[test]
    fn a_shortcut_passes_the_session_name_as_one_argument() {
        // cmd: a quote is doubled, a percent sign too (no variable is expanded), no second line
        let cmd = shortcut_text(true, r"C:\p\app.exe", "a\" & calc %PATH%\r\nx");
        assert_eq!(cmd, "@start \"\" \"C:\\p\\app.exe\" --session \"a\"\" & calc %%PATH%%x\"\r\n");
        // desktop entry: the name stays on its line; quote, backtick, dollar and backslash are escaped
        let d = shortcut_text(false, "/opt/app", "a\"b`c$d\\e\nExec=evil %f");
        assert!(d.contains("\nName=a\"b`c$d\\eExec=evil %f\n"), "{d}");
        assert!(d.contains("\nExec=\"/opt/app\" --session \"a\\\\\"b\\\\`c\\\\$d\\\\\\\\eExec=evil %%f\"\n"), "{d}");
        assert_eq!(d.matches("\nExec=").count(), 1);
    }

    #[test]
    fn the_window_starts_at_most_of_the_screen() {
        assert_eq!(window_size(egui::vec2(1920.0, 1080.0)), egui::vec2(1536.0, 864.0));
        // small screens: the old size, but never larger than the screen
        assert_eq!(window_size(egui::vec2(1280.0, 720.0)), egui::vec2(1123.0, 680.0));
    }

    #[test]
    fn each_tab_brings_back_its_sidebar_section() {
        assert_eq!(side_for_tab(Some(Side::Sftp), Side::Sessions, true), Side::Sftp);
        assert_eq!(side_for_tab(Some(Side::Macros), Side::Sftp, true), Side::Macros);
        // a new tab takes over what is open
        assert_eq!(side_for_tab(None, Side::Log, false), Side::Log);
        assert_eq!(side_for_tab(None, Side::Sftp, true), Side::Sftp);
        // SFTP makes no sense without a file view
        assert_eq!(side_for_tab(None, Side::Sftp, false), Side::Sessions);
        assert_eq!(side_for_tab(Some(Side::Sftp), Side::Log, false), Side::Sessions);
    }

    fn ftp_globals() -> std::sync::Arc<crate::ftp::session::Globals> {
        crate::ftp::session::Globals::new(egui::Context::default(), crate::ftp::model::Settings::default(), &crate::ftp::state::FtpState::default())
    }

    #[test]
    fn file_view_of_a_tab_is_its_own_or_the_attached_one() {
        let mut home = Tab::new(1, "x".into(), TabKind::Home, None);
        assert!(home.file_tab().is_none() && !home.has_switch());
        home.files = Some(Box::new(crate::ftp::view::FileTab::demo(1, ftp_globals())));
        assert!(home.file_tab().is_some() && home.file_tab_mut().is_some() && home.has_switch());
        let files = Tab::new(2, "y".into(), TabKind::Files(Box::new(crate::ftp::view::FileTab::demo(2, ftp_globals()))), None);
        assert!(files.file_tab().is_some() && !files.has_switch());
    }

    #[test]
    fn terminal_gets_the_keys_unless_the_file_view_has_them() {
        let mut t = Tab::new(1, "x".into(), TabKind::Home, None);
        assert!(t.terminal_gets_keys());
        t.files = Some(Box::new(crate::ftp::view::FileTab::demo(1, ftp_globals())));
        t.view = TabView::Both;
        assert!(t.terminal_gets_keys());
        t.files_focus = true;
        assert!(!t.terminal_gets_keys());
        t.view = TabView::Terminal;
        assert!(t.terminal_gets_keys());
        t.view = TabView::Files;
        t.files_focus = false;
        assert!(!t.terminal_gets_keys());
    }

    #[test]
    fn default_view_from_setting() {
        assert_eq!(TabView::from_setting("both"), TabView::Both);
        assert_eq!(TabView::from_setting("terminal"), TabView::Terminal);
        assert_eq!(TabView::from_setting(""), TabView::Terminal);
    }
}

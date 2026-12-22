//! The file tab of an FTP/FTPS/SFTP session: this computer on the left, the server on the right,
//! the transfer queue below. Interaction is collected while drawing (`Act`) and applied after.

use crate::ftp::dialogs::{self, Dialog};
use crate::ftp::local::{self, exact_size, fmt_time, human_size};
use crate::ftp::model::Site;
use crate::ftp::remote::{self, Entry, LogKind};
use crate::ftp::trail::Trail;
use crate::ftp::tree;
use crate::ftp::session::{lock, Cmd, ConnState, Direction, Globals, ItemState, Tab};
use crate::i18n::{t, tf};
use crate::theme;
use egui::emath::GuiRounding as _;
use egui::{Align, Color32, Layout, RichText, Sense, Vec2};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortCol {
    Name,
    Size,
    Type,
    Modified,
    Perms,
    Owner,
}

/// Sorting, filter, selection and in-place renaming of one file list.
#[derive(Default)]
pub struct ListView {
    pub sort: Option<(SortCol, bool)>,
    pub selected: HashSet<String>,
    anchor: Option<usize>,
    pub filter: String,
    path_edit: String,
    /// Name being renamed in place (old name, edited text, focus not yet given).
    rename: Option<(String, String, bool)>,
    /// A click on the already selected name: rename starts if no double-click follows.
    rename_pending: Option<(String, Instant)>,
    /// Letters typed for jumping to a name, and when the last one came.
    typed: String,
    typed_at: Option<Instant>,
    /// Row to bring into view on the next frame.
    scroll_to: Option<usize>,
    /// Keyboard cursor (the row arrow keys move from; the anchor stays for Shift ranges).
    cursor: Option<usize>,
    /// Widths of all columns but the last (that one takes the rest); set by dragging in the header.
    widths: Vec<f32>,
    /// The rows drawn last: name ("..": the parent row) and where.
    rows: Vec<(String, egui::Rect)>,
}

/// Time after the second single click before in-place renaming starts (a double-click is faster).
const RENAME_DELAY: Duration = Duration::from_millis(600);

impl ListView {
    fn start_rename(&mut self, name: &str) {
        self.rename_pending = None;
        self.rename = Some((name.to_string(), name.to_string(), true));
    }

    /// The entries as shown: filtered, sorted, folders first.
    pub fn arrange<'a>(&self, entries: &'a [Entry]) -> Vec<&'a Entry> {
        let f = self.filter.trim().to_lowercase();
        let v: Vec<&Entry> = entries.iter().filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f)).collect();
        let (col, asc) = self.sort.unwrap_or((SortCol::Name, true));
        match col {
            SortCol::Name => by_key(v, asc, |e| e.name.to_lowercase()),
            SortCol::Size => by_key(v, asc, |e| e.size),
            SortCol::Type => by_key(v, asc, |e| local::file_type(&e.name, e.is_dir)),
            SortCol::Modified => by_key(v, asc, |e| e.modified),
            SortCol::Perms => by_key(v, asc, |e| e.perms.as_str()),
            SortCol::Owner => by_key(v, asc, |e| e.owner.as_str()),
        }
    }
}

/// Folders first, then by `key`. The key is worked out once per entry, not at every
/// comparison: this runs for each shown list on every frame, and a name's lower case or a
/// type's text costs an allocation each time.
fn by_key<'a, K: Ord>(v: Vec<&'a Entry>, asc: bool, key: impl Fn(&'a Entry) -> K) -> Vec<&'a Entry> {
    let mut keyed: Vec<(K, &Entry)> = v.into_iter().map(|e| (key(e), e)).collect();
    keyed.sort_by(|a, b| b.1.is_dir.cmp(&a.1.is_dir).then(if asc { a.0.cmp(&b.0) } else { b.0.cmp(&a.0) }));
    keyed.into_iter().map(|(_, e)| e).collect()
}

/// The server list shows `new` instead of `old`. A step back or forward that was asked for and
/// led there moves through the history; anything else is a newly opened folder. The folder
/// before the first listing (no name yet) is no step.
fn remote_moved(trail: &mut Trail<String>, asked: Option<(bool, String)>, old: &String, new: &String) {
    match asked {
        Some((forward, target)) if &target == new => {
            trail.step(forward, old);
        }
        _ if old.is_empty() => {}
        _ => trail.visited(old, new),
    }
}

/// The mouse's back (false) or forward (true) button was pressed just now, and where.
fn step_pressed(ui: &egui::Ui) -> Option<(bool, egui::Pos2)> {
    ui.input(|i| {
        let forward = if i.pointer.button_pressed(egui::PointerButton::Extra1) {
            false
        } else if i.pointer.button_pressed(egui::PointerButton::Extra2) {
            true
        } else {
            return None;
        };
        i.pointer.interact_pos().map(|pos| (forward, pos))
    })
}

/// The folder on this computer shown on the left.
pub struct LocalSide {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    error: Option<String>,
    view: ListView,
    /// Back and forward through the folders shown here.
    trail: Trail<PathBuf>,
    /// Counts the times the folder was read (the local tree takes the new content then).
    reads: u64,
}

impl LocalSide {
    fn new(dir: PathBuf, hidden: bool) -> Self {
        let dir = local::normalize(&dir);
        let mut s = LocalSide { dir, entries: vec![], error: None, view: ListView::default(), trail: Trail::default(), reads: 0 };
        s.reload(hidden);
        s
    }
    fn reload(&mut self, hidden: bool) {
        self.reads += 1;
        match local::list(&self.dir, hidden) {
            Ok(e) => {
                self.entries = e;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e);
            }
        }
        self.view.path_edit = self.dir.display().to_string();
        let names: HashSet<&String> = self.entries.iter().map(|e| &e.name).collect();
        self.view.selected.retain(|n| names.contains(n));
    }
    /// Opens a folder: a step in the list's history.
    fn cd(&mut self, dir: PathBuf, hidden: bool) {
        let dir = local::normalize(&dir);
        self.trail.visited(&self.dir, &dir);
        self.show(dir, hidden);
    }
    /// One step back (or `forward`) through the folders shown here, if there is one.
    fn step(&mut self, forward: bool, hidden: bool) {
        if let Some(dir) = self.trail.step(forward, &self.dir) {
            self.show(dir, hidden);
        }
    }
    fn show(&mut self, dir: PathBuf, hidden: bool) {
        self.dir = dir;
        self.view.selected.clear();
        self.view.anchor = None;
        self.view.filter.clear();
        self.reload(hidden);
    }
}

/// What the file tab asks of the app.
pub enum FileEvent {
    /// Show a file in OSULZER Connect's editor; saving uploads it through this tab's queue.
    OpenEditor { local: PathBuf, remote: Option<(crate::editor::RemoteHandle, String)>, title: String },
    /// A password typed into the tab: keep it for this run, and `save` it in the vault.
    Password { password: String, save: bool },
    /// "Do the same from now on" in the "file exists" question.
    SetExistsDefault { dir: Direction, action: crate::ftp::model::ExistsAction },
    /// "All tabs" in the "file exists" question: the other tabs' waiting questions get it too.
    ExistsAllTabs { dir: Direction, action: crate::ftp::model::ExistsAction },
    /// A message for the app's message window.
    Error(String),
    /// The queue ran empty and files were transferred: time for the sound.
    TransfersDone,
}

/// The two places the server's folder tree shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreePlace {
    /// Above the server list of the tab.
    Tab,
    /// Above the narrow server list of the sidebar.
    Side,
    /// Above the local list of the tab (this computer's folders).
    Local,
}

impl TreePlace {
    fn index(self) -> usize {
        match self {
            TreePlace::Tab => 0,
            TreePlace::Side => 1,
            TreePlace::Local => 2,
        }
    }
    fn side(self) -> Side {
        if self == TreePlace::Local { Side::Local } else { Side::Remote }
    }
}

/// Where dragged entries are dropped.
#[derive(Clone, Debug, PartialEq)]
pub enum DropTo {
    /// A folder of the open folder, by name.
    Dir(String),
    /// The folder above the open one (the ".." row).
    Parent,
    /// A server folder by its full path (from the folder tree).
    Path(String),
}

/// Interaction collected while drawing and applied afterwards.
pub enum Act {
    Open(Side, Entry),
    Up(Side),
    /// One step back (false) or forward (true) through the folders the list has shown.
    Step(Side, bool),
    Goto(Side, String),
    Transfer(Side, Vec<Entry>),
    /// Transfer into a sub-folder of the other side's open folder (dropped onto a folder).
    TransferInto(Side, Vec<Entry>, Option<DropTo>),
    /// Open in OSULZER Connect's editor.
    Edit(Side, Entry),
    /// Open with the desktop program.
    OpenExternal(Side, Entry),
    Mkdir(Side),
    /// Ask for a name and create an empty file.
    NewFile(Side),
    Delete(Side, Vec<Entry>),
    Rename(Side, Entry),
    /// Rename in place in the sidebar's narrow list (a server entry).
    RenameSide(Entry),
    /// Finished in-place rename (side, old name, new name).
    RenameTo(Side, String, String),
    Chmod(Vec<Entry>),
    Refresh(Side),
    CopyPaths(Side, Vec<Entry>),
    /// Right-click on entries: (side, entries, where).
    Menu(Side, Vec<Entry>, egui::Pos2),
    /// Entries picked up for dragging to the other list.
    DragStart(Side, Vec<Entry>),
    /// Entries of a list dropped onto a folder of the same side: moved there.
    MoveInto(Side, Vec<Entry>, DropTo),
    /// The list the person last clicked (gets the keyboard).
    Focus(Side),
    /// A click on the free space of a list: nothing marked any more.
    Unmark(Side),
    Reconnect,
    Disconnect,
    /// A change to the favourite folders of the local list.
    Fav(FavAct),
}

pub enum FavAct {
    Add(Vec<PathBuf>),
    Remove(PathBuf),
    /// The folder file tabs start in (None: the home folder again).
    Start(Option<PathBuf>),
    /// Show (true) or fold away the folder rail.
    Rail(bool),
    /// Show (true) or leave out the usual places / the drives.
    Places(bool),
    Drives(bool),
    /// Leave out one place or drive.
    Hide(PathBuf),
    /// Show every place and drive left out one by one again.
    ShowHidden,
}

/// Our own right-click menu.
struct CtxMenu {
    side: Side,
    items: Vec<Entry>,
    pos: egui::Pos2,
    opened: u64,
    /// Opened from the sidebar's narrow list (a rename happens there).
    side_list: bool,
}

pub struct FileTab {
    pub id: u64,
    pub site: Site,
    pub globals: Arc<Globals>,
    pub tab: Arc<Tab>,
    pub local: LocalSide,
    remote_view: ListView,
    /// The sidebar's narrow list: selection, sort and filter are copied from `remote_view`;
    /// rename in place, typed letters and scrolling are its own.
    side_view: ListView,
    /// The sidebar's list has the keyboard: the panes of the full view leave the list keys alone.
    pub keys_in_sidebar: bool,
    remote_entries: Vec<Entry>,
    remote_dir: String,
    remote_error: Option<String>,
    remote_version: u64,
    history: Vec<String>,
    /// Back and forward through the server folders shown.
    remote_trail: Trail<String>,
    /// A step back or forward that was asked of the server: (forward, the folder it leads to).
    remote_step: Option<(bool, String)>,
    drag: Option<(Side, Vec<Entry>)>,
    drop_dir: Option<(Side, DropTo)>,
    /// Commands a demo tab would have sent (it has no server), and the folders it would have
    /// transferred into.
    demo_sent: Vec<Cmd>,
    demo_transfers: Vec<(Side, String)>,
    /// The tree rows drawn last: place, path, row, arrow; and the fold buttons (tab, sidebar).
    tree_rows: Vec<(TreePlace, String, egui::Rect, egui::Rect)>,
    tree_fold: [Option<egui::Rect>; 3],
    /// The open folder each tree last scrolled to (it scrolls again when another one opens).
    tree_scrolled: [String; 3],
    /// Sub-folders of this computer's folders, for the local tree (read from the disk), and the
    /// folder the local list showed when it was read.
    local_tree: tree::TreeCache,
    local_tree_dir: PathBuf,
    local_tree_reads: u64,
    pane_rects: [egui::Rect; 2],
    /// The queue held something when last looked at, and `finished_ok` as it was when it last ran empty.
    was_pending: bool,
    seen_ok: u64,
    /// Where the folder rail of the local list is, while it shows.
    rail_rect: Option<egui::Rect>,
    /// The local list's share of the width (0.5 = halves); kept when the window changes size.
    split: f32,
    focus: Side,
    ctx_menu: Option<CtxMenu>,
    frames: u64,
    /// Paces re-reading the local folder while downloads into it finish.
    local_reload: local::Throttle,
    pub dialog: Option<Dialog>,
    pub queue: crate::ftp::queue::QueueUi,
    pub questions: dialogs::QuestionUi,
    /// The password being asked for (missing, or refused by the server).
    pub password: Option<dialogs::PasswordAsk>,
    /// A typed password waiting for the login to work: (password, keep it in the vault).
    typed_password: Option<(String, bool)>,
    /// A refused SFTP host key, explained until the person closes it.
    pub hostkey_refused: Option<crate::ftp::session::HostKeyRefusal>,
    show_log: bool,
    /// The "save passwords" setting ("Ask", "Always", "Never") for the password window.
    pub save_setting: String,
    /// The app's stored password for this server as last seen (offer_known_password).
    pub seen_password: Option<String>,
    /// A preview with made-up entries (screenshots): nothing is listed or scheduled.
    pub demo: bool,
    /// Messages for the app, collected by `poll` and `ui`.
    events: Vec<FileEvent>,
    /// Opened for an access key (visible mode): logged in with the key's login, never asks for a password.
    pub agent: Option<crate::agent::uimode::AgentMark>,
}

impl FileTab {
    /// The server folder shown (empty before the first listing).
    pub fn remote_dir(&self) -> &str {
        &self.remote_dir
    }

    /// The local folder shown.
    pub fn local_dir(&self) -> &std::path::Path {
        &self.local.dir
    }

    pub fn new(id: u64, site: Site, globals: Arc<Globals>, local_dir: PathBuf, save_setting: &str) -> FileTab {
        // an FTP login with a user but no password: ask first instead of trying an empty one
        let ask = site.protocol != crate::ftp::model::Protocol::Sftp && site.logon == crate::ftp::model::Logon::Normal && !site.user.is_empty() && site.password.is_empty();
        let tab = if ask { Tab::open_idle(id, site.clone(), globals.clone()) } else { Tab::open(id, site.clone(), globals.clone()) };
        let mut ft = Self::with_tab(id, site, globals, Arc::new(tab), local_dir);
        ft.save_setting = save_setting.to_string();
        ft.seen_password = Some(ft.site.password.clone()).filter(|p| !p.is_empty());
        if ask {
            ft.password = Some(dialogs::PasswordAsk::new(save_setting, false));
        }
        ft
    }

    /// Connects again with a new password: the old connections end, a new set starts.
    fn reopen_with(&mut self, password: String, save: bool) {
        crate::ftp::diag::add_secret(&password);
        self.tab.close();
        self.site.password = password.clone();
        if self.site.logon == crate::ftp::model::Logon::AskPassword {
            self.site.logon = crate::ftp::model::Logon::Normal;
        }
        self.tab = Arc::new(Tab::open(self.id, self.site.clone(), self.globals.clone()));
        self.remote_version = 0;
        self.remote_entries.clear();
        self.typed_password = Some((password, save));
    }

    /// A password typed elsewhere (at the SSH terminal's prompt): used when this view waits for
    /// one or its login was refused. True if it reconnects with it.
    pub fn supply_password(&mut self, password: String) -> bool {
        let refused = lock(&self.tab.shared).auth_failed;
        if self.demo || (self.password.is_none() && !refused) {
            return false;
        }
        self.password = None;
        lock(&self.tab.shared).auth_failed = false;
        // the terminal's own prompt already offers to keep it in the vault
        self.reopen_with(password, false);
        true
    }

    /// The app's stored password for this server (typed at the terminal, vault unlocked): tried
    /// only when it changed since last time, so a refused one is never tried again and again.
    pub fn offer_known_password(&mut self, password: &str) -> bool {
        if self.seen_password.as_deref() == Some(password) {
            return false;
        }
        self.seen_password = Some(password.to_string());
        self.site.password != password && self.supply_password(password.to_string())
    }

    /// The tab has a question of the core waiting (host key, certificate, existing file).
    /// The tab shows a question in front of everything (a file dialog, a password, a refused host key,
    /// "the file exists"): the keyboard belongs to that, not to a terminal beside it.
    pub fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.password.is_some() || self.hostkey_refused.is_some() || self.has_question()
    }

    pub fn has_question(&self) -> bool {
        !lock(&self.tab.shared).questions.is_empty()
    }

    /// Shows the first waiting question in front of everything.
    pub fn question_ui(&mut self, ctx: &egui::Context) -> Vec<FileEvent> {
        dialogs::question_modal(ctx, &self.tab, &mut self.questions)
    }

    /// "All tabs" was chosen in another tab's "file exists" question.
    pub fn answer_exists(&self, dir: Direction, action: crate::ftp::model::ExistsAction) {
        dialogs::answer_waiting_exists(&mut lock(&self.tab.shared), dir, action);
    }

    fn with_tab(id: u64, site: Site, globals: Arc<Globals>, tab: Arc<Tab>, local_dir: PathBuf) -> FileTab {
        let hidden = globals.settings().show_hidden_local;
        // the session's own start folder, else the one marked in the favourites, else the home folder
        let dir = if local_dir.as_os_str().is_empty() || !local_dir.is_dir() { globals.favs().start_dir().unwrap_or_else(local::home) } else { local_dir };
        FileTab {
            id,
            site,
            globals,
            tab,
            local: LocalSide::new(dir, hidden),
            remote_view: ListView::default(),
            side_view: ListView::default(),
            keys_in_sidebar: false,
            remote_entries: vec![],
            remote_dir: String::new(),
            remote_error: None,
            remote_version: 0,
            history: vec![],
            remote_trail: Trail::default(),
            remote_step: None,
            drag: None,
            drop_dir: None,
            demo_sent: vec![],
            demo_transfers: vec![],
            tree_rows: vec![],
            tree_fold: [None, None, None],
            tree_scrolled: [String::new(), String::new(), String::new()],
            local_tree: tree::TreeCache::default(),
            local_tree_dir: PathBuf::new(),
            local_tree_reads: 0,
            pane_rects: [egui::Rect::NOTHING; 2],
            rail_rect: None,
            was_pending: false,
            seen_ok: 0,
            split: 0.5,
            focus: Side::Remote,
            ctx_menu: None,
            frames: 0,
            local_reload: Default::default(),
            dialog: None,
            queue: Default::default(),
            questions: Default::default(),
            password: None,
            typed_password: None,
            hostkey_refused: None,
            show_log: false,
            save_setting: "Ask".into(),
            seen_password: None,
            demo: false,
            events: vec![],
            agent: None,
        }
    }

    /// Sends a command to the tab's connection; a demo tab keeps it instead (it has no server).
    fn send_cmd(&mut self, c: Cmd) {
        if self.demo {
            self.demo_sent.push(c);
        } else {
            self.tab.send(c);
        }
    }

    /// Shows a remote folder (the agent tab after a request): listed anew.

    pub fn show_remote(&mut self, dir: &str) {
        if !self.demo {
            self.send_cmd(Cmd::List(dir.to_string()));
        }
    }

    /// A tab with made-up folders and files, without a connection (for screenshots).
    pub fn demo(id: u64, globals: Arc<Globals>) -> FileTab {
        let site = Site { name: "web01".into(), host: "web01.example.com".into(), user: "deploy".into(), protocol: crate::ftp::model::Protocol::Sftp, ..Default::default() };
        let tab = Arc::new(Tab::open_idle(id, site.clone(), globals.clone()));
        let mut ft = Self::with_tab(id, site, globals, tab, PathBuf::new());
        ft.demo = true;
        let day = 86_400;
        let now = chrono::Local::now().timestamp();
        let f = |name: &str, size: u64, age: i64| Entry { name: name.into(), size, modified: Some(now - age), perms: "-rw-r--r--".into(), owner: "deploy www-data".into(), ..Default::default() };
        let d = |name: &str, age: i64| Entry { name: name.into(), is_dir: true, modified: Some(now - age), perms: "drwxr-xr-x".into(), owner: "deploy www-data".into(), ..Default::default() };
        ft.local.dir = PathBuf::from(if cfg!(windows) { "C:\\Users\\demo\\Projects\\website" } else { "/home/demo/projects/website" }); // i18n-ok
        ft.local.entries = vec![d("assets", 3 * day), d("css", 2 * day), d("js", 5 * day), f("index.html", 18_204, 3600), f("about.html", 9_871, 2 * day), f("favicon.ico", 4_286, 90 * day), f("robots.txt", 68, 40 * day), f("sitemap.xml", 2_311, day)];
        ft.local.error = None;
        ft.local.view.path_edit = ft.local.dir.display().to_string();
        {
            let mut s = lock(&ft.tab.shared);
            s.state = Some(ConnState::Connected);
            s.remote_dir = "/var/www/html".into(); // i18n-ok
            s.remote_entries = Some(vec![d("assets", 3 * day), d("css", 12 * day), d("uploads", 7200), f(".htaccess", 412, 200 * day), f("index.html", 17_950, 6 * day), f("about.html", 9_871, 6 * day), f("wp-config.php", 3_120, 30 * day)]);
            s.remote_version = 1;
            s.log(LogKind::Status, t("ftp.sess.connected"));
        }
        {
            let mut s = lock(&ft.tab.shared);
            let entries = s.remote_entries.clone().unwrap_or_default();
            let dir = |n: &str| Entry { name: n.into(), is_dir: true, ..Default::default() };
            s.tree.fill("/", &[dir("etc"), dir("home"), dir("srv"), dir("var")]);
            s.tree.fill("/var", &[dir("backups"), dir("log"), dir("www")]);
            s.tree.fill("/var/www", &[dir("html"), dir("staging")]);
            s.tree.fill("/var/www/html", &entries);
        }
        ft.sync_remote();
        ft.remote_view.selected.insert("index.html".into());
        ft.demo_queue();
        ft
    }

    /// Made-up jobs and files in the queue (for screenshots): an upload running with three
    /// files on the way, a download waiting behind it, one failed and a few finished files.
    fn demo_queue(&mut self) {
        use crate::ftp::session::{Job, JobKind, QueueItem};
        let now = Instant::now();
        let mut s = lock(&self.tab.shared);
        let up = |id: u64, name: &str, size: u64, done: u64, state: ItemState, job: u64| {
            let mut it = QueueItem::new(id, Direction::Upload, PathBuf::from(format!("C:\\Users\\demo\\Projects\\website\\assets\\{name}")), format!("/var/www/html/assets/{name}"), size); // i18n-ok
            it.transferred = done;
            it.state = state;
            it.job = job;
            it.speed = if done > 0 { 1_350_000.0 } else { 0.0 };
            it.status = if done > 0 { tf("ftp.queue.demo_status", &[("pct", &(done * 100 / size.max(1)))]) } else { String::new() };
            it
        };
        s.jobs.push(Job { id: 1, kind: JobKind::Upload, title: format!("{}: assets", t("ftp.sess.job_upload")), files_total: 48, bytes_total: 52_400_000, files_done: 17, bytes_done: 18_900_000, failed: 1, scanning: false, started: Some(now - Duration::from_secs(43)) }); // i18n-ok
        s.jobs.push(Job { id: 2, kind: JobKind::Download, title: format!("{}: uploads", t("ftp.sess.job_download")), files_total: 212, bytes_total: 310_000_000, files_done: 0, bytes_done: 0, failed: 0, scanning: false, started: None }); // i18n-ok
        s.next_job = 3;
        s.queue.push(up(101, "hero-background.jpg", 4_812_000, 3_100_000, ItemState::Active, 1));
        s.queue.push(up(102, "team-photo.png", 2_204_000, 640_000, ItemState::Active, 1));
        s.queue.push(up(103, "intro-video.mp4", 28_400_000, 9_800_000, ItemState::Active, 1));
        for (k, n) in ["logo.svg", "icons.woff2", "gallery-01.jpg", "gallery-02.jpg"].iter().enumerate() {
            s.queue.push(up(104 + k as u64, n, 380_000 + k as u64 * 90_000, 0, ItemState::Queued, 1));
        }
        let mut f = up(90, "thumbs.db", 24_576, 0, ItemState::Failed(t("ftp.queue.demo_error").into()), 1);
        f.finished = Some(chrono::Local::now());
        s.failed.push(f);
        for (k, n) in ["main.css", "app.js", "fonts.css"].iter().enumerate() {
            let mut d = up(80 + k as u64, n, 12_000 + k as u64 * 4_000, 0, ItemState::Done, 1);
            d.finished = Some(chrono::Local::now());
            s.done.push(d);
        }
    }

    /// A question shown over the preview (screenshots): `ftp-exists`, `ftp-hostkey`, `ftp-password`.
    pub fn demo_question(&mut self, what: &str) {
        match what {
            "ftp-exists" => {
                let (tx, _) = std::sync::mpsc::channel();
                let local = self.local.dir.join("index.html");
                let mut item = crate::ftp::session::QueueItem::new(1, Direction::Upload, local, "/var/www/html/index.html".into(), 18_204); // i18n-ok
                item.state = ItemState::Asking;
                let now = chrono::Local::now().timestamp();
                lock(&self.tab.shared).questions.push_back(crate::ftp::session::Question::Exists { item, target_size: 17_950, target_time: Some(now - 6 * 86_400), source_time: Some(now - 3600), reply: tx });
            }
            "ftp-hostkey" => {
                self.hostkey_refused = Some(crate::ftp::session::HostKeyRefusal {
                    key: "sftp:web01.example.com:22".into(), // i18n-ok
                    fingerprint: "SHA256:q3RkT1Xb0m4LwZcJ8yV7nE2aPfG5hD9sUoK6iBxN1tY".into(), // i18n-ok
                    old: "SHA256:Lm8Zp2Qe7RvT4wYx1Kc9Nb3Hd6Fg5Js0Au2Ei7Oy4Wq".into(), // i18n-ok
                    in_ftp_json: true,
                })
            }
            "ftp-password" => self.password = Some(dialogs::PasswordAsk::new("Ask", true)),
            _ => {}
        }
    }

    fn hidden(&self) -> bool {
        self.globals.settings().show_hidden_local
    }

    /// Transfers running or waiting, or a deletion in progress.
    pub fn busy(&self) -> bool {
        if self.demo {
            return false;
        }
        let s = lock(&self.tab.shared);
        !s.queue.is_empty() || s.deleting || s.del.active
    }

    /// Transfers running or waiting (for the "close anyway?" question).
    pub fn pending(&self) -> usize {
        lock(&self.tab.shared).queue.len()
    }

    /// Stops the tab's workers (running transfers are cancelled).
    pub fn close(&self) {
        self.tab.close();
    }

    fn sync_remote(&mut self) {
        let s = lock(&self.tab.shared);
        if s.remote_version == self.remote_version {
            return;
        }
        self.remote_version = s.remote_version;
        self.remote_entries = s.remote_entries.clone().unwrap_or_default();
        self.remote_error = s.remote_error.clone();
        if self.remote_dir != s.remote_dir {
            let old = std::mem::replace(&mut self.remote_dir, s.remote_dir.clone());
            remote_moved(&mut self.remote_trail, self.remote_step.take(), &old, &self.remote_dir);
            self.remote_view.selected.clear();
            self.remote_view.anchor = None;
            self.remote_view.filter.clear();
            if self.history.last() != Some(&self.remote_dir) {
                self.history.push(self.remote_dir.clone());
                if self.history.len() > 30 {
                    self.history.remove(0);
                }
            }
        } else if self.remote_error.is_some() {
            // the folder a step led to cannot be shown: it is left out of the history
            if let Some((forward, _)) = self.remote_step.take() {
                self.remote_trail.forget(forward);
            }
        }
        self.remote_view.path_edit = self.remote_dir.clone();
        let names: HashSet<&String> = self.remote_entries.iter().map(|e| &e.name).collect();
        self.remote_view.selected.retain(|n| names.contains(n));
    }

    /// An upload target for the editor: saving puts the file at the top of this tab's queue.
    fn editor_handle(&self) -> crate::editor::RemoteHandle {
        let weak = Arc::downgrade(&self.tab);
        crate::editor::RemoteHandle::new(move |local, remote_path| {
            let Some(tab) = weak.upgrade() else { return false };
            if !tab.alive.load(Ordering::SeqCst) {
                return false;
            }
            let size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
            let mut it = tab.new_item(Direction::Upload, local, remote_path, size);
            // the person saved exactly this file: replace the server's copy without asking
            it.force_overwrite = true;
            it.priority = true;
            tab.add(vec![it]);
            true
        })
    }

    /// Every frame, also while another tab is shown: scheduling, refreshes after transfers,
    /// files to open. Returns what the app has to do.
    pub fn poll(&mut self) -> Vec<FileEvent> {
        self.sync_remote();
        self.queue.track(&self.tab);
        if self.demo {
            return std::mem::take(&mut self.events);
        }
        self.tab.schedule();
        let hidden = self.hidden();
        // the queue ran empty: a sound if files went through (not when everything was cancelled)
        let (pending, ok) = {
            let s = lock(&self.tab.shared);
            (s.queue.len(), s.finished_ok)
        };
        if transfers_done(&mut self.was_pending, &mut self.seen_ok, pending, ok) {
            self.events.push(FileEvent::TransfersDone);
        }
        {
            let mut s = lock(&self.tab.shared);
            // an agent tab never asks the person for the key's password
            if std::mem::take(&mut s.auth_failed) && self.password.is_none() && self.agent.is_none() {
                self.password = Some(dialogs::PasswordAsk::new(&self.save_setting, true));
                self.typed_password = None;
            }
            if let Some(r) = s.hostkey_refused.take() {
                self.hostkey_refused = Some(r);
            }
            // a typed password worked: the app keeps it (and saves it in the vault if wanted)
            if s.state() == ConnState::Connected && s.remote_entries.is_some() {
                if let Some((password, save)) = self.typed_password.take() {
                    self.events.push(FileEvent::Password { password, save });
                }
            }
        }
        let (remote_changed, local_changed, opens, edits, deleted) = {
            let mut s = lock(&self.tab.shared);
            (std::mem::take(&mut s.remote_changed), std::mem::take(&mut s.local_changed), std::mem::take(&mut s.to_open), std::mem::take(&mut s.to_edit), std::mem::take(&mut s.deleted))
        };
        // the shown folder (or one above it) was deleted: go to what is left
        if let Some(d) = deleted.iter().find(|d| self.remote_dir == **d || self.remote_dir.starts_with(&format!("{}/", d.trim_end_matches('/')))) {
            self.send_cmd(Cmd::List(remote::parent(d)));
        } else if remote_changed.iter().any(|d| *d == self.remote_dir) {
            self.send_cmd(Cmd::List(self.remote_dir.clone()));
        }
        // many small files finish many times a second: the folder is read again twice a second at most
        let asked = local_changed.iter().any(|d| *d == self.local.dir);
        if self.local_reload.due(Instant::now(), asked, Duration::from_millis(500)) {
            self.local.reload(hidden);
        }
        if self.local_reload.waiting() {
            self.tab.globals.ctx.request_repaint_after(Duration::from_millis(500));
        }
        for (l, _) in opens {
            if let Err(e) = local::open_with_default(&l) {
                self.events.push(FileEvent::Error(tf("ftp.view.open_failed", &[("error", &e)])));
            }
        }
        for (l, r) in edits {
            let title = format!("{} @ {}", remote::file_name(&r), self.site.host);
            self.events.push(FileEvent::OpenEditor { local: l, remote: Some((self.editor_handle(), r)), title });
        }
        std::mem::take(&mut self.events)
    }

    /// Draws the tab into `ui` (the space below the tab bar).
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Vec<FileEvent> {
        self.frames += 1;
        let mut acts: Vec<Act> = vec![];
        let p = theme::pal();
        egui::Panel::top(egui::Id::new(("ftp_toolbar", self.id))).frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4))).show_separator_line(false).show(ui, |ui| {
            self.toolbar(ui, &mut acts);
        });
        if let Some(m) = &self.agent {
            let c = Color32::from_rgb(150, 110, 255);
            egui::Panel::top(egui::Id::new(("ftp_agent", self.id))).frame(egui::Frame::new().fill(c.gamma_multiply(0.10)).inner_margin(egui::Margin::symmetric(10, 4))).show_separator_line(false).show(ui, |ui| {
                ui.label(RichText::new(format!("🔑 {}", tf("agents.ui.strip", &[("key", &m.key_name)]))).color(c));
            });
        }
        let pane_frame = egui::Frame::new().inner_margin(egui::Margin::same(4));
        if self.show_log {
            egui::Panel::top(egui::Id::new(("ftp_log", self.id))).resizable(true).default_size(110.0).min_size(40.0).frame(pane_frame).show(ui, |ui| {
                self.log_panel(ui);
            });
        }
        // the rest: the two lists above, the queue below (its height dragged at the line between)
        let full = ui.available_rect_before_wrap();
        // the lists keep at least LISTS_MIN; in a small area (an SSH tab's "Both") the queue gets less
        const LISTS_MIN: f32 = 160.0;
        let queue_max = (full.height() * 0.75).min(full.height() - LISTS_MIN).max(34.0);
        let queue_h = if self.queue.open { self.queue.height.clamp(34.0_f32.min(queue_max), queue_max) } else { 34.0 };
        let split = (full.bottom() - queue_h).round();
        let lists = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), split - 3.0));
        let queue_rect = egui::Rect::from_min_max(egui::pos2(full.left(), split + 3.0), full.max);
        if self.queue.open {
            let handle = egui::Rect::from_min_max(egui::pos2(full.left(), split - 3.0), egui::pos2(full.right(), split + 3.0));
            let r = ui.interact(handle, egui::Id::new(("ftp_queue_split", self.id)), Sense::drag());
            if r.dragged() {
                self.queue.height = (queue_h - r.drag_delta().y).clamp(34.0_f32.min(queue_max), queue_max);
            }
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            let c = if r.hovered() || r.dragged() { p.accent } else { p.border };
            ui.painter().hline(full.x_range(), split, egui::Stroke::new(if r.hovered() || r.dragged() { 2.0 } else { 1.0 }, c));
        } else {
            ui.painter().hline(full.x_range(), split, egui::Stroke::new(1.0, p.border));
        }
        let press = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
        ui.scope_builder(egui::UiBuilder::new().max_rect(lists), |ui| {
            ui.set_clip_rect(lists.intersect(ui.clip_rect()));
            // two cards with a gap: local on the left, the server on the right; the gap is the grip
            let area = lists.shrink2(Vec2::new(4.0, 4.0)).round_ui();
            let (lr, grip, rr) = split_rects(area, self.split, 10.0);
            let g = ui.interact(grip, egui::Id::new(("ftp_split", self.id)), Sense::click_and_drag());
            if g.dragged() {
                if let Some(pos) = ui.ctx().pointer_latest_pos() {
                    let avail = (area.width() - 10.0).max(1.0);
                    self.split = ((pos.x - area.left() - 5.0) / avail).clamp(0.1, 0.9);
                }
            }
            if g.double_clicked() {
                self.split = 0.5;
            }
            let hot = g.hovered() || g.dragged();
            if hot {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let x = grip.center().x;
                ui.painter().vline(x, (grip.center().y - 18.0)..=(grip.center().y + 18.0), egui::Stroke::new(3.0, p.accent));
            }
            g.on_hover_text(t("ftp.view.split_hint"));
            ui.scope_builder(egui::UiBuilder::new().max_rect(lr), |ui| {
                let focused = self.focus == Side::Local;
                pane_card(ui, focused, |ui| self.local_pane(ui, &mut acts));
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(rr), |ui| {
                let focused = self.focus == Side::Remote;
                pane_card(ui, focused, |ui| self.remote_pane(ui, &mut acts));
            });
        });
        if let Some(pos) = press {
            if self.pane_rects[0].contains(pos) {
                self.focus = Side::Local;
            } else if self.pane_rects[1].contains(pos) {
                self.focus = Side::Remote;
            }
        }
        // the mouse's back and forward buttons step through the folders of the list under it
        if let Some((forward, pos)) = step_pressed(ui) {
            if self.dialog.is_none() && self.pane_rects[0].contains(pos) {
                acts.push(Act::Step(Side::Local, forward));
            } else if self.dialog.is_none() && self.pane_rects[1].contains(pos) {
                acts.push(Act::Step(Side::Remote, forward));
            }
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(queue_rect.shrink2(Vec2::new(6.0, 2.0))), |ui| {
            ui.set_clip_rect(queue_rect.intersect(ui.clip_rect()));
            crate::ftp::queue::queue_panel(ui, &self.tab, &mut self.queue);
        });
        let ctx = ui.ctx().clone();
        self.drag_ui(&ctx, &mut acts);
        self.explorer_drop(&ctx);
        self.windows(&ctx, &mut acts);
        self.apply(acts);
        std::mem::take(&mut self.events)
    }

    /// The narrow server list of the sidebar's SFTP section: same connection and folder as the
    /// tab's own view. `alone`: that view is not on screen, so its menu and questions show from here.
    /// `focused`: the sidebar was clicked last, so the list keys (F5, Delete, Enter, arrows ...) are its.
    pub fn side_ui(&mut self, ui: &mut egui::Ui, alone: bool, focused: bool) -> Vec<FileEvent> {
        self.keys_in_sidebar = focused;
        // counted once per frame: by `ui` when the tab's view is drawn too
        if alone {
            self.frames += 1;
        }
        let mut acts: Vec<Act> = vec![];
        if let Some((forward, pos)) = step_pressed(ui) {
            if self.dialog.is_none() && ui.max_rect().contains(pos) {
                acts.push(Act::Step(Side::Remote, forward));
            }
        }
        let state = lock(&self.tab.shared).state();
        ui.horizontal(|ui| {
            if ui.small_button("⬆").on_hover_text(t("ftp.ui.pane.parent")).clicked() {
                acts.push(Act::Up(Side::Remote));
            }
            let hist = self.history.clone();
            ui.menu_button("🕘", |ui| {
                for h in hist.iter().rev() {
                    if ui.button(h).clicked() {
                        acts.push(Act::Goto(Side::Remote, h.clone()));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(t("ftp.view.recent_dirs"));
            if ui.small_button("⟳").on_hover_text(t("ftp.ui.menu.refresh")).clicked() {
                acts.push(Act::Refresh(Side::Remote));
            }
            let r = ui.add(egui::TextEdit::singleline(&mut self.remote_view.path_edit).desired_width(f32::INFINITY));
            if r.lost_focus() && enter_taken(ui) {
                acts.push(Act::Goto(Side::Remote, self.remote_view.path_edit.clone()));
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.remote_view.filter).hint_text(t("ftp.view.filter")).desired_width(f32::INFINITY));
        self.state_lines(ui, &state, &mut acts);
        self.tree_ui(ui, TreePlace::Side, &mut acts);
        // the status line may take two lines in the narrow sidebar
        let avail = (ui.available_height() - 44.0).max(40.0);
        let parent_row = self.remote_dir != "/" && !self.remote_dir.is_empty();
        let mut drop: Option<DropTo> = None;
        let (drag_from, dragged) = self.drag_names();
        let connected = state == ConnState::Connected;
        // its own rename, typing and scrolling; the rest is the tab's list state
        let mut v = std::mem::take(&mut self.side_view);
        v.sort = self.remote_view.sort;
        v.selected = std::mem::take(&mut self.remote_view.selected);
        v.anchor = self.remote_view.anchor;
        v.cursor = self.remote_view.cursor;
        v.filter = std::mem::take(&mut self.remote_view.filter);
        let table = ui.allocate_ui(Vec2::new(ui.available_width(), avail), |ui| {
            let lt = ListTarget { drag_from, focused, drop_dir: &mut drop, dragged: &dragged, can_drag: connected, compact: true };
            file_table(ui, ("ftp_side_table", self.id), &self.remote_entries, &mut v, Side::Remote, parent_row, false, &mut acts, lt);
        });
        free_space_menu(ui, table.response.rect, Side::Remote, &mut acts);
        self.remote_view.sort = v.sort;
        self.remote_view.selected = std::mem::take(&mut v.selected);
        self.remote_view.anchor = v.anchor;
        self.remote_view.cursor = v.cursor;
        self.remote_view.filter = std::mem::take(&mut v.filter);
        self.side_view = v;
        status_line(ui, &self.remote_entries, &self.remote_view.selected);
        if let Some(d) = drop {
            self.drop_dir = Some((Side::Remote, d));
        }
        let menu = acts.iter().any(|a| matches!(a, Act::Menu(..)));
        if alone {
            let ctx = ui.ctx().clone();
            // the tab's own view is not drawn: a drag from this list ends here
            self.drag_ui(&ctx, &mut acts);
            self.windows(&ctx, &mut acts);
        }
        self.apply(acts);
        if menu {
            if let Some(m) = self.ctx_menu.as_mut() {
                m.side_list = true;
            }
        }
        std::mem::take(&mut self.events)
    }

    /// Screenshots: the right-click menu of the server list open at `pos`.
    pub fn demo_menu(&mut self, pos: egui::Pos2) {
        let items: Vec<Entry> = self.remote_entries.iter().filter(|e| self.remote_view.selected.contains(&e.name)).cloned().collect();
        self.ctx_menu = Some(CtxMenu { side: Side::Remote, items, pos, opened: u64::MAX, side_list: false });
    }

    /// Forgets an open right-click menu (its list is no longer on screen).
    pub fn drop_menu(&mut self) {
        self.ctx_menu = None;
    }

    /// The connection state above the server list (connecting, failed, a running job).
    /// The server's folder tree above a list: a header with the fold button, the folders, and a
    /// line below to drag its height. A click opens a folder, the arrow unfolds it (reading its
    /// sub-folders when not known yet); while dragging, a folder under the pointer is the target.
    fn tree_ui(&mut self, ui: &mut egui::Ui, place: TreePlace, acts: &mut Vec<Act>) {
        let k = place.index();
        let side = place.side();
        self.tree_rows.retain(|(pl, ..)| *pl != place);
        self.tree_fold[k] = None;
        if side == Side::Remote && self.remote_dir.is_empty() {
            return;
        }
        let p = theme::pal();
        let lay = self.globals.favs().tree;
        let (h, folded) = match place {
            TreePlace::Tab => (lay.tab_h, lay.tab_folded),
            TreePlace::Side => (lay.side_h, lay.side_folded),
            TreePlace::Local => (lay.local_h, lay.local_folded),
        };
        // the header: a triangle and the title, the whole line folds and unfolds
        let (head, fold) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::click());
        if fold.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let c = if fold.hovered() { p.text } else { p.weak };
        tree_triangle(ui.painter(), egui::pos2(head.left() + 9.0, head.center().y), !folded, c);
        ui.painter().text(egui::pos2(head.left() + 20.0, head.center().y), egui::Align2::LEFT_CENTER, t("ftp.tree.title"), egui::FontId::proportional(12.0), c);
        let fold = fold.on_hover_text(t(if folded { "ftp.tree.unfold" } else { "ftp.tree.fold" }));
        self.tree_fold[k] = Some(fold.rect);
        if fold.clicked() {
            self.globals.edit_favs(|f| match place {
                TreePlace::Tab => f.tree.tab_folded = !folded,
                TreePlace::Side => f.tree.side_folded = !folded,
                TreePlace::Local => f.tree.local_folded = !folded,
            });
        }
        if folded {
            return;
        }
        const ROW: f32 = 20.0;
        // the list below keeps most of the room
        let max_h = (ui.available_height() * 0.4).max(2.0 * ROW);
        let h = h.clamp(2.0 * ROW, max_h);
        let (drag_from, dragged) = self.drag_names();
        let hidden = self.hidden();
        let (sources, rows, busy): (Vec<String>, Vec<tree::TreeRow>, Vec<String>) = if side == Side::Remote {
            let mut s = lock(&self.tab.shared);
            let sources = if drag_from == Some(Side::Remote) { dragged.iter().map(|n| remote::join(&self.remote_dir, n)).collect() } else { vec![] };
            let rows = tree::rows(&s.tree, &self.remote_dir, hidden);
            // the queue's paths only while something of the server is dragged (they are many)
            let busy = if drag_from == Some(Side::Remote) { s.busy_remote_paths() } else { vec![] };
            // an unfolded folder nothing is known of (after a refresh or a new connection) is read
            let unread: Vec<String> = if s.state() == ConnState::Connected || self.demo {
                rows.iter().filter(|r| r.open && s.tree.expanded.contains(&r.path) && s.tree.node(&r.path).is_none()).map(|r| r.path.clone()).collect()
            } else {
                vec![]
            };
            for path in &unread {
                s.tree.set_loading(path);
            }
            drop(s);
            for path in unread {
                self.send_cmd(Cmd::ListDirs(path));
            }
            (sources, rows, busy)
        } else {
            self.load_local_tree();
            let sources = if drag_from == Some(Side::Local) { dragged.iter().map(|n| local::tree_path(&local::child(&self.local.dir, n))).collect() } else { vec![] };
            let mut rows = tree::rows(&self.local_tree, &local::tree_path(&self.local.dir), hidden);
            // on Windows the drives hang below an invisible root
            if cfg!(windows) {
                rows.retain(|r| r.depth > 0);
                for r in rows.iter_mut() {
                    r.depth -= 1;
                }
            }
            (sources, rows, vec![])
        };
        let cache_empty = |this: &Self, path: &str| -> bool {
            if side == Side::Remote {
                lock(&this.tab.shared).tree.node(path).and_then(|n| n.dirs.as_ref()).is_some_and(|d| d.is_empty())
            } else {
                this.local_tree.node(path).and_then(|n| n.dirs.as_ref()).is_some_and(|d| d.is_empty())
            }
        };
        let pointer = ui.ctx().pointer_latest_pos();
        let mut toggle: Option<(String, bool)> = None;
        let mut goto: Option<String> = None;
        let mut target: Option<String> = None;
        let mut drawn = vec![];
        // the folder its list shows: the tree jumps to it when another one opens
        let current = if side == Side::Local { local::tree_path(&self.local.dir) } else { self.remote_dir.clone() };
        let scroll = self.tree_scrolled[k] != current;
        let mut scrolled = false;
        egui::ScrollArea::vertical().id_salt(("ftp_tree", self.id, k)).max_height(h).min_scrolled_height(h).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in &rows {
                let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
                let x = rect.left() + 4.0 + row.depth as f32 * 12.0;
                let arrow = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(14.0, ROW));
                let known_empty = cache_empty(self, &row.path);
                let under = pointer.is_some_and(|q| rect.contains(q) && ui.clip_rect().contains(q));
                let ok = under && match drag_from {
                    Some(f) if f == side => tree::move_target_ok(&sources, &row.path) && !tree::target_in_use(&row.path, &busy),
                    Some(_) => true,
                    None => false,
                };
                if under && ok {
                    target = Some(row.path.clone());
                    ui.painter().rect_filled(rect, 3.0, p.accent.gamma_multiply(0.30));
                    ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                } else if row.current {
                    ui.painter().rect_filled(rect, 3.0, p.accent_soft);
                } else if r.hovered() {
                    ui.painter().rect_filled(rect, 3.0, theme::tint(p.card, p.text, 0.09));
                }
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                if !known_empty || row.open {
                    tree_triangle(&painter, arrow.center(), row.open, p.weak);
                }
                let icon = egui::Rect::from_min_size(egui::pos2(arrow.right() + 2.0, rect.center().y - 6.0), Vec2::new(14.0, 11.0));
                painter.rect_filled(icon, 1.5, C_DIR);
                let mut name = row.name.clone();
                if row.loading {
                    name.push_str("  …");
                }
                let color = if row.error.is_some() { p.danger } else { p.text };
                painter.text(egui::pos2(icon.right() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.5), color);
                let r = match &row.error {
                    Some(e) => r.on_hover_text(e),
                    None => r,
                };
                if r.clicked() {
                    if r.interact_pointer_pos().is_some_and(|q| q.x <= arrow.right()) {
                        toggle = Some((row.path.clone(), !row.open));
                    } else {
                        goto = Some(row.path.clone());
                    }
                }
                // (the first frames only measure: their rects are not real yet)
                if row.current && scroll && rect.is_finite() {
                    r.scroll_to_me_animation(Some(Align::Center), egui::style::ScrollAnimation::none());
                    scrolled = true;
                }
                // only rows the person can see count as drawn
                if ui.clip_rect().contains_rect(rect) {
                    drawn.push((place, row.path.clone(), rect, arrow));
                }
            }
        });
        self.tree_rows.extend(drawn);
        if scrolled {
            self.tree_scrolled[k] = current;
        }
        // the line below: drag to change the height
        let (line, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::drag());
        if r.dragged() {
            let nh = (h + r.drag_delta().y).clamp(2.0 * ROW, max_h).round();
            self.globals.edit_favs(|f| match place {
                TreePlace::Tab => f.tree.tab_h = nh,
                TreePlace::Side => f.tree.side_h = nh,
                TreePlace::Local => f.tree.local_h = nh,
            });
        }
        let hot = r.hovered() || r.dragged();
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        ui.painter().hline(line.x_range(), line.center().y, egui::Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
        // a path of the tree as the list of `side` takes it
        let shown = |path: &str| if side == Side::Local { local::from_tree_path(path).display().to_string() } else { path.to_string() };
        if let (Some((path, open)), Side::Local) = (&toggle, side) {
            // read from the disk when drawn next
            if *open {
                self.local_tree.expanded.insert(path.clone());
            } else {
                self.local_tree.expanded.remove(path);
            }
        } else if let Some((path, open)) = toggle {
            let mut s = lock(&self.tab.shared);
            if open {
                s.tree.expanded.insert(path.clone());
                // (a folder still "loading" is asked again: its answer may never come)
                let known = s.tree.node(&path).is_some_and(|n| n.dirs.is_some());
                if !known {
                    s.tree.set_loading(&path);
                    drop(s);
                    self.send_cmd(Cmd::ListDirs(path));
                }
            } else {
                s.tree.expanded.remove(&path);
            }
        }
        if let Some(path) = goto {
            acts.push(Act::Goto(side, shown(&path)));
        }
        if let Some(path) = target {
            self.drop_dir = Some((side, DropTo::Path(shown(&path))));
        }
    }

    /// Reads from the disk what the local tree shows open but does not know yet: the drives, the
    /// chain to the open folder and the unfolded folders (each once, until the list is refreshed
    /// or opens another folder).
    fn load_local_tree(&mut self) {
        // the open folder is read by the list anyway (also after a new folder, a rename or a
        // deletion here): its folders come from there, and folders gone from it are forgotten
        if self.local_tree_dir != self.local.dir || self.local_tree_reads != self.local.reads {
            self.local_tree_dir = self.local.dir.clone();
            self.local_tree_reads = self.local.reads;
            if self.local.error.is_none() && !self.local.dir.as_os_str().is_empty() {
                let here = local::tree_path(&self.local.dir);
                let before = self.local_tree.node(&here).and_then(|n| n.dirs.clone()).unwrap_or_default();
                self.local_tree.fill(&here, &self.local.entries);
                let now = self.local_tree.node(&here).and_then(|n| n.dirs.clone()).unwrap_or_default();
                for gone in before.iter().filter(|d| !now.contains(d)) {
                    self.local_tree.forget(&format!("{here}/{gone}"));
                }
            }
        }
        if self.local_tree.node("/").is_none() && cfg!(windows) {
            self.local_tree.fill("/", &local::tree_roots());
        }
        let current = local::tree_path(&self.local.dir);
        let hidden = self.hidden();
        // a few rounds: a folder read may show further open folders below it
        for _ in 0..64 {
            let missing: Vec<String> = tree::rows(&self.local_tree, &current, hidden)
                .into_iter()
                .filter(|r| r.open && self.local_tree.node(&r.path).is_none_or(|n| n.dirs.is_none() && n.error.is_none()))
                .map(|r| r.path)
                .collect();
            if missing.is_empty() {
                break;
            }
            for path in missing {
                match local::subdirs(&local::from_tree_path(&path)) {
                    Ok(e) => self.local_tree.fill(&path, &e),
                    Err(e) => self.local_tree.set_error(&path, e),
                }
            }
        }
    }

    fn state_lines(&self, ui: &mut egui::Ui, state: &ConnState, acts: &mut Vec<Act>) {
        let p = theme::pal();
        match state {
            ConnState::Connecting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("ftp.ui.pane.connecting"));
                });
            }
            ConnState::Busy(m) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(m);
                });
            }
            ConnState::Failed(e) => {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(p.danger, tf("ftp.ui.pane.connect_failed", &[("error", e)]));
                    if ui.button(t("ftp.ui.retry")).clicked() {
                        acts.push(Act::Reconnect);
                    }
                });
            }
            ConnState::Disconnected => {
                ui.horizontal(|ui| {
                    ui.weak(t("ftp.ui.pane.disconnected"));
                    if ui.button(t("ftp.ui.quick.connect")).clicked() {
                        acts.push(Act::Reconnect);
                    }
                });
            }
            ConnState::Connected => {
                if let Some(e) = &self.remote_error {
                    ui.colored_label(p.danger, e);
                }
            }
        }
        // a longer job of the browsing connection (deleting, reading folders)
        let task = lock(&self.tab.shared).task.clone().filter(|t| t.finished.is_none());
        if let Some(tk) = task {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(&tk.title).strong());
                ui.add(egui::Label::new(RichText::new(&tk.current).weak()).truncate());
            });
        }
    }

    /// The right-click menu, the file questions, the password question and a refused host key.
    fn windows(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        self.ctx_menu_window(ctx, acts);
        if let Some(d) = dialogs::file_dialog(ctx, &mut self.dialog) {
            self.confirm_dialog(d);
        }
        if let Some(ask) = self.password.as_mut() {
            match dialogs::password_modal(ctx, &self.site, ask) {
                Some(true) => {
                    let ask = self.password.take().unwrap_or_else(|| dialogs::PasswordAsk::new(&self.save_setting, false));
                    if !self.demo {
                        self.reopen_with(ask.pass, ask.save);
                    }
                }
                Some(false) => {
                    self.password = None;
                    lock(&self.tab.shared).state = Some(ConnState::Failed(t("ftp.pw.cancelled").into()));
                }
                None => {}
            }
        } else if let Some(r) = self.hostkey_refused.clone() {
            match dialogs::hostkey_refused_modal(ctx, &r, &self.site.display()) {
                Some(true) => self.hostkey_refused = None,
                Some(false) => {
                    // the person removes the key accepted before; the next connection asks anew
                    self.globals.untrust(&r.key);
                    lock(&self.tab.shared).session_trust.retain(|(k, _)| *k != r.key);
                    self.hostkey_refused = None;
                    if !self.demo {
                        self.send_cmd(Cmd::Connect);
                    }
                }
                None => {}
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let state = lock(&self.tab.shared).state();
        let connected = state == ConnState::Connected;
        ui.horizontal_wrapped(|ui| {
            if ui.button(t("ftp.ui.toolbar.refresh")).clicked() {
                acts.push(Act::Refresh(Side::Local));
                acts.push(Act::Refresh(Side::Remote));
            }
            ui.separator();
            let lsel: Vec<Entry> = self.local.entries.iter().filter(|e| self.local.view.selected.contains(&e.name)).cloned().collect();
            let rsel: Vec<Entry> = self.remote_entries.iter().filter(|e| self.remote_view.selected.contains(&e.name)).cloned().collect();
            if ui.add_enabled(connected && !lsel.is_empty(), egui::Button::new(t("ftp.ui.ctx.upload"))).on_hover_text(t("ftp.view.upload_hint")).on_disabled_hover_text(t("ftp.view.upload_hint")).clicked() {
                acts.push(Act::Transfer(Side::Local, lsel));
            }
            if ui.add_enabled(connected && !rsel.is_empty(), egui::Button::new(t("ftp.ui.ctx.download"))).on_hover_text(t("ftp.view.download_hint")).on_disabled_hover_text(t("ftp.view.download_hint")).clicked() {
                acts.push(Act::Transfer(Side::Remote, rsel));
            }
            ui.separator();
            let paused = lock(&self.tab.shared).paused;
            let label = if paused { t("ftp.ui.job.resume") } else { t("ftp.ui.job.pause") };
            if ui.button(label).on_hover_text(t("ftp.ui.toolbar.queue_hint")).clicked() {
                let mut s = lock(&self.tab.shared);
                s.paused = !paused;
                s.gave_up = None;
            }
            if ui.button(t("ftp.ui.toolbar.cancel")).on_hover_text(t("ftp.ui.toolbar.cancel_hint")).clicked() {
                let mut s = lock(&self.tab.shared);
                for i in &s.queue {
                    i.cancel.store(true, Ordering::SeqCst);
                }
                s.queue.retain(|i| i.state != ItemState::Queued);
            }
            ui.separator();
            if matches!(state, ConnState::Connected | ConnState::Busy(_) | ConnState::Connecting) {
                if ui.button(t("ftp.ui.toolbar.disconnect")).clicked() {
                    acts.push(Act::Disconnect);
                }
            } else if ui.button(t("ftp.ui.toolbar.reconnect")).clicked() {
                acts.push(Act::Reconnect);
            }
            ui.toggle_value(&mut self.show_log, t("ftp.view.log")).on_hover_text(t("ftp.view.log_hint"));
            if ui.button(t("ftp.report.button")).on_hover_text(t("ftp.report.button_tip")).clicked() {
                ui.ctx().copy_text(self.diagnosis_report());
                self.events.push(FileEvent::Error(t("ftp.report.copied").into()));
            }
        });
    }

    /// A report for finding out why a connection or transfer fails: the server (no password),
    /// the state, the queue, the last errors, the settings and the log. From OSULZER FTP.
    pub fn diagnosis_report(&self) -> String {
        crate::ftp::diag::add_secret(&self.site.password);
        let site = &self.tab.site;
        let mut out = String::new();
        {
            let s = lock(&self.tab.shared);
            let mut line = |x: String| {
                out.push_str(&x);
                out.push('\n');
            };
            line(tf("ftp.report.header", &[("version", &env!("CARGO_PKG_VERSION"))]));
            line(tf("ftp.report.time", &[("time", &crate::i18n::fmt_datetime(&chrono::Local::now(), true))]));
            line(format!("System: {} {}", std::env::consts::OS, std::env::consts::ARCH)); // i18n-ok
            line(format!("Server: {} – {}", site.display(), site.url())); // i18n-ok
            line(tf("ftp.report.protocol", &[("protocol", &site.protocol.label())]));
            line(tf("ftp.report.user", &[("user", &site.effective_user()), ("password", &if site.password.is_empty() { "-" } else { "********" })]));
            line(tf("ftp.report.mode", &[("mode", &format!("{:?}", site.transfer_mode)), ("slots", &self.tab.slots())]));
            line(tf("ftp.report.state", &[("state", &format!("{:?}", s.state()))]));
            line(tf("ftp.report.folder", &[("folder", &s.remote_dir)]));
            line(tf("ftp.report.queue", &[("queued", &s.queue.len()), ("active", &s.active_count(None)), ("failed", &s.failed.len()), ("done", &s.done.len())]));
            for f in s.failed.iter().rev().take(10) {
                if let ItemState::Failed(e) = &f.state {
                    line(tf("ftp.report.failed_item", &[("file", &f.remote), ("error", e)]));
                }
            }
            line(tf("ftp.report.settings", &[("settings", &serde_json::to_string(&self.globals.settings()).unwrap_or_default())]));
            line(String::new());
        }
        out.push_str(&self.log_text());
        crate::ftp::diag::redact(&out)
    }

    /// The tab's message log as text (passwords hidden), for pasting into a chat.
    fn log_text(&self) -> String {
        let s = lock(&self.tab.shared);
        let mut out = tf("ftp.ui.log.header", &[("server", &self.tab.site.display()), ("url", &self.tab.site.url())]);
        out.push('\n');
        for l in &s.log {
            out.push_str(&crate::ftp::diag::redact(&format!("{} {:<8} {}\n", l.time, log_label(l.kind), l.text)));
        }
        out
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        // the count now, the lines in view when they are drawn: the log is not copied every frame
        let count = lock(&self.tab.shared).log.len();
        let p = theme::pal();
        let mut copy = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("ftp.view.log_title")).strong());
            if ui.small_button(t("ftp.ui.log.copy")).clicked() {
                copy = true;
            }
        });
        egui::ScrollArea::vertical().id_salt(("ftp_log_scroll", self.id)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, 16.0, count, |ui, range| {
            let lines: Vec<_> = lock(&self.tab.shared).log.iter().skip(range.start).take(range.len()).cloned().collect();
            for l in &lines {
                let color = match l.kind {
                    LogKind::Status => ui.visuals().text_color(),
                    LogKind::Command => p.accent,
                    LogKind::Reply => p.ok,
                    LogKind::Error => p.danger,
                };
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&l.time).weak().monospace()).selectable(true));
                    ui.add(egui::Label::new(RichText::new(log_label(l.kind)).color(color).monospace()).selectable(true));
                    ui.add(egui::Label::new(RichText::new(&l.text).color(color)).selectable(true));
                });
            }
        });
        if copy {
            let text = self.log_text();
            ui.ctx().copy_text(text);
        }
    }

    /// Where the running drag started and the names it carries.
    fn drag_names(&self) -> (Option<Side>, Vec<String>) {
        match &self.drag {
            Some((s, items)) => (Some(*s), items.iter().map(|e| e.name.clone()).collect()),
            None => (None, vec![]),
        }
    }

    fn local_pane(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        self.pane_rects[0] = ui.max_rect();
        let (drag_from, dragged) = self.drag_names();
        let focused = self.focus == Side::Local && !self.keys_in_sidebar;
        let mut drop: Option<DropTo> = None;
        let favs = self.globals.favs();
        // in a narrow list the rail would leave no room for the names
        let rail_on = !favs.rail_hidden && ui.available_width() >= RAIL_MIN_PANE;
        let l = &mut self.local;
        path_row(ui, &format!("💻 {}", t("ftp.ui.pane.local")), &mut l.view, Side::Local, acts, None, Some((&favs, &l.dir, rail_on)));
        if let Some(e) = &l.error {
            ui.colored_label(theme::pal().danger, e);
        }
        self.tree_ui(ui, TreePlace::Local, acts);
        let l = &mut self.local;
        let parent_row = !l.dir.as_os_str().is_empty();
        let avail = (ui.available_height() - 22.0).max(40.0);
        let dropping = drag_from == Some(Side::Local) && self.drag.as_ref().is_some_and(|(_, items)| items.iter().any(|e| e.is_dir));
        let mut rail_rect = None;
        let table = ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), avail), egui::Layout::left_to_right(egui::Align::Min), |ui| {
            if rail_on {
                let rail = ui.allocate_ui_with_layout(Vec2::new(RAIL_W, avail), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_min_size(Vec2::new(RAIL_W, avail));
                    local_rail(ui, self.id, &favs, &l.dir, acts);
                });
                let r = rail.response.rect;
                if dropping && ui.ctx().pointer_latest_pos().is_some_and(|p| r.contains(p)) {
                    ui.painter().rect_filled(r, 6.0, theme::pal().accent.gamma_multiply(0.12));
                    ui.painter().rect_stroke(r, 6.0, egui::Stroke::new(2.0, theme::pal().accent), egui::StrokeKind::Inside);
                }
                rail_rect = Some(r);
                ui.separator();
            }
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), avail), egui::Layout::top_down(egui::Align::Min), |ui| {
                let lt = ListTarget { drag_from, focused, drop_dir: &mut drop, dragged: &dragged, can_drag: true, compact: false };
                file_table(ui, ("ftp_local_table", self.id), &l.entries, &mut l.view, Side::Local, parent_row, true, acts, lt);
            })
            .response
            .rect
        });
        self.rail_rect = rail_rect;
        free_space_menu(ui, table.inner, Side::Local, acts);
        status_line(ui, &l.entries, &l.view.selected);
        if let Some(d) = drop {
            self.drop_dir = Some((Side::Local, d));
        }
    }

    fn remote_pane(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        self.pane_rects[1] = ui.max_rect();
        let (drag_from, dragged) = self.drag_names();
        let focused = self.focus == Side::Remote && !self.keys_in_sidebar;
        let mut drop: Option<DropTo> = None;
        let state = lock(&self.tab.shared).state();
        let hist = self.history.clone();
        path_row(ui, &format!("🌐 {}", t("ftp.view.server")), &mut self.remote_view, Side::Remote, acts, Some(&hist), None);
        let p = theme::pal();
        self.state_lines(ui, &state, acts);
        self.tree_ui(ui, TreePlace::Tab, acts);
        let avail = (ui.available_height() - 22.0).max(40.0);
        let parent_row = self.remote_dir != "/" && !self.remote_dir.is_empty();
        let rect = ui.available_rect_before_wrap();
        let table = ui.allocate_ui(Vec2::new(ui.available_width(), avail), |ui| {
            let lt = ListTarget { drag_from, focused, drop_dir: &mut drop, dragged: &dragged, can_drag: state == ConnState::Connected, compact: false };
            file_table(ui, ("ftp_remote_table", self.id), &self.remote_entries, &mut self.remote_view, Side::Remote, parent_row, state == ConnState::Connected, acts, lt);
        });
        free_space_menu(ui, table.response.rect, Side::Remote, acts);
        // files from Explorer over the window: this is where they go
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            let r = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), avail));
            ui.painter().rect_filled(r, 6.0, p.accent.gamma_multiply(0.12));
            ui.painter().rect_stroke(r.shrink(2.0), 6.0, egui::Stroke::new(2.5, p.accent), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, tf("ftp.view.drop_here", &[("dir", &self.remote_dir)]), egui::FontId::proportional(15.0), p.accent);
        }
        status_line(ui, &self.remote_entries, &self.remote_view.selected);
        if let Some(d) = drop {
            self.drop_dir = Some((Side::Remote, d));
        }
    }

    /// Files dropped from Explorer onto the tab: uploaded into the open server folder.
    fn explorer_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if dropped.is_empty() || self.demo {
            return;
        }
        if self.remote_dir.is_empty() {
            self.events.push(FileEvent::Error(t("ftp.ui.dialog.not_connected_text").into()));
            return;
        }
        let items = crate::ftp::session::upload_items(&self.tab, &dropped, &self.remote_dir);
        self.tab.add(items);
    }

    fn ctx_menu_window(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some(m) = self.ctx_menu.take() else { return };
        let remote = m.side == Side::Remote;
        let side = m.side;
        let first = m.items.first().cloned();
        let connected = lock(&self.tab.shared).state() == ConnState::Connected;
        let mut chosen = false;
        let area = egui::Area::new(egui::Id::new(("ftp_ctx_menu", self.id))).order(egui::Order::Foreground).fixed_pos(m.pos).constrain(true).show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(220.0);
                let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, act: Act| {
                    let r = theme::menu_item(ui, label, enabled, 230.0);
                    if r.clicked() {
                        acts.push(act);
                        chosen = true;
                    }
                };
                let can = !remote || connected;
                if m.items.is_empty() {
                    item(ui, t("ftp.ui.ctx.mkdir"), can, Act::Mkdir(side));
                    item(ui, t("ftp.ui.ctx.new_file"), can, Act::NewFile(side));
                    ui.separator();
                    item(ui, t("ftp.ui.menu.refresh"), true, Act::Refresh(side));
                    return;
                }
                let tr = if remote { t("ftp.ui.ctx.download") } else { t("ftp.ui.ctx.upload") };
                item(ui, tr, connected && !m.items.is_empty(), Act::Transfer(side, m.items.clone()));
                if let Some(e) = &first {
                    if e.is_dir {
                        item(ui, t("ftp.ui.ctx.open"), true, Act::Open(side, e.clone()));
                    } else {
                        item(ui, t("ftp.view.edit"), !remote || connected, Act::Edit(side, e.clone()));
                        item(ui, t("ftp.view.open_external"), !remote || connected, Act::OpenExternal(side, e.clone()));
                    }
                }
                ui.separator();
                item(ui, t("ftp.ui.ctx.mkdir"), can, Act::Mkdir(side));
                item(ui, t("ftp.ui.ctx.new_file"), can, Act::NewFile(side));
                item(ui, t("ftp.ui.menu.refresh"), true, Act::Refresh(side));
                ui.separator();
                if let Some(e) = &first {
                    let act = if m.side_list { Act::RenameSide(e.clone()) } else { Act::Rename(side, e.clone()) };
                    item(ui, t("ftp.ui.menu.rename"), m.items.len() == 1 && (!remote || connected), act);
                }
                item(ui, t("ftp.ui.ctx.delete"), !m.items.is_empty() && (!remote || connected), Act::Delete(side, m.items.clone()));
                if remote {
                    item(ui, t("ftp.ui.ctx.chmod"), !m.items.is_empty() && connected, Act::Chmod(m.items.clone()));
                }
                ui.separator();
                item(ui, t("ftp.view.copy_path"), !m.items.is_empty(), Act::CopyPaths(side, m.items.clone()));
            });
        });
        let outside = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()).is_some_and(|p| !area.response.rect.contains(p));
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if !chosen && !esc && !(outside && self.frames > m.opened) {
            self.ctx_menu = Some(m);
        }
    }

    /// While dragging entries between the lists: a label at the pointer, the target list and
    /// folder highlighted, and on release the transfer into the target.
    /// The folder a drop onto `to` in the list of `side` leads to, as shown to the person.
    fn move_target_name(&self, side: Side, to: &DropTo) -> String {
        match side {
            Side::Remote => self.remote_move_target(to),
            Side::Local => self.local_move_target(to).map(|p| p.display().to_string()).unwrap_or_default(),
        }
    }

    fn remote_move_target(&self, to: &DropTo) -> String {
        match to {
            DropTo::Dir(n) => remote::join(&self.remote_dir, n),
            DropTo::Parent => remote::parent(&self.remote_dir),
            DropTo::Path(p) => p.clone(),
        }
    }

    fn local_move_target(&self, to: &DropTo) -> Option<PathBuf> {
        match to {
            DropTo::Dir(n) => Some(local::child(&self.local.dir, n)),
            DropTo::Parent => self.local.dir.parent().map(|p| p.to_path_buf()),
            DropTo::Path(p) => Some(PathBuf::from(p)),
        }
    }

    /// Why entries of the list of `side` cannot move to `to` (Err: the reason to show).
    fn move_check(&self, side: Side, items: &[Entry], to: &DropTo) -> Result<(), String> {
        let s = lock(&self.tab.shared);
        match side {
            Side::Remote => {
                let from: Vec<String> = items.iter().map(|e| remote::join(&self.remote_dir, &e.name)).collect();
                let target = self.remote_move_target(to);
                if !tree::move_target_ok(&from, &target) {
                    return Err(t("ftp.view.move_nowhere").into());
                }
                let busy = s.busy_remote_paths();
                if from.iter().any(|f| tree::in_use(f, &busy)) || tree::target_in_use(&target, &busy) {
                    return Err(t("ftp.view.move_busy").into());
                }
            }
            Side::Local => {
                let Some(target) = self.local_move_target(to) else { return Err(t("ftp.view.move_nowhere").into()) };
                let from: Vec<PathBuf> = items.iter().map(|e| local::child(&self.local.dir, &e.name)).collect();
                if target == self.local.dir || from.iter().any(|f| target.starts_with(f)) {
                    return Err(t("ftp.view.move_nowhere").into());
                }
                if s.queue.iter().any(|q| from.iter().any(|f| q.local.starts_with(f))) {
                    return Err(t("ftp.view.move_busy").into());
                }
            }
        }
        Ok(())
    }

    /// Moves entries of a list into another folder of the same side.
    fn move_into(&mut self, side: Side, items: Vec<Entry>, to: DropTo) {
        if let Err(e) = self.move_check(side, &items, &to) {
            self.events.push(FileEvent::Error(e));
            return;
        }
        match side {
            Side::Remote => {
                let from = items.iter().map(|e| remote::join(&self.remote_dir, &e.name)).collect();
                let to_dir = self.remote_move_target(&to);
                self.send_cmd(Cmd::Move { from, to_dir });
            }
            Side::Local => {
                let Some(target) = self.local_move_target(&to) else { return };
                let names: Vec<String> = items.iter().map(|e| e.name.clone()).collect();
                let failed: Vec<String> = local::move_into(&self.local.dir, &names, &target).into_iter().filter_map(|(n, r)| r.err().map(|e| format!("{n}: {e}"))).collect();
                if !failed.is_empty() {
                    self.events.push(FileEvent::Error(failed.join("\n")));
                }
                let hidden = self.hidden();
                // the drives stay: asking for them again can hang on a network drive
                self.local_tree.clear_except("/");
                self.local.reload(hidden);
            }
        }
    }

    fn drag_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some((from, items)) = self.drag.clone() else { return };
        let (released, esc, pos) = ctx.input(|i| (i.pointer.any_released(), i.key_pressed(egui::Key::Escape), i.pointer.latest_pos()));
        if esc {
            self.drag = None;
            return;
        }
        // folders of the local list dragged onto the folder rail become favourites
        let dirs: Vec<PathBuf> = if from == Side::Local { items.iter().filter(|e| e.is_dir).map(|e| local::child(&self.local.dir, &e.name)).collect() } else { vec![] };
        if !dirs.is_empty() && self.rail_rect.zip(pos).is_some_and(|(r, p)| r.contains(p)) {
            if released {
                self.drag = None;
                acts.push(Act::Fav(FavAct::Add(dirs)));
                return;
            }
            ctx.set_cursor_icon(egui::CursorIcon::Copy);
            if let Some(p) = pos {
                egui::Area::new(egui::Id::new("ftp_drag_label")).order(egui::Order::Tooltip).fixed_pos(p + Vec2::new(16.0, 14.0)).interactable(false).constrain(true).show(ctx, |ui| {
                    egui::Frame::new().fill(theme::pal().accent).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("★  {}", t("ftp.fav.drop"))).strong().color(Color32::WHITE)).extend());
                    });
                });
            }
            ctx.request_repaint();
            return;
        }
        // over a folder of the same side: the entries move there
        if let Some(to) = self.drop_dir.clone().filter(|(s, _)| *s == from).map(|(_, d)| d) {
            self.drop_dir = None;
            if released {
                self.drag = None;
                acts.push(Act::MoveInto(from, items, to));
                return;
            }
            let check = self.move_check(from, &items, &to);
            ctx.set_cursor_icon(if check.is_ok() { egui::CursorIcon::Move } else { egui::CursorIcon::NotAllowed });
            let what = drag_what(&items);
            let text = match check {
                Ok(()) => format!("➜  {}", tf("ftp.ui.drag.move_into", &[("what", &what), ("dir", &self.move_target_name(from, &to))])),
                Err(e) => format!("⛔  {what}: {e}"),
            };
            if let Some(p) = pos {
                drag_label(ctx, p, &text, true);
            }
            ctx.request_repaint();
            return;
        }
        let target_side = if from == Side::Local { Side::Remote } else { Side::Local };
        let target_rect = self.pane_rects[if target_side == Side::Local { 0 } else { 1 }];
        let into = self.drop_dir.take().filter(|(s, _)| *s == target_side).map(|(_, d)| d);
        // a folder of the tree (in the sidebar too) is a target wherever it is
        let over = pos.is_some_and(|p| target_rect.contains(p)) || matches!(into, Some(DropTo::Path(_)));
        if released {
            self.drag = None;
            if over {
                acts.push(Act::TransferInto(from, items, into));
            }
            return;
        }
        ctx.set_cursor_icon(if over { egui::CursorIcon::Copy } else { egui::CursorIcon::Grabbing });
        let accent = theme::pal().accent;
        if over {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("ftp_drop_target")));
            painter.rect_stroke(target_rect.shrink(2.0), 8.0, egui::Stroke::new(2.5, accent), egui::StrokeKind::Inside);
        }
        let Some(p) = pos else { return };
        let what = drag_what(&items);
        let up = from == Side::Local;
        let arrow = if up { "⬆" } else { "⬇" };
        let into = into.map(|d| match d {
            DropTo::Dir(n) => n,
            DropTo::Path(p) => p,
            DropTo::Parent => "..".into(),
        });
        let action = match (&into, up) {
            (Some(d), true) => tf("ftp.ui.drag.upload_into", &[("what", &what), ("dir", d)]),
            (Some(d), false) => tf("ftp.ui.drag.download_into", &[("what", &what), ("dir", d)]),
            (None, true) => tf("ftp.ui.drag.upload_to", &[("what", &what), ("dir", &self.remote_dir)]),
            (None, false) => tf("ftp.ui.drag.download_to", &[("what", &what), ("dir", &self.local.dir.display())]),
        };
        let text = if over { format!("{arrow}  {action}") } else { format!("{arrow}  {what}") };
        drag_label(ctx, p, &text, over);
        ctx.request_repaint();
    }

    fn apply(&mut self, acts: Vec<Act>) {
        let hidden = self.hidden();
        for a in acts {
            match a {
                Act::Menu(side, items, pos) => self.ctx_menu = Some(CtxMenu { side, items, pos, opened: self.frames, side_list: false }),
                Act::Up(Side::Local) => {
                    let up = local::up(&self.local.dir);
                    self.local.cd(up, hidden);
                }
                Act::Up(Side::Remote) => self.send_cmd(Cmd::List(remote::parent(&self.remote_dir))),
                Act::Step(Side::Local, forward) => self.local.step(forward, hidden),
                Act::Step(Side::Remote, forward) => {
                    // the history moves when the server shows the folder (sync_remote)
                    if let Some(dir) = self.remote_trail.next(forward).cloned() {
                        self.remote_step = Some((forward, dir.clone()));
                        self.send_cmd(Cmd::List(dir));
                    }
                }
                Act::Goto(Side::Local, p) => self.local.cd(PathBuf::from(p.trim()), hidden),
                Act::Fav(f) => self.globals.edit_favs(|favs| match f {
                    FavAct::Add(dirs) => {
                        for d in dirs {
                            favs.add(&local::normalize(&d));
                        }
                    }
                    FavAct::Remove(d) => favs.remove(&d),
                    FavAct::Start(d) => favs.start = d,
                    FavAct::Rail(show) => favs.rail_hidden = !show,
                    FavAct::Places(show) => favs.hide_places = !show,
                    FavAct::Drives(show) => favs.hide_drives = !show,
                    FavAct::Hide(d) => {
                        if favs.shows(&d) {
                            favs.hidden.push(d);
                        }
                    }
                    FavAct::ShowHidden => favs.hidden.clear(),
                }),
                Act::Goto(Side::Remote, p) => {
                    let p = p.trim();
                    let p = if p.starts_with('/') { p.to_string() } else { remote::join(&self.remote_dir, p) };
                    self.send_cmd(Cmd::List(p));
                }
                Act::Open(side, e) => {
                    if e.is_dir {
                        match side {
                            Side::Local => {
                                let p = local::child(&self.local.dir, &e.name);
                                self.local.cd(p, hidden);
                            }
                            Side::Remote => self.send_cmd(Cmd::List(remote::join(&self.remote_dir, &e.name))),
                        }
                    } else {
                        self.transfer_into(side, vec![e], None);
                    }
                }
                Act::Transfer(side, items) => self.transfer_into(side, items, None),
                Act::TransferInto(side, items, sub) => self.transfer_into(side, items, sub),
                Act::MoveInto(side, items, to) => self.move_into(side, items, to),
                Act::DragStart(side, items) => {
                    if !items.is_empty() {
                        self.drag = Some((side, items));
                    }
                }
                Act::Focus(side) => self.focus = side,
                Act::Edit(side, e) => self.open_file(side, &e, true),
                Act::OpenExternal(side, e) => self.open_file(side, &e, false),
                Act::Mkdir(side) => self.dialog = Some(Dialog::Mkdir { side, name: t("ftp.ui.dialog.new_folder").into() }),
                Act::NewFile(side) => self.dialog = Some(Dialog::NewFile { side, name: t("ftp.ui.dialog.new_file").into() }),
                Act::Delete(side, items) => {
                    if !items.is_empty() {
                        // where they are, fixed now: the list may show another folder by the time of the answer
                        self.dialog = Some(Dialog::Delete { side, items, local_dir: self.local.dir.clone(), remote_dir: self.remote_dir.clone() });
                    }
                }
                Act::Rename(side, e) => {
                    // rename in place in the list
                    let v = match side {
                        Side::Local => &mut self.local.view,
                        Side::Remote => &mut self.remote_view,
                    };
                    v.selected.clear();
                    v.selected.insert(e.name.clone());
                    v.start_rename(&e.name);
                }
                Act::Unmark(side) => {
                    let v = match side {
                        Side::Local => &mut self.local.view,
                        Side::Remote => &mut self.remote_view,
                    };
                    v.selected.clear();
                    v.anchor = None;
                    v.cursor = None;
                    v.rename_pending = None;
                }
                Act::RenameSide(e) => {
                    self.remote_view.selected.clear();
                    self.remote_view.selected.insert(e.name.clone());
                    self.side_view.start_rename(&e.name);
                }
                Act::RenameTo(side, old, new) => self.confirm_dialog(Dialog::Rename { side, old, new }),
                Act::Chmod(items) => {
                    let mode = items.first().map(|e| perms_to_octal(&e.perms)).unwrap_or_else(|| "644".into());
                    let paths = items.iter().map(|e| remote::join(&self.remote_dir, &e.name)).collect();
                    self.dialog = Some(Dialog::Chmod { paths, mode });
                }
                Act::Refresh(Side::Local) => {
                    // the drives stay: asking for them again can hang on a network drive
                    self.local_tree.clear_except("/");
                    self.local.reload(hidden);
                }
                Act::Refresh(Side::Remote) => {
                    if !self.demo {
                        lock(&self.tab.shared).tree.clear();
                        self.send_cmd(Cmd::List(self.remote_dir.clone()));
                    }
                }
                Act::CopyPaths(side, items) => {
                    let paths: Vec<String> = items
                        .iter()
                        .map(|e| match side {
                            Side::Local => local::child(&self.local.dir, &e.name).display().to_string(),
                            Side::Remote => remote::join(&self.remote_dir, &e.name),
                        })
                        .collect();
                    self.globals.ctx.copy_text(paths.join("\n"));
                }
                Act::Reconnect => {
                    if !self.demo {
                        lock(&self.tab.shared).auth_failed = false;
                        self.send_cmd(Cmd::Connect);
                    }
                }
                Act::Disconnect => self.send_cmd(Cmd::Disconnect),
            }
        }
    }

    /// Opens a file in the editor (`internal`) or with the desktop program. Server files are
    /// downloaded to a temporary copy first (at the top of the queue, on their own connection).
    fn open_file(&mut self, side: Side, e: &Entry, internal: bool) {
        match side {
            Side::Local => {
                let p = local::child(&self.local.dir, &e.name);
                if internal {
                    self.events.push(FileEvent::OpenEditor { local: p.clone(), remote: None, title: e.name.clone() });
                } else if let Err(err) = local::open_with_default(&p) {
                    self.events.push(FileEvent::Error(tf("ftp.view.open_failed", &[("error", &err)])));
                }
            }
            Side::Remote => {
                if self.demo {
                    return;
                }
                let remote_path = remote::join(&self.remote_dir, &e.name);
                let target = local::temp_copy(&local::temp_root(), self.id, &self.remote_dir, &e.name);
                if let Some(dir) = target.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if target.is_file() {
                    let _ = std::fs::remove_file(&target);
                }
                let mut it = self.tab.new_item(Direction::Download, target, remote_path, e.size);
                it.open_after = !internal;
                it.edit_after = internal;
                it.priority = true;
                self.tab.add(vec![it]);
            }
        }
    }

    /// Upload (from Local) or download (from Remote) `items`; `sub` is a folder inside the other
    /// side's open folder to put them in.
    fn transfer_into(&mut self, side: Side, items: Vec<Entry>, to: Option<DropTo>) {
        if items.is_empty() {
            return;
        }
        match side {
            Side::Local => {
                if self.remote_dir.is_empty() {
                    self.events.push(FileEvent::Error(t("ftp.ui.dialog.not_connected_text").into()));
                    return;
                }
                let paths: Vec<PathBuf> = items.iter().map(|e| local::child(&self.local.dir, &e.name)).collect();
                let target = match &to {
                    Some(d) => self.remote_move_target(d),
                    None => self.remote_dir.clone(),
                };
                if self.demo {
                    self.demo_transfers.push((side, target));
                    return;
                }
                let q = crate::ftp::session::upload_items(&self.tab, &paths, &target);
                self.tab.add(q);
            }
            Side::Remote => {
                if self.local.dir.as_os_str().is_empty() {
                    self.events.push(FileEvent::Error(t("ftp.ui.dialog.no_local_dir_text").into()));
                    return;
                }
                let list = items.iter().map(|e| (remote::join(&self.remote_dir, &e.name), e.is_dir, e.size)).collect();
                let local_dir = match &to {
                    Some(d) => self.local_move_target(d).unwrap_or_else(|| self.local.dir.clone()),
                    None => self.local.dir.clone(),
                };
                if self.demo {
                    self.demo_transfers.push((side, local_dir.display().to_string()));
                    return;
                }
                self.send_cmd(Cmd::Download { items: list, local_dir, open_after: false });
            }
        }
    }

    /// Carries out a confirmed dialog.
    fn confirm_dialog(&mut self, d: Dialog) {
        let hidden = self.hidden();
        match d {
            Dialog::Mkdir { side, name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                match side {
                    Side::Local => {
                        let r = std::fs::create_dir_all(local::child(&self.local.dir, &name));
                        self.local.reload(hidden);
                        if let Err(e) = r {
                            self.dialog = Some(Dialog::Info(t("ftp.dlg.error").into(), e.to_string()));
                        }
                    }
                    Side::Remote => {
                        let p = if name.starts_with('/') { name } else { remote::join(&self.remote_dir, &name) };
                        self.send_cmd(Cmd::Mkdir(p));
                    }
                }
            }
            Dialog::NewFile { side, name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                match side {
                    Side::Local => {
                        let r = local::create_file(&self.local.dir, &name);
                        self.local.reload(hidden);
                        if let Err(e) = r {
                            self.dialog = Some(Dialog::Info(t("ftp.dlg.error").into(), e.to_string()));
                        }
                    }
                    Side::Remote => {
                        // an empty file made locally, then uploaded into the open folder (the queue
                        // asks if a file with that name is there already)
                        let dir = std::env::temp_dir().join(format!("osulzer-connect-new-{}-{}", std::process::id(), self.frames));
                        let made = std::fs::create_dir_all(&dir).and_then(|_| local::create_file(&dir, &name));
                        match made {
                            Ok(p) => {
                                let items = crate::ftp::session::upload_items(&self.tab, &[p], &self.remote_dir);
                                self.tab.add(items);
                            }
                            Err(e) => self.dialog = Some(Dialog::Info(t("ftp.dlg.error").into(), e.to_string())),
                        }
                    }
                }
            }
            Dialog::Rename { side, old, new } => {
                let new = new.trim().to_string();
                if new.is_empty() || new == old {
                    return;
                }
                match side {
                    Side::Local => {
                        let r = local::rename(&self.local.dir, &old, &new);
                        self.local.reload(hidden);
                        if let Err(e) = r {
                            self.dialog = Some(Dialog::Info(t("ftp.dlg.error").into(), e.to_string()));
                        }
                    }
                    Side::Remote => {
                        let to = if new.starts_with('/') { new } else { remote::join(&self.remote_dir, &new) };
                        self.send_cmd(Cmd::Rename(remote::join(&self.remote_dir, &old), to));
                    }
                }
            }
            Dialog::Delete { side, items, local_dir, remote_dir } => match side {
                Side::Local => {
                    let mut err = None;
                    for e in &items {
                        let p = local::child(&local_dir, &e.name);
                        let r = if e.is_dir { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                        if let Err(x) = r {
                            err = Some(format!("{}: {x}", p.display()));
                        }
                    }
                    self.local.reload(hidden);
                    if let Some(e) = err {
                        self.dialog = Some(Dialog::Info(t("ftp.dlg.delete_failed").into(), e));
                    }
                }
                Side::Remote => {
                    let list = items.iter().map(|e| (remote::join(&remote_dir, &e.name), e.is_dir && !e.is_link)).collect();
                    // own connections: browsing stays possible while it deletes
                    self.tab.delete(list);
                }
            },
            Dialog::Chmod { paths, mode } => {
                if let Some(m) = super::dialogs::chmod_bits(&mode) {
                    self.send_cmd(Cmd::Chmod(paths, m));
                }
            }
            Dialog::Info(..) => {}
        }
    }
}

fn log_label(kind: LogKind) -> &'static str {
    match kind {
        LogKind::Status => t("ftp.ui.log.status"),
        LogKind::Command => t("ftp.ui.log.command"),
        LogKind::Reply => t("ftp.ui.log.reply"),
        LogKind::Error => t("ftp.ui.log.error"),
    }
}

/// "rwxr-x---" style permissions as an octal number ("750"); "644" when unknown.
pub fn perms_to_octal(p: &str) -> String {
    let b = p.as_bytes();
    if b.len() < 10 {
        return "644".into();
    }
    let mut v = 0u32;
    for (i, ch) in b[1..10].iter().enumerate() {
        if *ch != b'-' {
            v |= 1 << (8 - i);
        }
    }
    format!("{v:03o}")
}

/// Title, folder up, path field (Enter goes there), recent folders (server) and the filter.
/// The two lists' places in `area`: (local, the grip between, server). `frac` is the local list's
/// share of the width, so the lists keep their proportions when the window changes size; each
/// list keeps at least 200 pt.
pub fn split_rects(area: egui::Rect, frac: f32, gap: f32) -> (egui::Rect, egui::Rect, egui::Rect) {
    let avail = (area.width() - gap).max(0.0);
    // whole points: the lists' edges stay on the pixel grid
    let left_w = if avail >= 400.0 { (avail * frac).clamp(200.0, avail - 200.0) } else { avail / 2.0 }.round();
    let l = egui::Rect::from_min_max(area.min, egui::pos2(area.left() + left_w, area.bottom()));
    let g = egui::Rect::from_min_max(egui::pos2(l.right(), area.top()), egui::pos2(l.right() + gap, area.bottom()));
    let r = egui::Rect::from_min_max(egui::pos2(g.right(), area.top()), area.max);
    (l, g, r)
}

/// A click on a list's free space (not on an entry, not on the header): the left button unmarks
/// everything, the right one opens the menu for the folder itself.
fn free_space_menu(ui: &egui::Ui, rect: egui::Rect, side: Side, acts: &mut Vec<Act>) {
    if !ui.ctx().memory(|m| m.allows_interaction(ui.layer_id())) {
        // a dialog is open above the list: clicks belong to it
        return;
    }
    let body = egui::Rect::from_min_max(rect.min + Vec2::new(0.0, 22.0), rect.max);
    let on_entry = acts.iter().any(|a| matches!(a, Act::Focus(s) if *s == side));
    let pos = ui.input(|i| if i.pointer.secondary_clicked() { i.pointer.interact_pos() } else { None });
    if let Some(pos) = pos {
        if body.contains(pos) && !acts.iter().any(|a| matches!(a, Act::Menu(..))) {
            acts.push(Act::Menu(side, Vec::new(), pos));
        }
    }
    let pos = ui.input(|i| if i.pointer.primary_clicked() { i.pointer.interact_pos() } else { None });
    if let Some(pos) = pos {
        if body.contains(pos) && !on_entry {
            acts.push(Act::Unmark(side));
        }
    }
}

/// One list of the file view drawn as a card; the list with the keyboard gets an accent border.
fn pane_card(ui: &mut egui::Ui, focused: bool, add: impl FnOnce(&mut egui::Ui)) {
    let p = theme::pal();
    let stroke = if focused { egui::Stroke::new(1.5, p.accent) } else { egui::Stroke::new(1.0, p.border) };
    // the card is the whole pane; the list inside is clipped to it, so it never spills over the border
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 8.0, p.card);
    let inner = rect.shrink(7.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner.expand(2.0).intersect(ui.clip_rect()));
        add(ui);
    });
    ui.painter().rect_stroke(rect, 8.0, stroke, egui::StrokeKind::Inside);
    // the pane is as big as the card: without this the resizable split measures the smaller list and
    // gets narrower every frame
    ui.expand_to_include_rect(rect);
}

/// Whether the queue just ran empty after files went through. `was_pending`, `seen_ok`: kept between calls.
fn transfers_done(was_pending: &mut bool, seen_ok: &mut u64, pending: usize, ok: u64) -> bool {
    if pending > 0 {
        *was_pending = true;
        return false;
    }
    let done = std::mem::take(was_pending) && ok > *seen_ok;
    *seen_ok = ok;
    done
}

/// The folder rail's width, and the narrowest local list it still shows in.
const RAIL_W: f32 = 168.0;
const RAIL_MIN_PANE: f32 = 430.0;

/// One entry of the folder rail: a symbol and a name, the open folder on the selection colour.
fn rail_row(ui: &mut egui::Ui, icon: &str, icon_color: Color32, name: &str, active: bool, dim: bool) -> egui::Response {
    let p = theme::pal();
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    if active {
        ui.painter().rect_filled(rect, 5.0, p.accent_soft);
        ui.painter().rect_stroke(rect, 5.0, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 5.0, theme::tint(p.card, p.text, 0.09));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // a long name ends at the row's edge
    let painter = ui.painter().with_clip_rect(rect.shrink2(Vec2::new(6.0, 0.0)).intersect(ui.clip_rect()));
    painter.text(rect.left_center() + Vec2::new(8.0, 0.0), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(13.0), icon_color);
    painter.text(rect.left_center() + Vec2::new(30.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), if dim { p.weak } else { p.text });
    r
}

fn rail_heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(text.to_uppercase()).size(11.0).color(theme::pal().weak));
    });
}

/// The name a favourite shows under: its last part, a drive as it is.
fn fav_name(dir: &std::path::Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string())
}

/// The folder rail left of the local list: favourites, the usual places and the drives.
fn local_rail(ui: &mut egui::Ui, id: u64, favs: &crate::ftp::state::LocalFavs, cur: &std::path::Path, acts: &mut Vec<Act>) {
    let p = theme::pal();
    let star = Color32::from_rgb(232, 179, 57);
    egui::ScrollArea::vertical().id_salt(("ftp_rail", id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(t("ftp.fav.title").to_uppercase()).size(11.0).color(p.weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // what the rail shows
                ui.menu_button(RichText::new("⚙").color(p.weak), |ui| {
                    theme::menu_items(ui);
                    let (mut places, mut drives) = (!favs.hide_places, !favs.hide_drives);
                    if ui.checkbox(&mut places, t("ftp.fav.show_places")).changed() {
                        acts.push(Act::Fav(FavAct::Places(places)));
                    }
                    if ui.checkbox(&mut drives, t("ftp.fav.show_drives")).changed() {
                        acts.push(Act::Fav(FavAct::Drives(drives)));
                    }
                    if !favs.hidden.is_empty() {
                        ui.separator();
                        if ui.button(tf("ftp.fav.show_hidden", &[("n", &favs.hidden.len())])).clicked() {
                            acts.push(Act::Fav(FavAct::ShowHidden));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(t("ftp.fav.customize"));
            });
        });
        if favs.dirs.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new(t("ftp.fav.empty")).small().color(p.weak));
            });
        }
        for d in &favs.dirs {
            let start = favs.start.as_deref() == Some(d.as_path());
            let there = d.is_dir();
            let r = rail_row(ui, if start { "🏠" } else { "★" }, if start { p.text } else { star }, &fav_name(d), d == cur, !there);
            let tip = match (there, start) {
                (false, _) => tf("ftp.fav.missing", &[("path", &d.display())]),
                (true, true) => tf("ftp.fav.start_tip", &[("path", &d.display())]),
                (true, false) => d.display().to_string(),
            };
            let r = r.on_hover_text(tip);
            if r.clicked() && there {
                acts.push(Act::Goto(Side::Local, d.display().to_string()));
            }
            r.context_menu(|ui| {
                theme::menu_items(ui);
                if start {
                    if ui.button(t("ftp.fav.unset_start")).clicked() {
                        acts.push(Act::Fav(FavAct::Start(None)));
                        ui.close();
                    }
                } else if ui.add_enabled(there, egui::Button::new(t("ftp.fav.set_start"))).clicked() {
                    acts.push(Act::Fav(FavAct::Start(Some(d.clone()))));
                    ui.close();
                }
                if ui.button(t("ftp.fav.remove")).clicked() {
                    acts.push(Act::Fav(FavAct::Remove(d.clone())));
                    ui.close();
                }
            });
        }
        // a place or a drive: a click opens it, a right-click leaves it (or its whole group) out
        let mut entry = |ui: &mut egui::Ui, icon: &str, name: &str, dir: &PathBuf, group: FavAct, group_text: &str| {
            let r = rail_row(ui, icon, p.weak, name, dir == cur, false).on_hover_text(dir.display().to_string());
            if r.clicked() {
                acts.push(Act::Goto(Side::Local, dir.display().to_string()));
            }
            r.context_menu(|ui| {
                theme::menu_items(ui);
                if ui.button(t("ftp.fav.hide_entry")).clicked() {
                    acts.push(Act::Fav(FavAct::Hide(dir.clone())));
                    ui.close();
                }
                if ui.button(group_text).clicked() {
                    acts.push(Act::Fav(group));
                    ui.close();
                }
            });
        };
        let places: Vec<_> = if favs.hide_places { vec![] } else { local::places().into_iter().filter(|(_, d)| favs.shows(d)).collect() };
        if !places.is_empty() {
            rail_heading(ui, t("ftp.fav.places"));
            for (name, dir) in &places {
                entry(ui, "📁", name, dir, FavAct::Places(false), t("ftp.fav.hide_places"));
            }
        }
        let drives: Vec<_> = if favs.hide_drives { vec![] } else { local::drive_roots().into_iter().filter(|d| favs.shows(d)).collect() };
        if !drives.is_empty() {
            rail_heading(ui, t("ftp.fav.drives"));
            for d in &drives {
                entry(ui, "🖴", &d.display().to_string(), d, FavAct::Drives(false), t("ftp.fav.hide_drives"));
            }
        }
    });
}

/// `favs`: the local list's favourites, its open folder, and whether the folder rail shows.
fn path_row(ui: &mut egui::Ui, title: &str, view: &mut ListView, side: Side, acts: &mut Vec<Act>, history: Option<&[String]>, favs: Option<(&crate::ftp::state::LocalFavs, &std::path::Path, bool)>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong());
        if let Some((f, _, _)) = favs {
            let shown = !f.rail_hidden;
            if ui.add(egui::Button::selectable(shown, "☰").small()).on_hover_text(t(if shown { "ftp.fav.rail_hide" } else { "ftp.fav.rail_show" })).clicked() {
                acts.push(Act::Fav(FavAct::Rail(!shown)));
            }
        }
        if ui.small_button("⬆").on_hover_text(t("ftp.ui.pane.parent")).clicked() {
            acts.push(Act::Up(side));
        }
        // without the rail its folders are a menu
        if let Some((f, _, false)) = favs {
            ui.menu_button("📌", |ui| {
                ui.set_min_width(200.0);
                for d in &f.dirs {
                    let start = f.start.as_deref() == Some(d.as_path());
                    if ui.button(format!("{}  {}", if start { "🏠" } else { "★" }, fav_name(d))).on_hover_text(d.display().to_string()).clicked() {
                        acts.push(Act::Goto(side, d.display().to_string()));
                        ui.close();
                    }
                }
                // the places and drives the rail would show
                let places: Vec<_> = if f.hide_places { vec![] } else { local::places().into_iter().filter(|(_, d)| f.shows(d)).collect() };
                let drives: Vec<_> = if f.hide_drives { vec![] } else { local::drive_roots().into_iter().filter(|d| f.shows(d)).collect() };
                if !f.dirs.is_empty() && !places.is_empty() {
                    ui.separator();
                }
                for (name, dir) in places {
                    if ui.button(name).on_hover_text(dir.display().to_string()).clicked() {
                        acts.push(Act::Goto(side, dir.display().to_string()));
                        ui.close();
                    }
                }
                if !drives.is_empty() {
                    ui.separator();
                }
                for d in drives {
                    if ui.button(format!("🖴  {}", d.display())).clicked() {
                        acts.push(Act::Goto(side, d.display().to_string()));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(t("ftp.local.places_tip"));
        }
        if let Some(hist) = history {
            ui.menu_button("🕘", |ui| {
                for h in hist.iter().rev() {
                    if ui.button(h).clicked() {
                        acts.push(Act::Goto(side, h.clone()));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(t("ftp.view.recent_dirs"));
        }
        let star_w = if favs.is_some() { 30.0 } else { 0.0 };
        let r = ui.add(egui::TextEdit::singleline(&mut view.path_edit).desired_width((ui.available_width() - 150.0 - star_w).max(80.0)));
        if r.lost_focus() && enter_taken(ui) {
            acts.push(Act::Goto(side, view.path_edit.clone()));
        }
        // the star marks the open folder as a favourite (not the list of drives)
        if let Some((f, cur, _)) = favs {
            let marked = f.contains(cur);
            let glyph = RichText::new(if marked { "★" } else { "☆" }).color(if marked { Color32::from_rgb(232, 179, 57) } else { theme::pal().weak });
            let b = ui.add_enabled(!cur.as_os_str().is_empty(), egui::Button::new(glyph).small()).on_hover_text(t(if marked { "ftp.fav.remove_tip" } else { "ftp.fav.add_tip" }));
            if b.clicked() {
                acts.push(Act::Fav(if marked { FavAct::Remove(cur.to_path_buf()) } else { FavAct::Add(vec![cur.to_path_buf()]) }));
            }
        }
        ui.add(egui::TextEdit::singleline(&mut view.filter).hint_text(t("ftp.view.filter")).desired_width(140.0));
    });
}

fn status_line(ui: &mut egui::Ui, entries: &[Entry], selected: &HashSet<String>) {
    let count = entries.len();
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let sel: Vec<&Entry> = entries.iter().filter(|e| selected.contains(&e.name)).collect();
    let txt = if !sel.is_empty() {
        let size: u64 = sel.iter().map(|e| e.size).sum();
        tf("ftp.dlg.status.selected", &[("sel", &sel.len()), ("count", &count), ("size", &human_size(size))])
    } else {
        tf("ftp.dlg.status.total", &[("count", &count), ("size", &human_size(total))])
    };
    ui.weak(txt);
}

const C_DIR: Color32 = Color32::from_rgb(222, 170, 50);
const C_FILE: Color32 = Color32::from_rgb(120, 130, 145);

pub fn file_icon(ui: &mut egui::Ui, is_dir: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 14.0), Sense::hover());
    let p = ui.painter();
    if is_dir {
        let tab = egui::Rect::from_min_size(rect.min + Vec2::new(1.0, 1.5), Vec2::new(6.5, 3.0));
        p.rect_filled(tab, 1.0, C_DIR.gamma_multiply(0.85));
        let body = egui::Rect::from_min_max(rect.min + Vec2::new(1.0, 3.5), rect.max - Vec2::new(1.0, 1.0));
        p.rect_filled(body, 1.5, C_DIR);
        p.line_segment([body.left_top() + Vec2::new(0.5, 2.0), body.right_top() + Vec2::new(-0.5, 2.0)], egui::Stroke::new(1.0, Color32::from_rgb(240, 200, 90)));
    } else {
        let body = egui::Rect::from_min_max(rect.min + Vec2::new(3.0, 0.5), rect.max - Vec2::new(3.0, 0.5));
        p.rect_filled(body, 1.0, Color32::WHITE);
        p.rect_stroke(body, 1.0, egui::Stroke::new(1.0, C_FILE), egui::StrokeKind::Inside);
        for k in 0..3 {
            let y = body.top() + 4.0 + k as f32 * 2.5;
            p.line_segment([egui::pos2(body.left() + 2.0, y), egui::pos2(body.right() - 2.0, y)], egui::Stroke::new(0.8, C_FILE.gamma_multiply(0.7)));
        }
    }
}

/// The small triangle of a folder in the tree: pointing down when open, right when closed.
fn tree_triangle(painter: &egui::Painter, c: egui::Pos2, open: bool, color: Color32) {
    let pts = if open {
        vec![c + Vec2::new(-4.0, -2.0), c + Vec2::new(4.0, -2.0), c + Vec2::new(0.0, 3.0)]
    } else {
        vec![c + Vec2::new(-2.0, -4.0), c + Vec2::new(3.0, 0.0), c + Vec2::new(-2.0, 4.0)]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

/// What is dragged, in a few words: the name, or how many files and folders.
fn drag_what(items: &[Entry]) -> String {
    if items.len() == 1 {
        return items[0].name.clone();
    }
    let dirs = items.iter().filter(|e| e.is_dir).count();
    match (items.len() - dirs, dirs) {
        (f, 0) => tf("ftp.ui.drag.files", &[("files", &f)]),
        (0, d) => tf("ftp.ui.drag.dirs", &[("dirs", &d)]),
        (f, d) => tf("ftp.ui.drag.files_dirs", &[("files", &f), ("dirs", &d)]),
    }
}

/// The label next to the pointer while dragging; `hot`: over a target (accent colours).
fn drag_label(ctx: &egui::Context, p: egui::Pos2, text: &str, hot: bool) {
    let text = if text.chars().count() > 120 { format!("{}…", text.chars().take(119).collect::<String>()) } else { text.to_string() };
    let accent = theme::pal().accent;
    let screen = ctx.content_rect();
    let right_half = p.x > screen.center().x;
    let (at, pivot) = if right_half { (p + Vec2::new(-16.0, 14.0), egui::Align2::RIGHT_TOP) } else { (p + Vec2::new(16.0, 14.0), egui::Align2::LEFT_TOP) };
    egui::Area::new(egui::Id::new("ftp_drag_label")).order(egui::Order::Tooltip).pivot(pivot).fixed_pos(at).interactable(false).constrain(true).show(ctx, |ui| {
        egui::Frame::new()
            .fill(if hot { accent } else { ui.visuals().window_fill })
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .shadow(ui.visuals().popup_shadow)
            .show(ui, |ui| {
                let c = if hot { Color32::WHITE } else { ui.visuals().text_color() };
                ui.add(egui::Label::new(RichText::new(text).strong().color(c)).extend());
            });
    });
}

/// Drag-and-drop and keyboard context of one file list.
struct ListTarget<'a> {
    /// A drag is running, started in this side's list.
    drag_from: Option<Side>,
    /// This list has the keyboard (it was clicked last).
    focused: bool,
    /// Set to the folder under the pointer when a drag hovers it.
    drop_dir: &'a mut Option<DropTo>,
    /// Names of the entries being dragged (when the drag started in this list).
    dragged: &'a [String],
    /// A drag may start here (moving), even where transferring is not offered.
    can_drag: bool,
    /// The narrow list in the sidebar: name and size only.
    compact: bool,
}

/// One file list: sortable columns, selection (click, Ctrl, Shift, keyboard), rename in place,
/// right-click menu, dragging to the other list.
#[allow(clippy::too_many_arguments)]
fn file_table(ui: &mut egui::Ui, id: (&str, u64), entries: &[Entry], view: &mut ListView, side: Side, parent_row: bool, can_transfer: bool, acts: &mut Vec<Act>, lt: ListTarget<'_>) {
    // the texts in the rows are not selectable: a selectable label takes the click from its row
    // (seen in the app: after the first click every click on a name went to the name's text)
    ui.style_mut().interaction.selectable_labels = false;
    // every other row a touch lighter (or darker), so the rows are easy to follow
    let p = theme::pal();
    ui.visuals_mut().faint_bg_color = theme::tint(p.card, p.text, if theme::is_dark() { 0.045 } else { 0.04 });
    let mods = ui.input(|i| i.modifiers);
    let other_drag = lt.drag_from.is_some_and(|f| f != side);
    let same_drag = lt.drag_from == Some(side);
    let mut drop_rect: Option<egui::Rect> = None;
    let mut drop_name: Option<DropTo> = None;
    let mut drawn: Vec<(String, egui::Rect)> = vec![];
    let mut drag_start: Option<Vec<Entry>> = None;
    let mut focus_click = false;
    let ui_width = ui.available_width() - 12.0;
    let arranged = view.arrange(entries);
    let offset = usize::from(parent_row);
    let n = arranged.len() + offset;
    let remote = side == Side::Remote;
    let compact = lt.compact;
    let mut header_click: Option<SortCol> = None;
    let mut cols = vec![(SortCol::Name, t("ftp.dlg.col.name")), (SortCol::Size, t("ftp.dlg.col.size"))];
    if !compact {
        cols.push((SortCol::Type, t("ftp.dlg.col.type")));
        cols.push((SortCol::Modified, t("ftp.dlg.col.modified")));
    }
    if remote && !compact {
        cols.push((SortCol::Perms, t("ftp.dlg.col.perms")));
        cols.push((SortCol::Owner, t("ftp.dlg.col.owner")));
    }
    let mut tb = TableBuilder::new(ui).id_salt(egui::Id::new(id)).striped(true).sense(Sense::click_and_drag()).cell_layout(Layout::left_to_right(Align::Center)).auto_shrink([false, false]);
    if let Some(row) = view.scroll_to.take() {
        tb = tb.scroll_to_row(row + offset, Some(Align::Center));
    }
    let w = ui_width.max(300.0);
    let ncols_all = cols.len();
    if compact {
        tb = tb.column(Column::remainder().at_least(80.0).clip(true)).column(Column::auto().at_least(50.0));
    } else {
        // all but the last column have their own width (dragged in the header); the last takes the rest
        let share: &[f32] = if remote { &[0.28, 0.13, 0.12, 0.19, 0.12] } else { &[0.40, 0.14, 0.18] };
        if view.widths.len() != ncols_all - 1 {
            view.widths = share.iter().map(|f| (w * f).max(40.0).round()).collect();
        }
        for cw in &view.widths {
            tb = tb.column(Column::exact(*cw).clip(true));
        }
        tb = tb.column(Column::remainder().at_least(40.0).clip(true));
    }
    let mut resized: Vec<(usize, f32)> = Vec::new();
    let sort = view.sort.unwrap_or((SortCol::Name, true));
    let mut click: Option<(usize, egui::Modifiers)> = None;
    let mut dbl: Option<usize> = None;
    let mut ctx_row: Option<usize> = None;
    let selected = view.selected.clone();
    let mut menu_acts: Vec<Act> = vec![];
    let sel_entries: Vec<Entry> = arranged.iter().filter(|e| selected.contains(&e.name)).map(|e| (*e).clone()).collect();
    let ncols = cols.len();
    let mut rename = view.rename.take();
    let mut rename_resp: Option<egui::Response> = None;
    let mut on_name = false;
    tb.header(22.0, |mut h| {
        for (ci, (c, label)) in cols.iter().enumerate() {
            h.col(|ui| {
                ui.add_space(6.0);
                let arrow = if sort.0 == *c { if sort.1 { " ⏶" } else { " ⏷" } } else { "" };
                if ui.add(egui::Button::new(RichText::new(format!("{label}{arrow}")).strong()).frame(false)).clicked() {
                    header_click = Some(*c);
                }
                // the grip between this column and the next: only here in the header
                if !compact && ci + 1 < ncols {
                    let cell = ui.max_rect();
                    let grip = egui::Rect::from_min_max(egui::pos2(cell.right() - 7.0, cell.top()), egui::pos2(cell.right(), cell.bottom()));
                    let r = ui.interact(grip, egui::Id::new((id, "col_grip", ci)), Sense::drag());
                    let hot = r.hovered() || r.dragged();
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
                    }
                    if r.dragged() {
                        resized.push((ci, r.drag_delta().x));
                    }
                    let p = theme::pal();
                    let x = cell.right() - 1.0;
                    let (y0, y1) = if hot { (cell.top(), cell.bottom()) } else { (cell.top() + 4.0, cell.bottom() - 4.0) };
                    ui.painter().vline(x, y0..=y1, egui::Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
                }
            });
        }
    })
    .body(|body| {
        body.rows(20.0, n, |mut row| {
            let i = row.index();
            if parent_row && i == 0 {
                row.col(|ui| {
                    ui.add_space(4.0);
                    file_icon(ui, true);
                    ui.label("..");
                });
                for _ in 1..ncols {
                    row.col(|_| {});
                }
                let r = row.response();
                drawn.push(("..".into(), r.rect));
                // entries of this list dropped here move one folder up
                if same_drag && r.contains_pointer() {
                    drop_rect = Some(r.rect);
                    drop_name = Some(DropTo::Parent);
                }
                if r.double_clicked() {
                    menu_acts.push(Act::Up(side));
                }
                return;
            }
            let e = arranged[i - offset];
            row.set_selected(selected.contains(&e.name));
            let editing = rename.as_ref().is_some_and(|(old, _, _)| *old == e.name);
            let (name_rect, _) = row.col(|ui| {
                ui.add_space(4.0);
                file_icon(ui, e.is_dir);
                if editing {
                    if let Some((_, buf, focus)) = rename.as_mut() {
                        let out = egui::TextEdit::singleline(buf).desired_width(f32::INFINITY).show(ui);
                        if *focus {
                            *focus = false;
                            out.response.request_focus();
                            // select the name without its extension, as Explorer does
                            let stem = match buf.rfind('.') {
                                Some(p) if p > 0 && !e.is_dir => buf[..p].chars().count(),
                                _ => buf.chars().count(),
                            };
                            let mut state = out.state;
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem))));
                            state.store(ui.ctx(), out.response.id);
                        }
                        rename_resp = Some(out.response.response);
                    }
                } else {
                    ui.label(if e.is_link { format!("{} ↪", e.name) } else { e.name.clone() });
                }
            });
            row.col(|ui| {
                if !e.is_dir {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.0);
                        ui.label(exact_size(e.size)).on_hover_text(human_size(e.size));
                    });
                }
            });
            if !compact {
                row.col(|ui| {
                    ui.add_space(4.0);
                    ui.label(local::file_type(&e.name, e.is_dir));
                });
                row.col(|ui| {
                    ui.add_space(4.0);
                    ui.label(fmt_time(e.modified));
                });
            }
            if remote && !compact {
                row.col(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&e.perms).monospace());
                });
                row.col(|ui| {
                    ui.add_space(4.0);
                    ui.label(&e.owner);
                });
            }
            let r = row.response();
            if r.clicked() || r.secondary_clicked() {
                focus_click = true;
            }
            drawn.push((e.name.clone(), r.rect));
            // a drag over a folder: that folder becomes the target (from the other list: transfer
            // into it; from this list: move into it, but not into a link or a dragged folder itself)
            let own_target = same_drag && !e.is_link && !lt.dragged.contains(&e.name);
            if e.is_dir && (other_drag || own_target) && r.contains_pointer() {
                drop_rect = Some(r.rect);
                drop_name = Some(DropTo::Dir(e.name.clone()));
            }
            if r.drag_started() && (can_transfer || lt.can_drag) && !editing {
                drag_start = Some(if selected.contains(&e.name) { sel_entries.clone() } else { vec![e.clone()] });
                if !selected.contains(&e.name) {
                    ctx_row = Some(i - offset);
                }
            }
            if r.clicked() && !editing {
                click = Some((i - offset, mods));
                on_name = r.interact_pointer_pos().is_some_and(|p| name_rect.contains(p));
            }
            if r.double_clicked() {
                dbl = Some(i - offset);
            }
            if r.secondary_clicked() {
                ctx_row = Some(i - offset);
                let sel_for_menu = if selected.contains(&e.name) { sel_entries.clone() } else { vec![e.clone()] };
                let pos = r.interact_pointer_pos().unwrap_or(r.rect.left_bottom());
                menu_acts.push(Act::Menu(side, sel_for_menu, pos));
            }
        });
    });
    if let Some(c) = header_click {
        view.sort = Some(if sort.0 == c { (c, !sort.1) } else { (c, true) });
    }
    for (ci, dx) in resized {
        if let Some(cw) = view.widths.get_mut(ci) {
            *cw = (*cw + dx).clamp(40.0, 2000.0).round();
        }
    }
    if let (Some(r), Some(name)) = (drop_rect, drop_name) {
        let accent = theme::pal().accent;
        ui.painter().rect_filled(r, 3.0, accent.gamma_multiply(0.30));
        ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.5, accent), egui::StrokeKind::Inside);
        *lt.drop_dir = Some(name);
    }
    view.rows = drawn;
    if let Some(items) = drag_start {
        menu_acts.push(Act::DragStart(side, items));
    }
    if focus_click {
        menu_acts.push(Act::Focus(side));
    }
    // in-place rename: Enter or clicking elsewhere keeps the new name, Escape cancels
    let mut rename_done = false;
    if let (Some((old, new, _)), Some(r)) = (&rename, &rename_resp) {
        if r.lost_focus() {
            rename_done = true;
            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let new = new.trim().to_string();
            if !esc && !new.is_empty() && new != *old {
                menu_acts.push(Act::RenameTo(side, old.clone(), new));
            }
        }
    } else if let (Some((old, _, _)), None) = (&rename, &rename_resp) {
        // the entry disappeared (refresh, filter): stop editing. A row that only scrolled out of
        // view is not drawn either, but it is still listed and keeps its typed name.
        rename_done = !arranged.iter().any(|e| e.name == *old);
    }
    if !rename_done {
        view.rename = rename;
    }
    let name_at = |i: usize| arranged[i].name.clone();
    // second single click on the selected name -> rename after a short pause
    if let Some((i, m)) = click {
        let nm = name_at(i);
        let was_only = view.selected.len() == 1 && view.selected.contains(&nm);
        view.rename_pending = if was_only && on_name && !m.any() && dbl.is_none() && view.rename.is_none() { Some((nm, Instant::now())) } else { None };
    }
    if dbl.is_some() {
        view.rename_pending = None;
    }
    if let Some((nm, at)) = view.rename_pending.clone() {
        if at.elapsed() >= RENAME_DELAY {
            if view.selected.len() == 1 && view.selected.contains(&nm) {
                view.start_rename(&nm);
            } else {
                view.rename_pending = None;
            }
        } else {
            ui.ctx().request_repaint_after(RENAME_DELAY - at.elapsed());
        }
    }
    if let Some((i, m)) = click {
        if m.shift {
            let (lo, hi) = shift_range(view.anchor, i, arranged.len());
            if !m.command {
                view.selected.clear();
            }
            for k in lo..=hi {
                view.selected.insert(name_at(k));
            }
            view.cursor = Some(i);
        } else if m.command {
            let nm = name_at(i);
            if !view.selected.remove(&nm) {
                view.selected.insert(nm);
            }
            view.anchor = Some(i);
            view.cursor = Some(i);
        } else {
            view.selected.clear();
            view.selected.insert(name_at(i));
            view.anchor = Some(i);
            view.cursor = Some(i);
        }
    }
    if let Some(i) = ctx_row {
        let nm = name_at(i);
        if !view.selected.contains(&nm) {
            view.selected.clear();
            view.selected.insert(nm);
            view.anchor = Some(i);
        }
    }
    if let Some(i) = dbl {
        let e = arranged[i].clone();
        if e.is_dir || can_transfer {
            menu_acts.push(Act::Open(side, e));
        }
    }
    // not behind a modal: Enter, Backspace and Delete there would act on the list unseen
    let behind_modal = !ui.ctx().memory(|m| m.allows_interaction(ui.layer_id()));
    if lt.focused && !behind_modal && !ui.ctx().egui_wants_keyboard_input() && !rename_done && view.rename.is_none() {
        list_keys(ui, &arranged, view, side, can_transfer, &mut menu_acts);
    }
    acts.extend(menu_acts);
}

/// The rows a Shift+click selects: from the anchor to the clicked row `i`. An anchor that is
/// no longer a row of the list (its file was deleted, a filter shortened the list) is ignored.
fn shift_range(anchor: Option<usize>, i: usize, len: usize) -> (usize, usize) {
    let a = anchor.filter(|a| *a < len).unwrap_or(i);
    if a <= i { (a, i) } else { (i, a) }
}

/// Enter was pressed, and it is taken: a path field confirmed with it must not leave it to the list
/// below, which would open its selected folder too (inside the folder just typed).
fn enter_taken(ui: &egui::Ui) -> bool {
    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

/// The usual list keys: letters jump to names, arrows, Home/End, Page Up/Down (Shift extends),
/// Ctrl+A, Enter, Backspace / Alt+Up (folder up), Delete, F2, F5, Escape, Ctrl+Shift+N.
fn list_keys(ui: &mut egui::Ui, arranged: &[&Entry], view: &mut ListView, side: Side, can_transfer: bool, menu_acts: &mut Vec<Act>) {
    let typed: String = ui.input(|i| {
        if i.modifiers.ctrl || i.modifiers.command || i.modifiers.alt {
            return String::new();
        }
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    });
    let len = arranged.len();
    if !typed.is_empty() && len > 0 {
        let now = Instant::now();
        if view.typed_at.is_none_or(|t| now.duration_since(t) > Duration::from_millis(1000)) {
            view.typed.clear();
        }
        view.typed_at = Some(now);
        view.typed.push_str(&typed.to_lowercase());
        let q = view.typed.clone();
        let names: Vec<String> = arranged.iter().map(|e| e.name.to_lowercase()).collect();
        let first = q.chars().next().unwrap_or(' ');
        let same_letter = q.chars().all(|c| c == first);
        let cur = view.anchor.filter(|a| *a < len);
        let found = if same_letter {
            let start = cur.map(|c| c + 1).unwrap_or(0);
            (0..len).map(|k| (start + k) % len).find(|&i| names[i].starts_with(first))
        } else {
            let start = cur.unwrap_or(0);
            (0..len).map(|k| (start + k) % len).find(|&i| names[i].starts_with(&q))
        };
        if let Some(i) = found {
            view.selected.clear();
            view.selected.insert(arranged[i].name.clone());
            view.anchor = Some(i);
            view.cursor = Some(i);
            view.scroll_to = Some(i);
            view.rename_pending = None;
            ui.ctx().request_repaint();
        }
    }
    let page = ((ui.available_height().max(ui.clip_rect().height()) / 20.0) as usize).clamp(5, 60);
    let (nav, shift, enter, del, f5, all, back, f2, esc, new_dir) = ui.input(|i| {
        let m = i.modifiers;
        let up_dir = m.alt && i.key_pressed(egui::Key::ArrowUp);
        let mut nav: Option<i64> = None;
        if !m.alt {
            if i.key_pressed(egui::Key::ArrowUp) {
                nav = Some(-1);
            } else if i.key_pressed(egui::Key::ArrowDown) {
                nav = Some(1);
            } else if i.key_pressed(egui::Key::PageUp) {
                nav = Some(-(page as i64));
            } else if i.key_pressed(egui::Key::PageDown) {
                nav = Some(page as i64);
            } else if i.key_pressed(egui::Key::Home) {
                nav = Some(i64::MIN);
            } else if i.key_pressed(egui::Key::End) {
                nav = Some(i64::MAX);
            }
        }
        (
            nav,
            m.shift,
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Delete),
            i.key_pressed(egui::Key::F5),
            m.command && i.key_pressed(egui::Key::A),
            (i.key_pressed(egui::Key::Backspace) && !m.command) || up_dir,
            i.key_pressed(egui::Key::F2),
            i.key_pressed(egui::Key::Escape),
            m.command && m.shift && i.key_pressed(egui::Key::N),
        )
    });
    if let (Some(step), true) = (nav, len > 0) {
        let cur = view.cursor.or(view.anchor).filter(|c| *c < len);
        let target = match (step, cur) {
            (i64::MIN, _) => 0,
            (i64::MAX, _) => len - 1,
            (_, None) => {
                if step < 0 {
                    len - 1
                } else {
                    0
                }
            }
            (s, Some(c)) => (c as i64 + s).clamp(0, len as i64 - 1) as usize,
        };
        if shift {
            let a = view.anchor.filter(|a| *a < len).unwrap_or(cur.unwrap_or(target));
            let (lo, hi) = if a <= target { (a, target) } else { (target, a) };
            view.selected.clear();
            for e in &arranged[lo..=hi] {
                view.selected.insert(e.name.clone());
            }
            view.anchor = Some(a);
        } else {
            view.selected.clear();
            view.selected.insert(arranged[target].name.clone());
            view.anchor = Some(target);
        }
        view.cursor = Some(target);
        view.scroll_to = Some(target);
        view.rename_pending = None;
        ui.ctx().request_repaint();
    }
    if esc {
        view.selected.clear();
        view.rename_pending = None;
    }
    if new_dir {
        menu_acts.push(Act::Mkdir(side));
    }
    let sel: Vec<Entry> = arranged.iter().filter(|e| view.selected.contains(&e.name)).map(|e| (*e).clone()).collect();
    if f2 && sel.len() == 1 {
        view.start_rename(&sel[0].name);
    }
    if enter && !sel.is_empty() {
        if sel.len() == 1 && sel[0].is_dir {
            menu_acts.push(Act::Open(side, sel[0].clone()));
        } else if can_transfer {
            menu_acts.push(Act::Transfer(side, sel.clone()));
        }
    }
    if del && !sel.is_empty() {
        menu_acts.push(Act::Delete(side, sel));
    }
    if f5 {
        menu_acts.push(Act::Refresh(side));
    }
    if back {
        menu_acts.push(Act::Up(side));
    }
    if all {
        for e in arranged {
            view.selected.insert(e.name.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_list_steps_back_and_forward_through_its_folders() {
        let s = |x: &str| x.to_string();
        let mut t = Trail::default();
        // the first listing is no step
        remote_moved(&mut t, None, &s(""), &s("/"));
        assert_eq!(t.next(false), None);
        remote_moved(&mut t, None, &s("/"), &s("/www"));
        remote_moved(&mut t, None, &s("/www"), &s("/www/img"));
        // back was asked for and the server shows that folder: the way forward is kept
        assert_eq!(t.next(false), Some(&s("/www")));
        remote_moved(&mut t, Some((false, s("/www"))), &s("/www/img"), &s("/www"));
        assert_eq!((t.next(false), t.next(true)), (Some(&s("/")), Some(&s("/www/img"))));
        remote_moved(&mut t, Some((true, s("/www/img"))), &s("/www"), &s("/www/img"));
        assert_eq!((t.next(false), t.next(true)), (Some(&s("/www")), None));
        // another folder arrived than the step asked for: a newly opened folder
        remote_moved(&mut t, Some((false, s("/www"))), &s("/www/img"), &s("/etc"));
        assert_eq!((t.next(false), t.next(true)), (Some(&s("/www/img")), None));
    }

    #[test]
    fn the_local_list_steps_back_and_forward_through_its_folders() {
        let base = std::env::temp_dir().join(format!("osulzer-connect-trail-{}", std::process::id()));
        let sub = base.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let mut l = LocalSide::new(base.clone(), false);
        let start = l.dir.clone();
        l.cd(sub.clone(), false);
        let inner = l.dir.clone();
        assert_ne!(start, inner);
        l.step(false, false);
        assert_eq!(l.dir, start);
        l.step(false, false);
        assert_eq!(l.dir, start, "nothing further back");
        l.step(true, false);
        assert_eq!(l.dir, inner);
        let _ = std::fs::remove_dir_all(&base);
    }

    thread_local! {
        /// Error messages the file tab handed out in the test frames of this thread.
        static ERRORS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
    }

    fn keep_errors(events: Vec<FileEvent>) {
        for e in events {
            if let FileEvent::Error(m) = e {
                ERRORS.with(|v| v.borrow_mut().push(m));
            }
        }
    }

    fn view_frame(ctx: &egui::Context, ft: &mut FileTab, events: Vec<egui::Event>) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 1000.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                keep_errors(ft.ui(ui));
            });
        });
        out.textures_delta.clear();
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    /// A path typed into the local path field and confirmed with Enter opens that folder, and not
    /// also the folder that was selected in the list before (which made `\\server\share\.bun`).
    #[test]
    fn enter_in_the_path_field_opens_the_path_and_not_the_selected_folder_inside_it() {
        let base = std::env::temp_dir().join(format!("osulzer-connect-path-enter-{}", std::process::id()));
        let (home, target) = (base.join("home"), base.join("share"));
        std::fs::create_dir_all(home.join(".bun")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        // the local tree folded: the search for the path field below clicks all over the top
        ft.globals.edit_favs(|f| f.tree.local_folded = true);
        ft.local = LocalSide::new(home.clone(), true);
        ft.local.view.selected.insert(".bun".into());
        ft.focus = Side::Local;
        view_frame(&ctx, &mut ft, vec![]);
        // find the local path field: the field whose text a typed letter changes
        let mut found = false;
        'scan: for y in (0..120).step_by(4) {
            for x in (40..560).step_by(40) {
                let p = egui::pos2(x as f32, y as f32);
                let click = vec![
                    egui::Event::PointerMoved(p),
                    egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                    egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
                ];
                view_frame(&ctx, &mut ft, click);
                let before = ft.local.view.path_edit.clone();
                view_frame(&ctx, &mut ft, vec![egui::Event::Text("Q".into())]);
                if ft.local.view.path_edit != before {
                    found = true;
                    break 'scan;
                }
            }
        }
        assert!(found, "no local path field found");
        assert!(ft.local.view.selected.contains(".bun"), "the folder in the list is no longer selected");
        ft.local.view.path_edit = target.display().to_string();
        view_frame(&ctx, &mut ft, vec![key(egui::Key::Enter)]);
        view_frame(&ctx, &mut ft, vec![]);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(ft.local.dir, local::normalize(&target), "Enter also opened the selected folder");
    }

    #[test]
    fn the_sound_comes_once_when_the_queue_runs_empty_after_a_transfer() {
        let (mut was, mut seen) = (false, 0);
        // nothing queued yet
        assert!(!transfers_done(&mut was, &mut seen, 0, 0));
        // three files waiting, then one left, then none: once
        assert!(!transfers_done(&mut was, &mut seen, 3, 0));
        assert!(!transfers_done(&mut was, &mut seen, 1, 2));
        assert!(transfers_done(&mut was, &mut seen, 0, 3));
        assert!(!transfers_done(&mut was, &mut seen, 0, 3));
        // everything cancelled: no file went through, no sound
        assert!(!transfers_done(&mut was, &mut seen, 2, 3));
        assert!(!transfers_done(&mut was, &mut seen, 0, 3));
    }

    #[test]
    fn a_shift_range_never_reaches_past_the_list() {
        assert_eq!(shift_range(Some(2), 5, 10), (2, 5));
        assert_eq!(shift_range(Some(7), 3, 10), (3, 7));
        assert_eq!(shift_range(None, 4, 10), (4, 4));
        // the anchor row is gone (file deleted, list filtered shorter): the click stands alone
        assert_eq!(shift_range(Some(9), 1, 3), (1, 1));
        assert_eq!(shift_range(Some(3), 1, 3), (1, 1));
    }

    fn globals() -> Arc<Globals> {
        Globals::new(egui::Context::default(), crate::ftp::model::Settings::default(), &crate::ftp::state::FtpState::default())
    }

    thread_local! {
        static SIDE_WITH_MAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The sidebar has the keyboard (clicked last), as the app tells it.
        static SIDE_KEYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn the_sidebar_list_marks_several_entries_next_to_the_tab_view() {
        SIDE_WITH_MAIN.with(|c| c.set(true));
        the_sidebar_list_marks_several_entries();
    }

    /// One frame of the sidebar list in a 260 x 700 window, with these input events.
    fn side_frame(ctx: &egui::Context, ft: &mut FileTab, events: Vec<egui::Event>) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(if SIDE_WITH_MAIN.with(|c| c.get()) { 1200.0 } else { 260.0 }, 1000.0))), events, ..Default::default() };
        let both = SIDE_WITH_MAIN.with(|c| c.get());
        let keys = SIDE_KEYS.with(|c| c.get());
        let mut out = ctx.run_ui(raw, |ui| {
            if both {
                // the tab's own file view on screen too (SSH tab on "Both", or an FTP tab)
                egui::Panel::left("test_side").exact_size(260.0).show(ui, |ui| {
                    keep_errors(ft.side_ui(ui, false, keys));
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    keep_errors(ft.ui(ui));
                });
            } else {
                keep_errors(ft.side_ui(ui, true, keys));
            }
        });
        out.textures_delta.clear();
    }

    /// A full click at `y` (press in one frame, release in the next), with `mods`.
    fn side_click(ctx: &egui::Context, ft: &mut FileTab, y: f32, mods: egui::Modifiers) {
        let pos = egui::pos2(110.0, y);
        side_frame(ctx, ft, vec![egui::Event::ModifiersChanged(mods), egui::Event::PointerMoved(pos)]);
        side_frame(ctx, ft, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: mods }]);
        side_frame(ctx, ft, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: mods }]);
        // past the double-click time, so the next click is a new one
        side_frame(ctx, ft, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    }

    /// The y of the row showing `name` (found by clicking down the list).
    fn side_row_y(ctx: &egui::Context, ft: &mut FileTab, name: &str) -> f32 {
        for _ in 0..3 {
            side_frame(ctx, ft, vec![]);
        }
        row_at(&ft.side_view, name).y
    }

    /// While a file tab asks something in front of everything, the terminal beside it must not take the keys.
    #[test]
    fn a_file_tab_says_when_it_asks_in_front_of_everything() {
        let mut ft = FileTab::demo(1, globals());
        assert!(!ft.modal_open());
        ft.dialog = Some(Dialog::Info("a".into(), "b".into()));
        assert!(ft.modal_open());
        ft.dialog = None;
        ft.hostkey_refused = Some(crate::ftp::session::HostKeyRefusal { key: String::new(), fingerprint: String::new(), old: String::new(), in_ftp_json: false });
        assert!(ft.modal_open());
        ft.hostkey_refused = None;
        assert!(!ft.modal_open());
    }

    #[test]
    fn the_sidebar_list_marks_several_entries() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        // names longer than the narrow list: cut with "…", as on a real server
        let long_a = "a-rather-long-file-name-for-the-sidebar-one.txt";
        let long_b = "a-rather-long-file-name-for-the-sidebar-two.txt";
        for n in [long_a, long_b] {
            ft.remote_entries.push(Entry { name: n.into(), size: 10, ..Default::default() });
        }
        side_frame(&ctx, &mut ft, vec![]);
        let y_css = side_row_y(&ctx, &mut ft, "css");
        let y_a = side_row_y(&ctx, &mut ft, long_a);
        let y_b = side_row_y(&ctx, &mut ft, long_b);
        side_click(&ctx, &mut ft, y_css, egui::Modifiers::NONE);
        // what a click on a name hits: the whole row, never the name's text
        side_frame(&ctx, &mut ft, vec![egui::Event::PointerMoved(egui::pos2(110.0, y_a))]);
        let target = ctx.viewport(|vp| vp.hits.click.map(|w| w.rect.width()));
        assert!(target.is_some_and(|w| w > 150.0), "click target {target:?} is the row");
        side_click(&ctx, &mut ft, y_a, egui::Modifiers::COMMAND);
        side_click(&ctx, &mut ft, y_b, egui::Modifiers::COMMAND);
        let mut got: Vec<&String> = ft.remote_view.selected.iter().collect();
        got.sort();
        assert_eq!(got, vec![long_a, long_b, "css"], "Ctrl+click adds to the marks, also on a cut name");
    }

    fn press(p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// Where the row showing `name` was drawn last (".." for the parent row); the first frames
    /// only measure, so draw a few before asking.
    fn row_at(v: &ListView, name: &str) -> egui::Pos2 {
        v.rows.iter().filter(|(_, r)| r.is_finite()).find(|(n, _)| n == name).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no row {name}: {:?}", v.rows.iter().map(|(n, _)| n).collect::<Vec<_>>()))
    }

    /// Press at `from`, move in steps to `to`, release there; `frame` draws one frame.
    fn drag_with(ctx: &egui::Context, ft: &mut FileTab, frame: fn(&egui::Context, &mut FileTab, Vec<egui::Event>), from: egui::Pos2, to: egui::Pos2) {
        frame(ctx, ft, vec![egui::Event::PointerMoved(from)]);
        frame(ctx, ft, vec![press(from, true)]);
        for i in 1..=6 {
            let p = from + (to - from) * (i as f32 / 6.0);
            frame(ctx, ft, vec![egui::Event::PointerMoved(p)]);
        }
        frame(ctx, ft, vec![press(to, false)]);
        frame(ctx, ft, vec![]);
    }

    fn moves(ft: &FileTab) -> Vec<(Vec<String>, String)> {
        ft.demo_sent.iter().filter_map(|c| match c { Cmd::Move { from, to_dir } => Some((from.clone(), to_dir.clone())), _ => None }).collect()
    }

    #[test]
    fn dragging_a_remote_file_onto_a_folder_of_the_same_list_sends_a_move() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.remote_view, "index.html"), row_at(&ft.remote_view, "assets"));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        assert_eq!(moves(&ft), vec![(vec!["/var/www/html/index.html".to_string()], "/var/www/html/assets".to_string())]);
    }

    #[test]
    fn dragging_onto_the_parent_row_moves_one_level_up() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.remote_view, "index.html"), row_at(&ft.remote_view, ".."));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        assert_eq!(moves(&ft), vec![(vec!["/var/www/html/index.html".to_string()], "/var/www".to_string())]);
    }

    #[test]
    fn a_short_click_or_a_drop_onto_itself_moves_nothing() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let a = row_at(&ft.remote_view, "assets");
        view_frame(&ctx, &mut ft, vec![egui::Event::PointerMoved(a)]);
        view_frame(&ctx, &mut ft, vec![press(a, true)]);
        view_frame(&ctx, &mut ft, vec![press(a, false)]);
        drag_with(&ctx, &mut ft, view_frame, a, a + Vec2::new(30.0, 2.0));
        assert!(moves(&ft).is_empty(), "{:?}", moves(&ft));
    }

    #[test]
    fn local_drag_onto_a_folder_moves_it_on_disk() {
        let base = std::env::temp_dir().join(format!("osulzer-connect-local-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("dst")).unwrap();
        std::fs::write(base.join("f.txt"), "x").unwrap();
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        ft.local = LocalSide::new(base.clone(), true);
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.local.view, "f.txt"), row_at(&ft.local.view, "dst"));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        let moved = base.join("dst/f.txt").is_file() && !base.join("f.txt").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(moved, "the file was not moved");
        assert!(moves(&ft).is_empty());
    }

    #[test]
    fn a_drag_from_the_sidebar_list_moves_once() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        SIDE_WITH_MAIN.with(|c| c.set(true));
        for _ in 0..3 {
            side_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.side_view, "about.html"), row_at(&ft.side_view, "css"));
        drag_with(&ctx, &mut ft, side_frame, a, b);
        SIDE_WITH_MAIN.with(|c| c.set(false));
        assert_eq!(moves(&ft), vec![(vec!["/var/www/html/about.html".to_string()], "/var/www/html/css".to_string())]);
        // and with only the sidebar on screen
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            side_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.side_view, "about.html"), row_at(&ft.side_view, "css"));
        drag_with(&ctx, &mut ft, side_frame, a, b);
        assert_eq!(moves(&ft).len(), 1);
    }

    #[test]
    fn a_queued_path_cannot_be_moved() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        lock(&ft.tab.shared).queue.push(crate::ftp::session::QueueItem::new(99, crate::ftp::session::Direction::Upload, PathBuf::new(), "/var/www/html/index.html".into(), 1));
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let (a, b) = (row_at(&ft.remote_view, "index.html"), row_at(&ft.remote_view, "assets"));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        assert!(moves(&ft).is_empty());
        assert!(ERRORS.with(|e| e.borrow().len()) > 0, "the person is told why");
    }

    /// The tree row of `path` at `place`: (row centre, arrow centre).
    fn tree_at(ft: &FileTab, place: TreePlace, path: &str) -> (egui::Pos2, egui::Pos2) {
        ft.tree_rows.iter().find(|(pl, p, r, _)| *pl == place && p == path && r.is_finite()).map(|(_, _, r, a)| (r.center(), a.center())).unwrap_or_else(|| panic!("no tree row {path}: {:?}", ft.tree_rows.iter().map(|(_, p, _, _)| p).collect::<Vec<_>>()))
    }

    fn click_at(ctx: &egui::Context, ft: &mut FileTab, frame: fn(&egui::Context, &mut FileTab, Vec<egui::Event>), p: egui::Pos2) {
        frame(ctx, ft, vec![egui::Event::PointerMoved(p)]);
        frame(ctx, ft, vec![press(p, true)]);
        frame(ctx, ft, vec![press(p, false)]);
        frame(ctx, ft, vec![]);
    }

    fn tab_tree(ctx: &egui::Context) -> FileTab {
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            view_frame(ctx, &mut ft, vec![]);
        }
        ft
    }

    #[test]
    fn clicking_a_tree_folder_opens_it() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        let (row, _) = tree_at(&ft, TreePlace::Tab, "/var/www");
        click_at(&ctx, &mut ft, view_frame, row + Vec2::new(40.0, 0.0));
        assert!(ft.demo_sent.iter().any(|c| matches!(c, Cmd::List(d) if d == "/var/www")), "the folder was not opened");
    }

    #[test]
    fn opening_an_unloaded_folder_asks_for_its_subfolders() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        let (_, arrow) = tree_at(&ft, TreePlace::Tab, "/var/www/html/uploads");
        click_at(&ctx, &mut ft, view_frame, arrow);
        assert!(ft.demo_sent.iter().any(|c| matches!(c, Cmd::ListDirs(d) if d == "/var/www/html/uploads")), "no ListDirs");
        assert!(!ft.demo_sent.iter().any(|c| matches!(c, Cmd::List(_))), "the arrow opened the folder");
        assert!(lock(&ft.tab.shared).tree.node("/var/www/html/uploads").is_some_and(|n| n.loading));
    }

    #[test]
    fn an_unfolded_folder_is_read_again_after_a_refresh() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        lock(&ft.tab.shared).tree.expanded.insert("/var/www/html/uploads".into());
        view_frame(&ctx, &mut ft, vec![]);
        assert!(ft.demo_sent.iter().any(|c| matches!(c, Cmd::ListDirs(d) if d == "/var/www/html/uploads")), "the folder shows open and empty, and nothing reads it");
        let n = ft.demo_sent.len();
        view_frame(&ctx, &mut ft, vec![]);
        assert_eq!(ft.demo_sent.len(), n, "asked again in the next frame");
    }

    #[test]
    fn a_folder_left_loading_is_asked_for_again() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        lock(&ft.tab.shared).tree.set_loading("/var/www/html/uploads");
        let (_, arrow) = tree_at(&ft, TreePlace::Tab, "/var/www/html/uploads");
        click_at(&ctx, &mut ft, view_frame, arrow);
        assert!(ft.demo_sent.iter().any(|c| matches!(c, Cmd::ListDirs(d) if d == "/var/www/html/uploads")), "not asked again");
    }

    #[test]
    fn dropping_onto_a_tree_folder_moves_there() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        let a = row_at(&ft.remote_view, "index.html");
        let (b, _) = tree_at(&ft, TreePlace::Tab, "/var/www");
        drag_with(&ctx, &mut ft, view_frame, a, b);
        assert_eq!(moves(&ft), vec![(vec!["/var/www/html/index.html".to_string()], "/var/www".to_string())]);
    }

    #[test]
    fn dropping_local_files_onto_a_tree_folder_uploads_there() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        let a = row_at(&ft.local.view, "robots.txt");
        let (b, _) = tree_at(&ft, TreePlace::Tab, "/var/www/html/css");
        drag_with(&ctx, &mut ft, view_frame, a, b);
        assert_eq!(ft.demo_transfers, vec![(Side::Local, "/var/www/html/css".to_string())]);
    }

    #[test]
    fn folding_the_tree_keeps_only_its_header() {
        let ctx = egui::Context::default();
        let mut ft = tab_tree(&ctx);
        let fold = ft.tree_fold[0].expect("fold button drawn").center();
        click_at(&ctx, &mut ft, view_frame, fold);
        assert!(ft.globals.favs().tree.tab_folded, "not folded");
        assert!(!ft.globals.favs().tree.side_folded);
        assert!(ft.tree_rows.iter().all(|(pl, ..)| *pl != TreePlace::Tab), "rows still drawn");
    }

    /// A demo tab whose local side shows `base/a` (with `base/a/b` and the file `base/a/f.txt`).
    fn local_tree_tab(ctx: &egui::Context, name: &str) -> (FileTab, PathBuf) {
        let base = local::normalize(&std::env::temp_dir().join(format!("osulzer-connect-ltree-{name}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("b")).unwrap();
        std::fs::write(base.join("a").join("f.txt"), "x").unwrap();
        let mut ft = FileTab::demo(1, globals());
        ft.local = LocalSide::new(base.join("a"), true);
        for _ in 0..4 {
            view_frame(ctx, &mut ft, vec![]);
        }
        (ft, base)
    }

    #[test]
    fn the_local_tree_shows_the_chain_and_opens_a_folder_on_click() {
        let ctx = egui::Context::default();
        let (mut ft, base) = local_tree_tab(&ctx, "click");
        let (row, _) = tree_at(&ft, TreePlace::Local, &local::tree_path(&base.join("a").join("b")));
        click_at(&ctx, &mut ft, view_frame, row + Vec2::new(30.0, 0.0));
        let dir = ft.local.dir.clone();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(dir, base.join("a").join("b"));
    }

    #[test]
    fn the_local_tree_follows_the_local_folder() {
        let ctx = egui::Context::default();
        let (ft, base) = local_tree_tab(&ctx, "scroll");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(ft.tree_scrolled[TreePlace::Local.index()], local::tree_path(&base.join("a")), "the local tree scrolls to the server's folder");
    }

    #[test]
    fn a_folder_made_in_the_app_shows_in_the_local_tree() {
        let ctx = egui::Context::default();
        let (mut ft, base) = local_tree_tab(&ctx, "mkdir");
        ft.confirm_dialog(Dialog::Mkdir { side: Side::Local, name: "neu".into() });
        for _ in 0..3 {
            view_frame(&ctx, &mut ft, vec![]);
        }
        let shown = ft.tree_rows.iter().any(|(pl, p, ..)| *pl == TreePlace::Local && *p == local::tree_path(&base.join("a").join("neu")));
        let _ = std::fs::remove_dir_all(&base);
        assert!(shown, "the new folder is missing in the tree");
    }

    #[test]
    fn refreshing_the_local_side_keeps_the_drives() {
        let ctx = egui::Context::default();
        let (mut ft, base) = local_tree_tab(&ctx, "refresh");
        ft.apply(vec![Act::Refresh(Side::Local)]);
        let _ = std::fs::remove_dir_all(&base);
        if cfg!(windows) {
            assert!(ft.local_tree.node("/").is_some(), "the drives are asked for again");
        }
    }

    #[test]
    fn a_local_drag_onto_a_local_tree_folder_moves_it() {
        let ctx = egui::Context::default();
        let (mut ft, base) = local_tree_tab(&ctx, "move");
        let a = row_at(&ft.local.view, "f.txt");
        let (b, _) = tree_at(&ft, TreePlace::Local, &local::tree_path(&base));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        let moved = base.join("f.txt").is_file() && !base.join("a").join("f.txt").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(moved, "the file was not moved up");
    }

    #[test]
    fn a_server_drag_onto_a_local_tree_folder_downloads_there() {
        let ctx = egui::Context::default();
        let (mut ft, base) = local_tree_tab(&ctx, "down");
        let a = row_at(&ft.remote_view, "index.html");
        let (b, _) = tree_at(&ft, TreePlace::Local, &local::tree_path(&base.join("a").join("b")));
        drag_with(&ctx, &mut ft, view_frame, a, b);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(ft.demo_transfers, vec![(Side::Remote, base.join("a").join("b").display().to_string())]);
    }

    #[test]
    fn the_sidebar_shows_the_tree_too() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        for _ in 0..3 {
            side_frame(&ctx, &mut ft, vec![]);
        }
        let (row, _) = tree_at(&ft, TreePlace::Side, "/var/www/html");
        let (a, b) = (row_at(&ft.side_view, "about.html"), tree_at(&ft, TreePlace::Side, "/var/www/html/uploads").0);
        assert!(row.y < a.y, "the tree is above the list");
        drag_with(&ctx, &mut ft, side_frame, a, b);
        assert_eq!(moves(&ft), vec![(vec!["/var/www/html/about.html".to_string()], "/var/www/html/uploads".to_string())]);
    }

    #[test]
    fn the_sidebar_list_takes_the_keys_only_when_it_has_the_keyboard() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        side_frame(&ctx, &mut ft, vec![]);
        side_row_y(&ctx, &mut ft, "wp-config.php");
        let delete = vec![egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
        // the terminal has the keyboard: Delete is its, the list asks nothing
        SIDE_KEYS.with(|c| c.set(false));
        side_frame(&ctx, &mut ft, delete.clone());
        assert!(ft.dialog.is_none(), "the list took a key meant for the terminal");
        // clicked last: Delete asks whether to delete the marked file
        SIDE_KEYS.with(|c| c.set(true));
        side_frame(&ctx, &mut ft, delete);
        SIDE_KEYS.with(|c| c.set(false));
        assert!(matches!(ft.dialog, Some(Dialog::Delete { .. })), "Delete in the sidebar list did nothing");
    }

    #[test]
    fn a_click_on_the_free_space_of_a_list_unmarks() {
        let ctx = egui::Context::default();
        let mut ft = FileTab::demo(1, globals());
        side_frame(&ctx, &mut ft, vec![]);
        let y = side_row_y(&ctx, &mut ft, "wp-config.php");
        assert_eq!(ft.remote_view.selected.len(), 1);
        // below the last entry: nothing there
        side_click(&ctx, &mut ft, y + 80.0, egui::Modifiers::NONE);
        assert!(ft.remote_view.selected.is_empty(), "still marked: {:?}", ft.remote_view.selected);
    }

    #[test]
    fn the_two_lists_share_the_width_and_keep_it_when_the_window_grows() {
        let area = |w: f32| egui::Rect::from_min_size(egui::pos2(10.0, 0.0), Vec2::new(w, 300.0));
        let (l, g, r) = split_rects(area(1000.0), 0.5, 10.0);
        assert!((l.width() - r.width()).abs() < 0.5, "equal halves: {} / {}", l.width(), r.width());
        assert_eq!((l.left(), r.right()), (10.0, 1010.0));
        assert!((g.left() - l.right()).abs() < 0.01 && (r.left() - g.right()).abs() < 0.01 && (g.width() - 10.0).abs() < 0.01);
        let (l, _, r) = split_rects(area(2000.0), 0.5, 10.0);
        assert!((l.width() - r.width()).abs() < 0.5, "still halves after the window grew");
        let (l, _, r) = split_rects(area(1000.0), 0.3, 10.0);
        assert!((l.width() - 297.0).abs() < 0.5 && r.width() > 600.0);
        let (l, _, r) = split_rects(area(1000.0), 0.01, 10.0);
        assert!(l.width() >= 200.0 && r.width() >= 200.0, "each list keeps 200 pt");
    }

    #[test]
    fn typed_password_reaches_waiting_file_view() {
        let site = Site { host: "127.0.0.1".into(), port: 9, user: "u".into(), protocol: crate::ftp::model::Protocol::Sftp, ..Default::default() };
        let mut ft = FileTab::with_tab(1, site.clone(), globals(), Arc::new(Tab::open_idle(1, site, globals())), PathBuf::new());
        ft.password = Some(dialogs::PasswordAsk::new("Ask", true));
        assert!(ft.supply_password("geheim".into()));
        assert!(ft.password.is_none());
        assert_eq!(ft.site.password, "geheim");
        ft.close();
        // a view that is connected and asks for nothing keeps its connection
        let mut idle = FileTab::demo(2, globals());
        assert!(!idle.supply_password("x".into()));
    }

    #[test]
    fn diagnosis_report_has_no_password() {
        let site = Site { name: "web".into(), host: "127.0.0.1".into(), port: 9, user: "u".into(), password: "Sehr-Geheim-42".into(), ..Default::default() };
        let ft = FileTab::with_tab(1, site.clone(), globals(), Arc::new(Tab::open_idle(1, site, globals())), PathBuf::new());
        lock(&ft.tab.shared).log(crate::ftp::remote::LogKind::Command, "PASS Sehr-Geheim-42");
        lock(&ft.tab.shared).log(crate::ftp::remote::LogKind::Error, "login with Sehr-Geheim-42 refused");
        let r = ft.diagnosis_report();
        assert!(!r.contains("Sehr-Geheim-42"), "{r}");
        assert!(r.contains("127.0.0.1") && r.contains("refused"));
        ft.close();
    }

    #[test]
    fn a_known_password_is_offered_once_per_change() {
        let site = Site { host: "127.0.0.1".into(), port: 9, user: "u".into(), password: "B".into(), protocol: crate::ftp::model::Protocol::Sftp, ..Default::default() };
        let mut ft = FileTab::with_tab(1, site.clone(), globals(), Arc::new(Tab::open_idle(1, site, globals())), PathBuf::new());
        ft.seen_password = Some("B".into());
        // the person typed A in the view's own window; the stored B must not be tried again
        ft.site.password = "A".into();
        ft.password = Some(dialogs::PasswordAsk::new("Ask", true));
        assert!(!ft.offer_known_password("B"));
        assert!(ft.password.is_some());
        // a new password typed at the terminal is tried once
        assert!(ft.offer_known_password("C"));
        assert_eq!(ft.site.password, "C");
        ft.password = Some(dialogs::PasswordAsk::new("Ask", true));
        assert!(!ft.offer_known_password("C"));
        ft.close();
    }

    use crate::ftp::remote::{self, Entry};

    fn e(name: &str, dir: bool, size: u64) -> Entry {
        Entry { name: name.into(), is_dir: dir, size, ..Default::default() }
    }

    #[test]
    fn join_remote() {
        assert_eq!(remote::join("/a/", "b"), "/a/b");
        assert_eq!(remote::join("/a", "b"), "/a/b");
    }

    #[test]
    fn parent_remote() {
        assert_eq!(remote::parent("/a/b"), "/a");
        assert_eq!(remote::parent("/"), "/");
    }

    #[test]
    fn folders_come_before_files() {
        let list = vec![e("b.txt", false, 5), e("zeta", true, 0), e("A.txt", false, 9), e("alpha", true, 0)];
        let v = ListView::default();
        let names: Vec<&str> = v.arrange(&list).iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta", "A.txt", "b.txt"]);
        // sorted by size, descending: folders still first
        let v = ListView { sort: Some((SortCol::Size, false)), ..Default::default() };
        let names: Vec<&str> = v.arrange(&list).iter().map(|e| e.name.as_str()).collect();
        assert!(names[..2].contains(&"alpha") && names[..2].contains(&"zeta"));
        assert_eq!(names[2..], ["A.txt", "b.txt"]);
        let v = ListView { filter: "TXT".into(), ..Default::default() };
        assert_eq!(v.arrange(&list).len(), 2);
    }

    #[test]
    fn perms_to_octal_reads_ls_style() {
        assert_eq!(perms_to_octal("-rw-r--r--"), "644");
        assert_eq!(perms_to_octal("drwxr-x---"), "750");
        assert_eq!(perms_to_octal(""), "644");
    }
}

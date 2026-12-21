//! One tab = one server. It owns a browsing connection (a worker thread taking commands) and its
//! own transfer queue with its own transfer connections. Tabs share nothing but the optional
//! global cap and speed limit, so transfers in different tabs run at the same time.

use crate::i18n::{t, tf};
use crate::ftp::model::{ExistsAction, Settings, Site};
use crate::ftp::pool::{Budget, PaceKind, Permit};
use crate::ftp::remote::{self, Client, ConnectError, ConnectOpts, Entry, LogKind};
use eframe::egui;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Things every tab shares.
pub struct Globals {
    pub settings: RwLock<Settings>,
    pub trusted: Mutex<Vec<(String, String)>>,
    pub trusted_dirty: AtomicBool,
    pub active_transfers: AtomicU32,
    pub down: RateLimiter,
    pub up: RateLimiter,
    pub ctx: egui::Context,
    pub next_item: AtomicU64,
    /// Connection budget per server (user@host:port), shared by all tabs to it.
    pub budgets: Mutex<std::collections::HashMap<String, Arc<Budget>>>,
    /// "Target exists" answered for every queue of every tab: [download, upload].
    pub exists_all: Mutex<[Option<ExistsAction>; 2]>,
    /// What was learned per server (user@host:port); saved with the server list.
    pub learned: Mutex<std::collections::HashMap<String, crate::ftp::model::Learned>>,
    /// The access keys as they are now (by id), once the app has read them: a queued file of an
    /// agent is sent with today's rights, not with those of the moment it was asked for.
    pub agent_keys: Mutex<Option<std::collections::HashMap<u64, Arc<crate::agent::grant::AgentKey>>>>,
    /// Favourite folders of the local list, the same in every tab; saved in ftp.json.
    pub favs: Mutex<crate::ftp::state::LocalFavs>,
    pub favs_dirty: AtomicBool,
}

impl Globals {
    /// The keys just read from the list (see `agent_keys`).
    pub fn set_agent_keys(&self, keys: &[crate::agent::grant::AgentKey]) {
        *lock(&self.agent_keys) = Some(keys.iter().map(|k| (k.id, Arc::new(k.clone()))).collect());
    }

    /// The key a queued file may be sent with now, or why not.
    pub fn agent_key_now(&self, asked_with: &Arc<crate::agent::grant::AgentKey>) -> Result<Arc<crate::agent::grant::AgentKey>, String> {
        match lock(&self.agent_keys).as_ref() {
            // not read yet (the vault is locked): the key the request was checked with stands
            None => Ok(asked_with.clone()),
            Some(now) => match now.get(&asked_with.id) {
                Some(k) if k.enabled => Ok(k.clone()),
                _ => Err(crate::agent::grant::Denied::BadKey.message()),
            },
        }
    }

    /// Shared state of all file tabs, starting from what was saved in ftp.json.
    pub fn new(ctx: egui::Context, settings: Settings, state: &crate::ftp::state::FtpState) -> Arc<Globals> {
        Arc::new(Globals {
            settings: RwLock::new(settings),
            trusted: Mutex::new(state.trusted.clone()),
            trusted_dirty: AtomicBool::new(false),
            active_transfers: AtomicU32::new(0),
            down: RateLimiter::default(),
            up: RateLimiter::default(),
            ctx,
            next_item: AtomicU64::new(1),
            budgets: Mutex::new(Default::default()),
            learned: Mutex::new(state.learned.clone()),
            agent_keys: Mutex::new(None),
            exists_all: Mutex::new([None, None]),
            favs: Mutex::new(state.favs.clone()),
            favs_dirty: AtomicBool::new(false),
        })
    }
    /// The favourite folders as they are now.
    pub fn favs(&self) -> crate::ftp::state::LocalFavs {
        lock(&self.favs).clone()
    }
    /// Changes the favourite folders; they are saved with the next save of ftp.json.
    pub fn edit_favs(&self, f: impl FnOnce(&mut crate::ftp::state::LocalFavs)) {
        f(&mut lock(&self.favs));
        self.favs_dirty.store(true, Ordering::SeqCst);
    }
    /// What to save in ftp.json now.
    pub fn to_state(&self) -> crate::ftp::state::FtpState {
        self.collect_learned();
        crate::ftp::state::FtpState { learned: lock(&self.learned).clone(), trusted: lock(&self.trusted).clone(), favs: self.favs() }
    }
    /// The state to save when a host key / certificate was accepted or the pools learned
    /// something since the last call; None when nothing changed.
    pub fn changed_state(&self) -> Option<crate::ftp::state::FtpState> {
        let trusted = self.trusted_dirty.swap(false, Ordering::SeqCst);
        let learned = self.collect_learned();
        let favs = self.favs_dirty.swap(false, Ordering::SeqCst);
        (trusted || learned || favs).then(|| crate::ftp::state::FtpState { learned: lock(&self.learned).clone(), trusted: lock(&self.trusted).clone(), favs: self.favs() })
    }
    pub fn set_settings(&self, settings: Settings) {
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = settings;
    }
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn trusted(&self, key: &str) -> Option<String> {
        lock(&self.trusted).iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }
    /// Forgets an accepted certificate or host key (ftp.json).
    pub fn untrust(&self, key: &str) {
        lock(&self.trusted).retain(|(k, _)| k != key);
        self.trusted_dirty.store(true, Ordering::SeqCst);
    }
    pub fn trust(&self, key: &str, value: &str) {
        let mut t = lock(&self.trusted);
        if let Some(e) = t.iter_mut().find(|(k, _)| k == key) {
            e.1 = value.to_string();
        } else {
            t.push((key.to_string(), value.to_string()));
        }
        self.trusted_dirty.store(true, Ordering::SeqCst);
    }
    pub fn repaint(&self) {
        self.ctx.request_repaint();
    }
    /// The server's connection budget, with its limit brought up to date.
    pub fn budget_for(&self, site: &Site) -> Arc<Budget> {
        let st = self.settings();
        let mut cap = if site.max_connections > 0 { site.max_connections } else { st.max_connections_per_server };
        // SFTP pipelines its requests on one connection; a few working connections are plenty.
        // That is our choice, not a limit of the server: the open tabs do not count against it.
        let built_in = cap == 0 && site.protocol == crate::ftp::model::Protocol::Sftp;
        if built_in {
            cap = 3;
        }
        let key = site.pool_key();
        let b = lock(&self.budgets)
            .entry(key.clone())
            .or_insert_with(|| {
                let b = Budget::new(cap);
                // start where the last session to this server ended
                if let Some(l) = lock(&self.learned).get(&key) {
                    b.apply_learned(l);
                }
                b
            })
            .clone();
        b.set_cap(cap);
        b.browse_on_top(built_in);
        b.set_min_pace(st.delete_pause_ms as u64);
        b
    }

    /// Copies what the pools learned into `learned`; true if anything changed (to save).
    pub fn collect_learned(&self) -> bool {
        let budgets: Vec<(String, Arc<Budget>)> = lock(&self.budgets).iter().map(|(k, b)| (k.clone(), b.clone())).collect();
        let mut changed = false;
        for (k, b) in budgets {
            if b.take_dirty() {
                lock(&self.learned).insert(k, b.learned());
                changed = true;
            }
        }
        changed
    }


}

/// Keeps the whole program under a bytes-per-second limit (0 = no limit).
#[derive(Default)]
pub struct RateLimiter {
    /// When the bytes let through so far are paid for at the limit.
    paid_at: Mutex<Option<Instant>>,
}

/// The longest one call waits. A transfer checks for its stop between calls, so this is also how
/// long a stop can take; a block of 64 KiB needs longer than this only below 8 KiB/s.
const MAX_WAIT: Duration = Duration::from_secs(8);

/// Books `bytes` at `limit_kib` KiB/s and says how long the caller has to wait for them.
/// Time nothing was sent in is not saved up.
fn reserve(paid_at: &mut Option<Instant>, now: Instant, bytes: u64, limit_kib: u32) -> Duration {
    let cost = Duration::from_secs_f64(bytes as f64 / (limit_kib.max(1) as f64 * 1024.0));
    let from = paid_at.map_or(now, |p| p.max(now));
    let until = (from + cost).min(now + MAX_WAIT);
    *paid_at = Some(until);
    until.duration_since(now)
}

impl RateLimiter {
    pub fn take(&self, bytes: u64, limit_kib: u32) {
        if limit_kib == 0 {
            return;
        }
        let wait = reserve(&mut lock(&self.paid_at), Instant::now(), bytes, limit_kib);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Download,
    Upload,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemState {
    Queued,
    Active,
    /// Waiting for the person to choose what to do with an existing file.
    Asking,
    Done,
    Skipped,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct QueueItem {
    pub id: u64,
    pub dir: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
    pub transferred: u64,
    pub state: ItemState,
    pub attempts: u32,
    pub status: String,
    pub started: Option<Instant>,
    pub start_bytes: u64,
    pub speed: f64,
    /// When data last moved (to tell how long the server has been silent).
    pub last_progress: Option<Instant>,
    /// Put back after the server dropped/refused the connection: not before this time.
    pub not_before: Option<Instant>,
    /// Tries put back that way (they are no failure; after many it gives up).
    pub retries: u32,
    pub finished: Option<chrono::DateTime<chrono::Local>>,
    /// Only create the (empty) folder.
    pub make_dir: bool,
    /// Open the file once downloaded (view/edit with the desktop program).
    pub open_after: bool,
    /// Open the file in the built-in editor once downloaded.
    pub edit_after: bool,
    /// Jumps the queue and gets its own connection at once (files opened in the editor).
    pub priority: bool,
    /// Replace an existing target without asking (saving from the editor).
    pub force_overwrite: bool,
    /// An earlier try wrote part of the target before the connection went: that part is ours
    /// and is replaced on the next try without a question.
    pub partial: bool,
    pub cancel: Arc<AtomicBool>,
    /// The job (task card) it belongs to; 0 = none (priority items).
    pub job: u64,
    /// Sent for an access key (visible mode): checked against the key when the file is opened, an existing
    /// target is skipped (or replaced with `force_overwrite`), the person is never asked.
    pub agent: Option<Arc<crate::agent::grant::AgentKey>>,
    /// The start folder the access key was granted on this server: the file must really lie in it.
    pub agent_start: String,
}

impl QueueItem {
    pub fn new(id: u64, dir: Direction, local: PathBuf, remote: String, size: u64) -> Self {
        QueueItem {
            id,
            dir,
            local,
            remote,
            size,
            transferred: 0,
            state: ItemState::Queued,
            attempts: 0,
            status: String::new(),
            started: None,
            start_bytes: 0,
            speed: 0.0,
            last_progress: None,
            not_before: None,
            retries: 0,
            finished: None,
            make_dir: false,
            open_after: false,
            edit_after: false,
            priority: false,
            force_overwrite: false,
            partial: false,
            cancel: Arc::new(AtomicBool::new(false)),
            job: 0,
            agent: None,
            agent_start: String::new(),
        }
    }

    /// The target is replaced without asking: the person said so, or what is there is the
    /// rest of our own earlier try.
    pub fn replaces(&self) -> bool {
        self.force_overwrite || self.partial
    }

    /// Back to waiting, as if never tried (Retry in the queue).
    pub fn reset(&mut self) {
        self.state = ItemState::Queued;
        self.transferred = 0;
        self.attempts = 0;
        self.retries = 0;
        self.not_before = None;
        self.partial = false;
        self.status.clear();
        self.speed = 0.0;
        self.job = 0;
        self.cancel = Arc::new(AtomicBool::new(false));
    }
}

pub enum Question {
    HostKey { key: String, fingerprint: String, reply: Sender<(bool, bool)> },
    Cert { key: String, message: String, reply: Sender<(bool, bool)> },
    Exists { item: QueueItem, target_size: u64, target_time: Option<i64>, source_time: Option<i64>, reply: Sender<(ExistsAction, bool)> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConnState {
    Disconnected,
    Connecting,
    Connected,
    Busy(String),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub time: String,
    pub kind: LogKind,
    pub text: String,
}

/// What a job does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JobKind {
    Upload,
    Download,
    Delete,
}

/// One job the person started (an upload, a download, a deletion). Jobs of a tab run one after
/// another in their order: the top one gets the connections, the ones below wait (a deletion
/// below pauses where it is). The person can move them.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub kind: JobKind,
    pub title: String,
    pub files_total: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub bytes_done: u64,
    pub failed: u64,
    /// Folders are still being read for it (downloads).
    pub scanning: bool,
    /// When it first got to the top.
    pub started: Option<Instant>,
}

/// Moving a job in the order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JobMove {
    Top,
    Up,
    Down,
}

/// A short name for a set of items: the one name, or how many and the first names.
fn job_title(kind: JobKind, items: &[QueueItem]) -> String {
    let verb = match kind {
        JobKind::Upload => t("ftp.sess.job_upload"),
        JobKind::Download => t("ftp.sess.job_download"),
        JobKind::Delete => t("ftp.sess.job_delete"),
    };
    let paths: Vec<String> = items
        .iter()
        .map(|i| match kind {
            JobKind::Upload => i.local.to_string_lossy().replace('\\', "/"),
            _ => i.remote.clone(),
        })
        .collect();
    // the shared folder, then the distinct names right below it
    let mut common: Vec<&str> = paths.first().map(|p| p.split('/').collect::<Vec<_>>()).unwrap_or_default();
    common.pop();
    for p in &paths {
        let parts: Vec<&str> = p.split('/').collect();
        let n = common.iter().zip(parts.iter()).take_while(|(a, b)| a == b).count();
        common.truncate(n.min(parts.len().saturating_sub(1)));
    }
    let mut tops: Vec<String> = vec![];
    for p in &paths {
        let parts: Vec<&str> = p.split('/').collect();
        if let Some(t) = parts.get(common.len()) {
            if !tops.iter().any(|x| x == t) {
                tops.push(t.to_string());
            }
        }
    }
    match tops.len() {
        0 => verb.to_string(),
        1 => format!("{verb}: {}", tops[0]),
        n => tf("ftp.sess.title_many", &[("verb", &verb), ("n", &n), ("names", &tops.iter().take(2).cloned().collect::<Vec<_>>().join(", ")), ("more", &if n > 2 { ", …" } else { "" })]),
    }
}

#[derive(Default)]
pub struct Shared {
    /// The server's name (for the diagnosis file).
    pub name: String,
    pub log: VecDeque<LogLine>,
    pub state: Option<ConnState>,
    pub remote_dir: String,
    pub remote_entries: Option<Vec<Entry>>,
    pub remote_error: Option<String>,
    pub queue: Vec<QueueItem>,
    pub failed: Vec<QueueItem>,
    pub done: Vec<QueueItem>,
    pub questions: VecDeque<Question>,
    pub workers: u32,
    /// The extra connection for priority items.
    pub prio_workers: u32,
    pub paused: bool,
    pub exists_all: [Option<ExistsAction>; 2],
    /// Trusted only for this tab's lifetime ("trust once").
    pub session_trust: Vec<(String, String)>,
    /// Folders whose content changed by a transfer (remote) – the tab refreshes if shown.
    pub remote_changed: Vec<String>,
    pub local_changed: Vec<PathBuf>,
    pub to_open: Vec<(PathBuf, String)>,
    /// Downloaded files to show in the built-in editor (local copy, remote path).
    pub to_edit: Vec<(PathBuf, String)>,
    /// Files sent or fetched so far, without those fetched only to be opened (for the sound at the end).
    pub finished_ok: u64,
    /// Bumped each time the remote listing changes.
    pub remote_version: u64,
    /// A longer job of the browsing connection (deleting folders, reading folders for a
    /// download) with its running counts, shown above the server list.
    pub task: Option<Task>,
    /// The person pressed "stop" on the task.
    pub task_cancel: bool,
    /// Reading folders for a download (its own display, next to a deletion).
    pub scan: Option<Task>,
    pub scan_cancel: bool,
    /// The running deletion (work queue for any number of connections).
    pub del: DelJob,
    pub deleting: bool,
    /// Remote paths a finished deletion removed (the tab leaves them if it shows one).
    pub deleted: Vec<String>,
    /// What the running deletion was asked to remove, and the folders a running download scan
    /// reads: entries there are not moved meanwhile.
    pub del_roots: Vec<String>,
    pub scan_roots: Vec<String>,
    /// Sub-folders per server folder, for the folder tree.
    pub tree: crate::ftp::tree::TreeCache,
    /// The jobs in their order (top = running).
    pub jobs: Vec<Job>,
    pub next_job: u64,
    /// Jobs strictly one after another; otherwise a deletion runs next to the transfers, and
    /// the transfers take files in job order.
    pub one_by_one: bool,
    /// The server refused the login (the tab asks for the password).
    pub auth_failed: bool,
    /// An SFTP host key differed from the recorded one: the connection was refused.
    pub hostkey_refused: Option<HostKeyRefusal>,
    /// Why the transfer connections gave up for good (the queue is paused until the person resumes it).
    pub gave_up: Option<String>,
    /// Finished items of access keys (by item id), collected by the app for its answer.
    pub agent_done: Vec<(u64, crate::agent::uimode::Outcome)>,
}

/// A refused SFTP host key, for the explanation in the file tab.
#[derive(Clone, Debug, PartialEq)]
pub struct HostKeyRefusal {
    pub key: String,
    pub fingerprint: String,
    /// The key recorded before (a fingerprint from ftp.json, or "~/.ssh/known_hosts").
    pub old: String,
    /// The recorded key is an entry of ftp.json (which the person may remove).
    pub in_ftp_json: bool,
}

impl Shared {
    /// Server paths that a transfer, deletion or download scan is working on now.
    pub fn busy_remote_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self.queue.iter().map(|i| i.remote.clone()).collect();
        if self.deleting {
            out.extend(self.del_roots.iter().cloned());
        }
        if self.scan.as_ref().is_some_and(|t| t.finished.is_none()) {
            out.extend(self.scan_roots.iter().cloned());
        }
        out
    }
    pub fn log(&mut self, kind: LogKind, text: impl Into<String>) {
        let text: String = text.into();
        let label = match kind {
            LogKind::Status => t("ftp.log.status"),
            LogKind::Command => t("ftp.log.command"),
            LogKind::Reply => t("ftp.log.reply"),
            LogKind::Error => t("ftp.log.error"),
        };
        crate::ftp::diag::write_line(&self.name, &format!("{label} {text}"));
        self.log.push_back(LogLine { time: chrono::Local::now().format("%H:%M:%S%.3f").to_string(), kind, text });
        while self.log.len() > 4000 {
            self.log.pop_front();
        }
    }
    pub fn state(&self) -> ConnState {
        self.state.clone().unwrap_or(ConnState::Disconnected)
    }
    pub fn active_count(&self, dir: Option<Direction>) -> usize {
        self.queue
            .iter()
            .filter(|i| matches!(i.state, ItemState::Active | ItemState::Asking) && dir.is_none_or(|d| d == i.dir))
            .count()
    }
    /// Waiting items that may start now: of the top job (or priority ones), not waiting out a
    /// backoff.
    #[cfg(test)]
    pub fn queued_count(&self) -> usize {
        self.queue.iter().filter(|i| i.state == ItemState::Queued).count()
    }
    pub fn ready_count(&self) -> usize {
        let now = Instant::now();
        self.queue.iter().filter(|i| i.state == ItemState::Queued && i.not_before.is_none_or(|t| t <= now) && self.job_ready(i)).count()
    }

    /// The item may run now: it jumps the queue, or its job is the top one (one by one), or
    /// any transfer may (side by side).
    pub fn job_ready(&self, i: &QueueItem) -> bool {
        if i.priority {
            return true;
        }
        if self.one_by_one {
            self.jobs.first().is_some_and(|j| j.id == i.job)
        } else {
            true
        }
    }

    /// The deletion may work now: always side by side, only on top one by one.
    pub fn delete_may_run(&self) -> bool {
        !self.one_by_one || self.jobs.first().is_some_and(|j| j.id == self.del.job)
    }

    /// Where a job stands in the order (unknown ones last).
    fn job_rank(&self, job: u64) -> usize {
        self.jobs.iter().position(|j| j.id == job).unwrap_or(usize::MAX)
    }

    pub fn new_job(&mut self, kind: JobKind, title: String) -> u64 {
        self.next_job += 1;
        let id = self.next_job;
        self.jobs.push(Job { id, kind, title, files_total: 0, bytes_total: 0, files_done: 0, bytes_done: 0, failed: 0, scanning: false, started: None });
        id
    }

    pub fn job_mut(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    /// Puts items into the queue as part of `job` (counted in its totals).
    pub fn add_to_job(&mut self, job: u64, items: &mut Vec<QueueItem>) {
        let n = items.len() as u64;
        let bytes: u64 = items.iter().map(|i| i.size).sum();
        for it in items.iter_mut() {
            it.job = job;
        }
        if let Some(j) = self.job_mut(job) {
            j.files_total += n;
            j.bytes_total += bytes;
        }
        self.queue.append(items);
    }

    /// Moves a job up, down or to the top. The one now on top gets the connections.
    pub fn move_job(&mut self, id: u64, how: JobMove) {
        let Some(pos) = self.jobs.iter().position(|j| j.id == id) else { return };
        let to = match how {
            JobMove::Top => 0,
            JobMove::Up => pos.saturating_sub(1),
            JobMove::Down => (pos + 1).min(self.jobs.len() - 1),
        };
        if to == pos {
            return;
        }
        let j = self.jobs.remove(pos);
        let title = j.title.clone();
        self.jobs.insert(to, j);
        let top = self.jobs[0].title.clone();
        self.log(LogKind::Status, tf("ftp.sess.reordered", &[("title", &title), ("pos", &(to + 1)), ("top", &top)]));
    }

    /// Stops a job: its waiting files leave the queue, running ones are aborted, a deletion stops.
    pub fn cancel_job(&mut self, id: u64) {
        let Some(j) = self.jobs.iter().find(|j| j.id == id).cloned() else { return };
        if j.kind == JobKind::Delete {
            self.task_cancel = true;
        } else {
            for it in self.queue.iter().filter(|i| i.job == id) {
                it.cancel.store(true, Ordering::SeqCst);
            }
            self.queue.retain(|i| i.job != id || i.state != ItemState::Queued);
            if j.scanning {
                self.scan_cancel = true;
            }
        }
        self.log(LogKind::Status, tf("ftp.sess.job_cancelled", &[("title", &j.title)]));
    }

    /// Housekeeping of the job list: finished jobs go, items without a job (tried again from
    /// the failed list) get one, the top job notes when it started.
    pub fn prune_jobs(&mut self) {
        let ids: HashSet<u64> = self.jobs.iter().map(|j| j.id).collect();
        let orphans: Vec<(usize, Direction)> = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, i)| !i.priority && !ids.contains(&i.job))
            .map(|(k, i)| (k, i.dir))
            .collect();
        if !orphans.is_empty() {
            for dir in [Direction::Upload, Direction::Download] {
                let idx: Vec<usize> = orphans.iter().filter(|(_, d)| *d == dir).map(|(k, _)| *k).collect();
                if idx.is_empty() {
                    continue;
                }
                let kind = if dir == Direction::Upload { JobKind::Upload } else { JobKind::Download };
                let items: Vec<QueueItem> = idx.iter().map(|k| self.queue[*k].clone()).collect();
                let title = tf("ftp.sess.retry_title", &[("title", &job_title(kind, &items))]);
                let job = self.new_job(kind, title);
                let bytes: u64 = items.iter().map(|i| i.size).sum();
                for k in &idx {
                    self.queue[*k].job = job;
                }
                if let Some(j) = self.job_mut(job) {
                    j.files_total = idx.len() as u64;
                    j.bytes_total = bytes;
                }
            }
        }
        let del_job = if self.del.active { self.del.job } else { 0 };
        let queue = &self.queue;
        self.jobs.retain(|j| match j.kind {
            JobKind::Delete => j.id == del_job,
            _ => j.scanning || queue.iter().any(|i| i.job == j.id),
        });
        if let Some(j) = self.jobs.first_mut() {
            if j.started.is_none() {
                j.started = Some(Instant::now());
            }
        }
    }

    pub fn queue_bytes_left(&self) -> u64 {
        self.queue.iter().map(|i| i.size.saturating_sub(i.transferred)).sum()
    }
    pub fn speed(&self) -> f64 {
        self.queue.iter().filter(|i| i.state == ItemState::Active).map(|i| i.speed).sum()
    }
}

#[derive(Clone, Debug)]
pub struct Task {
    pub title: String,
    pub dirs_scanned: u64,
    pub files: u64,
    pub dirs_removed: u64,
    pub bytes: u64,
    pub current: String,
    pub started: Instant,
    /// Extra line for the display, e.g. the current pace.
    pub note: String,
    /// Set when the task ended: the summary and when.
    pub finished: Option<(String, Instant, bool)>,
}

impl Task {
    fn new(title: &str) -> Task {
        Task {
            title: title.into(),
            dirs_scanned: 0,
            files: 0,
            dirs_removed: 0,
            bytes: 0,
            current: String::new(),
            started: Instant::now(),
            note: String::new(),
            finished: None,
        }
    }
}

/// Updates the running task (and repaints at most every 80 ms).
fn task_update(shared: &Arc<Mutex<Shared>>, globals: &Globals, last: &mut Instant, f: impl FnOnce(&mut Task)) -> bool {
    let mut s = lock(shared);
    let cancel = s.task_cancel;
    if let Some(t) = s.task.as_mut() {
        f(t);
    }
    drop(s);
    if last.elapsed() > Duration::from_millis(80) {
        *last = Instant::now();
        globals.repaint();
    }
    !cancel
}

fn scan_update(shared: &Arc<Mutex<Shared>>, globals: &Globals, last: &mut Instant, f: impl FnOnce(&mut Task)) -> bool {
    let mut s = lock(shared);
    let cancel = s.scan_cancel;
    if let Some(t) = s.scan.as_mut() {
        f(t);
    }
    drop(s);
    if last.elapsed() > Duration::from_millis(80) {
        *last = Instant::now();
        globals.repaint();
    }
    !cancel
}

fn scan_finish(shared: &Arc<Mutex<Shared>>, globals: &Globals, ok: bool, summary: String) {
    let mut s = lock(shared);
    s.scan_cancel = false;
    s.scan_roots.clear();
    if let Some(t) = s.scan.as_mut() {
        t.finished = Some((summary.clone(), Instant::now(), ok));
        t.current.clear();
    }
    s.log(if ok { LogKind::Status } else { LogKind::Error }, summary);
    drop(s);
    globals.repaint();
}

fn task_finish(shared: &Arc<Mutex<Shared>>, globals: &Globals, ok: bool, summary: String) {
    let mut s = lock(shared);
    s.task_cancel = false;
    if let Some(t) = s.task.as_mut() {
        t.finished = Some((summary.clone(), Instant::now(), ok));
        t.current.clear();
    }
    s.log(if ok { LogKind::Status } else { LogKind::Error }, summary);
    drop(s);
    globals.repaint();
}

/// Errors after which reconnecting and carrying on makes sense (connection lost, timeouts,
/// "try again later" replies), as opposed to "not allowed" for one file.
fn is_transient(e: &str) -> bool {
    let l = e.to_lowercase();
    is_conn_error(e)
        || ["421", "425", "426", "450"].iter().any(|c| l.starts_with(c) || l.contains(&format!(": {c}")))
        || l.contains("timed out")
        || l.contains("eof")
        || l.contains("closed")
}

/// One piece of a deletion. Folders are split into their sub-folders, so several connections
/// can work on one big deletion at the same time.
#[derive(Clone, Debug)]
pub enum Unit {
    /// List the folder, delete its files, queue its sub-folders (or remove it when it has none).
    Dir { id: u64, path: String, parent: Option<u64> },
    /// All sub-folders are gone: remove the folder itself (`tries` so far).
    Rmdir { path: String, parent: Option<u64>, tries: u32 },
    /// A single file picked directly.
    File { path: String },
}

/// A running deletion of a tab: its work queue and what came of it.
#[derive(Default)]
pub struct DelJob {
    pub active: bool,
    pub units: VecDeque<Unit>,
    /// Folders waiting for their sub-folders: id -> (left, path, parent).
    pub waiting: std::collections::HashMap<u64, (usize, String, Option<u64>)>,
    pub next_id: u64,
    /// Connections working on it now, and how many it may use at the moment.
    pub workers: u32,
    pub par_limit: u32,
    pub roots_done: Vec<String>,
    pub skipped: Vec<String>,
    /// Drops in a row without progress in between, and the progress when it last dropped.
    pub fails: u32,
    pub progress_at_fail: u64,
    pub reconnects: u32,
    pub fatal: Option<String>,
    pub most_workers: u32,
    /// Slow start: connections it uses now. Starts at 1 and grows by one every few seconds
    /// while the server stays calm, up to `par_limit`; halves when the server drops one.
    pub ramp: u32,
    pub ramp_at: Option<Instant>,
    /// Since when it has been dropping without getting anywhere.
    pub stuck_since: Option<Instant>,
    /// Its job in the tab's job list.
    pub job: u64,
}

/// Queues entries for deletion. Connections for it come from the server's connection budget
/// (see `Tab::schedule`), next to browsing and transfers.
fn queue_delete(shared: &Arc<Mutex<Shared>>, par_limit: u32, items: Vec<(String, bool)>) {
    let mut s = lock(shared);
    let n = items.len();
    if !s.del.active {
        let names: Vec<String> = items.iter().map(|(p, _)| remote::file_name(p)).collect();
        let title = match names.len() {
            1 => format!("{}: {}", t("ftp.sess.job_delete"), names[0]),
            k => tf("ftp.sess.title_many", &[("verb", &t("ftp.sess.job_delete")), ("n", &k), ("names", &names.iter().take(2).cloned().collect::<Vec<_>>().join(", ")), ("more", &if k > 2 { ", …" } else { "" })]),
        };
        let job = s.new_job(JobKind::Delete, title);
        s.del = DelJob {
            active: true,
            par_limit: par_limit.max(1),
            ramp: 1,
            ramp_at: Some(Instant::now()),
            job,
            ..Default::default()
        };
        s.task = Some(Task::new(t("ftp.sess.job_delete")));
        s.task_cancel = false;
        s.deleting = true;
    } else {
        s.log(LogKind::Status, t("ftp.sess.delete_more"));
    }
    s.del_roots.extend(items.iter().map(|(p, _)| p.clone()));
    let job = s.del.job;
    if let Some(j) = s.job_mut(job) {
        j.files_total += n as u64;
    }
    for (path, is_dir) in items {
        if is_dir {
            s.del.next_id += 1;
            let id = s.del.next_id;
            s.del.units.push_back(Unit::Dir { id, path, parent: None });
        } else {
            s.del.units.push_back(Unit::File { path });
        }
    }
    s.log(LogKind::Status, tf("ftp.sess.deleting_n", &[("n", &n)]));
}

/// A folder (or file) is done: tell its parent, which is removed once all its sub-folders are.
fn unit_done(shared: &Arc<Mutex<Shared>>, parent: Option<u64>, path: &str, removed: bool) {
    let mut s = lock(shared);
    match parent {
        None => {
            if removed {
                s.del.roots_done.push(path.to_string());
            }
        }
        Some(p) => {
            let ready = match s.del.waiting.get_mut(&p) {
                Some(w) => {
                    w.0 = w.0.saturating_sub(1);
                    w.0 == 0
                }
                None => false,
            };
            if ready {
                if let Some((_, pp, gp)) = s.del.waiting.remove(&p) {
                    s.del.units.push_front(Unit::Rmdir { path: pp, parent: gp, tries: 0 });
                }
            }
        }
    }
}

/// `what`: the text key, `sess.folder_not_deleted` or `sess.file_not_deleted`.
fn skip(shared: &Arc<Mutex<Shared>>, what: &'static str, path: &str, e: &str) {
    let mut s = lock(shared);
    s.log(LogKind::Error, tf(what, &[("path", &path), ("err", &e)]));
    s.del.skipped.push(path.to_string());
}

/// Removes an emptied folder. Ok(None) = refused for now, try again later; Err only for a lost
/// connection.
fn remove_folder(c: &mut Client, path: &str, shared: &Arc<Mutex<Shared>>, globals: &Globals, budget: &Budget, last: &mut Instant, tries: u32) -> Result<Option<bool>, String> {
    if let Client::Ftp(..) = c {
        // never remove the folder the connection is standing in
        budget.pace_wait(PaceKind::Delete);
        let _ = c.is_dir(&remote::parent(path));
    }
    budget.pace_wait(PaceKind::Delete);
    match c.remove_dir(path) {
        Ok(()) => {
            budget.pace_ok(PaceKind::Delete);
            task_update(shared, globals, last, |t| t.dirs_removed += 1);
            Ok(Some(true))
        }
        Err(e) if is_gone(&e) => Ok(Some(true)),
        Err(e) if is_transient(&e) => Err(e),
        // servers sometimes still hold a folder for a moment (another connection was just in it)
        Err(_) if tries < 5 => Ok(None),
        Err(e) => {
            skip(shared, "ftp.sess.folder_not_deleted", path, &e);
            Ok(Some(false))
        }
    }
}

/// Works off one unit. Err(..) = the connection was lost (the unit goes back to the queue);
/// Err(remote::CANCELLED) = the person stopped it.
fn run_unit(c: &mut Client, unit: &Unit, shared: &Arc<Mutex<Shared>>, globals: &Globals, budget: &Budget, last: &mut Instant) -> Result<(), String> {
    match unit {
        Unit::File { path } => {
            if !task_update(shared, globals, last, |t| t.current = path.clone()) {
                return Err(crate::ftp::remote::CANCELLED.into());
            }
            budget.pace_wait(PaceKind::Delete);
            match c.delete_file(path) {
                Ok(()) => {
                    budget.pace_ok(PaceKind::Delete);
                    task_update(shared, globals, last, |t| t.files += 1);
                    unit_done(shared, None, path, true);
                }
                Err(e) if is_gone(&e) => unit_done(shared, None, path, true),
                Err(e) if is_transient(&e) => return Err(e),
                Err(e) => skip(shared, "ftp.sess.file_not_deleted", path, &e),
            }
            Ok(())
        }
        Unit::Rmdir { path, parent, tries } => {
            if !task_update(shared, globals, last, |t| t.current = path.clone()) {
                return Err(crate::ftp::remote::CANCELLED.into());
            }
            if *tries > 0 {
                // a little longer each time: 0.4, 0.8, 1.2 … s
                std::thread::sleep(Duration::from_millis(400 * u64::from(*tries)));
            }
            match remove_folder(c, path, shared, globals, budget, last, *tries)? {
                Some(removed) => unit_done(shared, *parent, path, removed),
                None => lock(shared).del.units.push_back(Unit::Rmdir { path: path.clone(), parent: *parent, tries: tries + 1 }),
            }
            Ok(())
        }
        Unit::Dir { id, path, parent } => {
            if !task_update(shared, globals, last, |t| t.current = path.clone()) {
                return Err(crate::ftp::remote::CANCELLED.into());
            }
            budget.pace_wait(PaceKind::Delete);
            let entries = match c.list(path) {
                Ok(v) => {
                    budget.pace_ok(PaceKind::Delete);
                    v
                }
                // the folder is gone already: done
                Err(e) if is_gone(&e) => {
                    unit_done(shared, *parent, path, true);
                    return Ok(());
                }
                Err(e) if is_transient(&e) => return Err(e),
                Err(e) => {
                    skip(shared, "ftp.sess.folder_not_deleted", path, &e);
                    unit_done(shared, *parent, path, false);
                    return Ok(());
                }
            };
            task_update(shared, globals, last, |t| t.dirs_scanned += 1);
            let mut subdirs = vec![];
            for e in entries {
                let p = remote::join(path, &e.name);
                if e.is_dir && !e.is_link {
                    subdirs.push(p);
                    continue;
                }
                if !task_update(shared, globals, last, |t| t.current = p.clone()) {
                    return Err(crate::ftp::remote::CANCELLED.into());
                }
                budget.pace_wait(PaceKind::Delete);
                match c.delete_file(&p) {
                    Ok(()) => {
                        budget.pace_ok(PaceKind::Delete);
                        task_update(shared, globals, last, |t| {
                            t.files += 1;
                            t.bytes += e.size;
                        });
                    }
                        // already gone (an interrupted earlier try): fine
                    Err(err) if is_gone(&err) => {}
                    // the folder is listed again after the reconnect; deleted files are gone
                    Err(err) if is_transient(&err) => return Err(err),
                    Err(err) => skip(shared, "ftp.sess.file_not_deleted", &p, &err),
                }
            }
            if subdirs.is_empty() {
                match remove_folder(c, path, shared, globals, budget, last, 0)? {
                    Some(removed) => unit_done(shared, *parent, path, removed),
                    None => lock(shared).del.units.push_back(Unit::Rmdir { path: path.clone(), parent: *parent, tries: 1 }),
                }
            } else {
                let mut s = lock(shared);
                s.del.waiting.insert(*id, (subdirs.len(), path.clone(), *parent));
                // depth first: the newest folders go to the front
                for sd in subdirs.into_iter().rev() {
                    s.del.next_id += 1;
                    let cid = s.del.next_id;
                    s.del.units.push_front(Unit::Dir { id: cid, path: sd, parent: Some(*id) });
                }
            }
            Ok(())
        }
    }
}

/// Give up a deletion only after this long without any progress.
const DELETE_GIVE_UP: Duration = Duration::from_secs(600);

/// The server dropped a deleting connection: slow down, use fewer connections, maybe pause all
/// connections to it, and tell how long to wait before reconnecting (None = give up).
fn delete_dropped(shared: &Arc<Mutex<Shared>>, globals: &Globals, budget: &Budget, e: &str) -> Option<Duration> {
    let settings = globals.settings();
    // note_drop lowers the limit and raises the pause (and says so in the log)
    let limit = budget.note_drop();
    let mut s = lock(shared);
    let progress = s.task.as_ref().map(|t| t.files + t.dirs_removed).unwrap_or(0);
    if progress != s.del.progress_at_fail {
        // it got further since the last drop: this is not a dead end
        s.del.fails = 0;
        s.del.stuck_since = None;
    }
    s.del.progress_at_fail = progress;
    s.del.fails += 1;
    s.del.reconnects += 1;
    let stuck = *s.del.stuck_since.get_or_insert_with(Instant::now);
    let fails = s.del.fails;
    s.del.ramp = s.del.ramp.saturating_sub(1).max(1);
    // grow again only after a full minute without trouble
    s.del.ramp_at = Some(Instant::now() + Duration::from_secs(60));
    let par = s.del.ramp;
    let wait = crate::ftp::pool::backoff(fails);
    s.log(
        LogKind::Status,
        tf(
            "ftp.sess.delete_dropped",
            &[
                ("err", &e),
                ("secs", &format!("{:.0}", wait.as_secs_f64())),
                ("par", &par),
                ("limit", &limit),
                ("pace", &budget.pace_describe(PaceKind::Delete)),
            ],
        ),
    );
    if s.del.reconnects == 1 {
        if let Some(h) = crate::ftp::diag::hint_for(e, settings.timeout_secs) {
            s.log(LogKind::Status, tf("ftp.sess.cause", &[("hint", &h)]));
        }
    }
    if let Some(t) = s.task.as_mut() {
        t.note = tf("ftp.sess.delete_note_wait", &[("par", &par), ("pace", &budget.pace_describe(PaceKind::Delete)), ("secs", &format!("{:.0}", wait.as_secs_f64()))]);
    }
    if stuck.elapsed() > DELETE_GIVE_UP {
        s.del.fatal = Some(tf("ftp.sess.delete_no_progress", &[("min", &(DELETE_GIVE_UP.as_secs() / 60)), ("err", &e)]));
        return None;
    }
    Some(wait)
}

/// One connection working off a deletion's queue. Several may run for one tab.
fn delete_worker(site: Site, shared: Arc<Mutex<Shared>>, globals: Arc<Globals>, alive: Arc<AtomicBool>, budget: Arc<Budget>) {
    let mut conn: Option<(Client, Permit)> = None;
    let mut last = Instant::now();
    // while this runs, a drop slows the deletion down instead of the transfers
    budget.delete_started();
    let stop = || !alive.load(Ordering::SeqCst) || lock(&shared).task_cancel || lock(&shared).del.fatal.is_some();
    loop {
        if stop() {
            break;
        }
        // give the connection back when browsing needs it or deletion should use fewer
        {
            let s = lock(&shared);
            if conn.is_some() && (budget.should_yield() || s.del.workers > s.del.ramp.max(1)) {
                break;
            }
            // one by one, and another job was moved above the deletion: pause here, it goes on later
            if !s.delete_may_run() {
                break;
            }
        }
        let Some(unit) = lock(&shared).del.units.pop_front() else { break };
        if conn.is_none() {
            let (used, eff, _) = budget.usage_detail();
            if eff > 0 && used >= eff && budget.idle_count() == 0 {
                if let Some(t) = lock(&shared).task.as_mut() {
                    t.note = crate::i18n::t("ftp.sess.wait_free_conn_note").into();
                }
                globals.repaint();
            }
            match checkout(&site, &globals, &shared, &alive, &budget, false, &stop) {
                Ok(x) => conn = Some(x),
                Err(e) if e == crate::ftp::remote::CANCELLED => {
                    lock(&shared).del.units.push_front(unit);
                    break;
                }
                Err(e) => {
                    lock(&shared).del.units.push_front(unit);
                    match delete_dropped(&shared, &globals, &budget, &e) {
                        Some(w) if sleep_alive(w, &alive, None) => continue,
                        _ => break,
                    }
                }
            }
        }
        {
            let mut s = lock(&shared);
            let workers = s.del.workers;
            s.del.most_workers = s.del.most_workers.max(workers);
            let (ramp, max) = (s.del.ramp, s.del.par_limit);
            if let Some(t) = s.task.as_mut() {
                let grow = if ramp < max { crate::i18n::t("ftp.sess.ramp_grow") } else { "" };
                t.note = tf("ftp.sess.delete_note_workers", &[("workers", &workers), ("max", &max), ("grow", &grow), ("pace", &budget.pace_describe(PaceKind::Delete))]);
            }
        }
        let c = &mut conn.as_mut().unwrap().0;
        match run_unit(c, &unit, &shared, &globals, &budget, &mut last) {
            Ok(()) => {}
            Err(e) if e == crate::ftp::remote::CANCELLED => break,
            Err(e) => {
                lock(&shared).del.units.push_front(unit);
                conn = None;
                match delete_dropped(&shared, &globals, &budget, &e) {
                    Some(w) if sleep_alive(w, &alive, None) => {}
                    _ => break,
                }
            }
        }
    }
    // a parked connection must not stand inside a folder another one is about to remove
    if let Some((c, _)) = conn.as_mut() {
        if let Client::Ftp(..) = c {
            let _ = c.is_dir("/");
        }
    }
    checkin(&site, &budget, conn);
    budget.delete_ended();
    let finish = {
        let mut s = lock(&shared);
        s.del.workers = s.del.workers.saturating_sub(1);
        let stopped = s.task_cancel || s.del.fatal.is_some() || !alive.load(Ordering::SeqCst);
        s.del.active && s.del.workers == 0 && (s.del.units.is_empty() || stopped)
    };
    if finish {
        finish_delete(&shared, &globals);
    }
    globals.repaint();
}

fn finish_delete(shared: &Arc<Mutex<Shared>>, globals: &Globals) {
    let (summary, ok) = {
        let mut s = lock(shared);
        // only once (the last worker and the scheduler may both get here)
        if !s.del.active {
            return;
        }
        s.del.active = false;
        let (files, dirs) = s.task.as_ref().map(|t| (t.files, t.dirs_removed)).unwrap_or((0, 0));
        let stopped = s.task_cancel;
        let extra = match (s.del.skipped.len(), s.del.reconnects) {
            (0, 0) => String::new(),
            (0, r) => tf("ftp.sess.del_reconnected", &[("r", &r)]),
            (k, 0) => tf("ftp.sess.del_refused", &[("k", &k)]),
            (k, r) => tf("ftp.sess.del_refused_reconnected", &[("k", &k), ("r", &r)]),
        };
        let conns = if s.del.most_workers > 1 { tf("ftp.sess.del_with_conns", &[("n", &s.del.most_workers)]) } else { String::new() };
        if stopped {
            (tf("ftp.sess.del_cancelled", &[("files", &files), ("dirs", &dirs)]), false)
        } else if let Some(e) = &s.del.fatal {
            (tf("ftp.sess.del_gave_up", &[("files", &files), ("dirs", &dirs), ("err", e)]), false)
        } else {
            (tf("ftp.sess.del_done", &[("conns", &conns), ("files", &files), ("dirs", &dirs), ("extra", &extra)]), s.del.skipped.is_empty())
        }
    };
    task_finish(shared, globals, ok, summary);
    let mut s = lock(shared);
    let roots = std::mem::take(&mut s.del.roots_done);
    for r in &roots {
        s.remote_changed.push(remote::parent(r));
    }
    s.deleted.extend(roots);
    s.del.units.clear();
    s.del.waiting.clear();
    s.del.active = false;
    s.deleting = false;
    s.del_roots.clear();
}

pub enum Cmd {
    Connect,
    List(String),
    Mkdir(String),
    Rename(String, String),
    /// Only the sub-folders of a folder, for the tree: the open folder and its list stay.
    ListDirs(String),
    /// Entries (full paths) into a folder; one whose name is there already stays where it is.
    Move { from: Vec<String>, to_dir: String },
    Chmod(Vec<String>, u32),
    /// Remote entries (full path, is_dir, size) into a local folder.
    Download { items: Vec<(String, bool, u64)>, local_dir: PathBuf, open_after: bool },
    Disconnect,
}

pub struct Tab {
    pub id: u64,
    pub site: Site,
    pub shared: Arc<Mutex<Shared>>,
    pub tx: Sender<Cmd>,
    pub globals: Arc<Globals>,
    pub alive: Arc<AtomicBool>,
    pub budget: Arc<Budget>,
    /// Last speed change of the pool already shown in this tab's log.
    pub seen_events: AtomicU64,
}

impl Tab {
    pub fn open(id: u64, site: Site, globals: Arc<Globals>) -> Tab {
        let tab = Tab::open_idle(id, site, globals);
        tab.send(Cmd::Connect);
        tab
    }

    /// Like `open`, but it does not connect yet (waiting for a password, or a preview).
    pub fn open_idle(id: u64, site: Site, globals: Arc<Globals>) -> Tab {
        let shared = Arc::new(Mutex::new(Shared { name: site.display(), one_by_one: site.jobs_one_by_one, ..Default::default() }));
        crate::ftp::diag::add_secret(&site.password);
        let (tx, rx) = channel();
        let alive = Arc::new(AtomicBool::new(true));
        let budget = globals.budget_for(&site);
        {
            let shared = shared.clone();
            let globals = globals.clone();
            let site = site.clone();
            let alive = alive.clone();
            let budget = budget.clone();
            std::thread::Builder::new()
                .name(format!("browse-{id}"))
                .spawn(move || browse_worker(site, shared, globals, rx, alive, budget))
                .ok();
        }
        let seen = budget.events_since(u64::MAX).1;
        Tab { id, site, shared, tx, globals, alive, budget, seen_events: AtomicU64::new(seen) }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    /// Deletes remote entries with connections from the server's budget (browsing stays free).
    pub fn delete(&self, items: Vec<(String, bool)>) {
        // DELE/RMD need no data connection: one or two connections are enough (one when jobs run
        // one by one), the rest stays free for transfers
        let par = if lock(&self.shared).one_by_one { 1 } else { self.slots().min(2) };
        queue_delete(&self.shared, par, items);
        self.schedule();
    }

    pub fn add(&self, items: Vec<QueueItem>) {
        let mut s = lock(&self.shared);
        // everything added at once (one upload, one download) is one job
        let (prio, mut rest): (Vec<QueueItem>, Vec<QueueItem>) = items.into_iter().partition(|i| i.priority || i.job != 0);
        if !rest.is_empty() {
            let kind = if rest[0].dir == Direction::Upload { JobKind::Upload } else { JobKind::Download };
            let job = s.new_job(kind, job_title(kind, &rest));
            let n = rest.len();
            s.add_to_job(job, &mut rest);
            let title = s.jobs.last().map(|j| j.title.clone()).unwrap_or_default();
            let place = s.jobs.len();
            s.log(LogKind::Status, tf("ftp.sess.new_job", &[("place", &place), ("title", &title), ("n", &n)]));
        }
        for it in prio {
            if it.priority {
                // to the very top, behind other priority items
                let pos = s.queue.iter().take_while(|i| i.priority || i.state != ItemState::Queued).count();
                s.queue.insert(pos, it);
            } else {
                s.queue.push(it);
            }
        }
        drop(s);
        self.schedule();
    }

    pub fn new_item(&self, dir: Direction, local: PathBuf, remote: String, size: u64) -> QueueItem {
        QueueItem::new(self.globals.next_item.fetch_add(1, Ordering::SeqCst), dir, local, remote, size)
    }

    /// Simultaneous transfers allowed for this tab.
    pub fn slots(&self) -> u32 {
        let s = self.globals.settings();
        let n = if self.site.max_transfers > 0 { self.site.max_transfers } else { s.transfers_per_tab };
        n.clamp(1, 10)
    }

    /// Start delete and transfer connections while there is work. How many may actually be open
    /// at once is decided by the server's connection budget, which they all share.
    pub fn schedule(&self) {
        let _ = self.globals.budget_for(&self.site);
        self.budget.prune_idle();
        // speed changes of the pool go into this tab's log
        let (events, newest) = self.budget.events_since(self.seen_events.load(Ordering::Relaxed));
        if !events.is_empty() {
            self.seen_events.store(newest, Ordering::Relaxed);
            let mut s = lock(&self.shared);
            for e in events {
                s.log(LogKind::Status, tf("ftp.sess.speed_event", &[("event", &e)]));
            }
        }
        let mut spawn_del = 0;
        let mut finish_del = false;
        {
            let mut s = lock(&self.shared);
            s.prune_jobs();
            let del_on_top = s.delete_may_run();
            // a paused deletion stopped by the person: nobody works on it, so end it here
            if s.del.active && s.del.workers == 0 && (s.task_cancel || s.del.fatal.is_some()) {
                finish_del = true;
            }
            let paused_del = s.del.active && !del_on_top;
            if let Some(t) = s.task.as_mut() {
                if paused_del && t.finished.is_none() {
                    t.note = crate::i18n::t("ftp.sess.paused_note").into();
                }
            }
            if s.del.active && del_on_top && !s.task_cancel && s.del.fatal.is_none() {
                // slow start: one more connection every 8 s while the server stays calm
                if s.del.ramp < s.del.par_limit
                    && s.del.ramp_at.is_none_or(|t| t.elapsed() > Duration::from_secs(8))
                    && self.budget.calm_for() > Duration::from_secs(30)
                    && s.del.units.len() as u32 > s.del.workers
                {
                    s.del.ramp += 1;
                    s.del.ramp_at = Some(Instant::now());
                }
                let want = (s.del.units.len() as u32 + s.del.workers).min(s.del.ramp.max(1));
                if s.del.workers < want {
                    spawn_del = want - s.del.workers;
                    s.del.workers += spawn_del;
                }
            }
        }
        if finish_del {
            finish_delete(&self.shared, &self.globals);
            lock(&self.shared).prune_jobs();
        }
        for _ in 0..spawn_del {
            let (shared, globals, site, alive, budget) = (self.shared.clone(), self.globals.clone(), self.site.clone(), self.alive.clone(), self.budget.clone());
            let ok = std::thread::Builder::new()
                .name(format!("delete-{}", self.id))
                .spawn(move || delete_worker(site, shared, globals, alive, budget))
                .is_ok();
            if !ok {
                lock(&self.shared).del.workers -= 1;
            }
        }
        // a file opened in the editor does not wait behind the queue: it gets its own connection
        let spawn_prio = {
            let mut s = lock(&self.shared);
            let want = s.queue.iter().any(|i| i.priority && i.state == ItemState::Queued) && s.prio_workers == 0;
            if want {
                s.prio_workers += 1;
            }
            want
        };
        if spawn_prio {
            let (shared, globals, site, alive, budget) = (self.shared.clone(), self.globals.clone(), self.site.clone(), self.alive.clone(), self.budget.clone());
            let ok = std::thread::Builder::new()
                .name(format!("priority-{}", self.id))
                .spawn(move || transfer_worker(site, shared, globals, alive, budget, true))
                .is_ok();
            if !ok {
                lock(&self.shared).prio_workers -= 1;
            }
        }
        let slots = self.slots();
        let mut spawn = 0;
        {
            let mut s = lock(&self.shared);
            if s.paused {
                return;
            }
            let waiting = s.ready_count() as u32;
            let active = s.active_count(None) as u32;
            let want = (waiting + active).min(slots);
            if s.workers < want {
                spawn = want - s.workers;
                s.workers += spawn;
            }
        }
        for _ in 0..spawn {
            let shared = self.shared.clone();
            let globals = self.globals.clone();
            let site = self.site.clone();
            let alive = self.alive.clone();
            let budget = self.budget.clone();
            let tab = self.id;
            let ok = std::thread::Builder::new()
                .name(format!("transfer-{tab}"))
                .spawn(move || transfer_worker(site, shared, globals, alive, budget, false))
                .is_ok();
            if !ok {
                lock(&self.shared).workers -= 1;
            }
        }
    }

    pub fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        // parked connections of this server are closed (other tabs log in again when needed)
        self.budget.close_idle();
        let s = lock(&self.shared);
        for i in &s.queue {
            i.cancel.store(true, Ordering::SeqCst);
        }
        drop(s);
        self.send(Cmd::Disconnect);
    }
}

fn opts_for(site: &Site, globals: &Globals, shared: &Arc<Mutex<Shared>>) -> ConnectOpts {
    let s = globals.settings();
    let key_sftp = format!("sftp:{}:{}", site.host.trim(), site.effective_port());
    let key_cert = format!("ftps:{}:{}", site.host.trim(), site.effective_port());
    let sh = lock(shared);
    let session = |k: &str| sh.session_trust.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
    ConnectOpts {
        timeout: Duration::from_secs(s.timeout_secs.max(1)),
        known_hostkey: session(&key_sftp).or_else(|| globals.trusted(&key_sftp)),
        cert_accepted: session(&key_cert).is_some() || globals.trusted(&key_cert).is_some(),
        password_override: None,
    }
}

/// Connects, asking the person about unknown keys / certificates, retrying as configured.
fn connect(site: &Site, globals: &Globals, shared: &Arc<Mutex<Shared>>, alive: &AtomicBool) -> Result<Client, String> {
    let settings = globals.settings();
    let mut attempt = 0;
    let budget = globals.budget_for(site);
    loop {
        let opts = opts_for(site, globals, shared);
        let me = std::thread::current().name().unwrap_or("").to_string();
        // one login at a time to this server; the next one starts after this one is done
        // each line logged when it happens (with its own time)
        let res = budget.with_login(|| Client::connect(site, &opts, &mut |k, t| lock(shared).log(k, t)));
        globals.repaint();
        let err = match res {
            Ok(c) => return Ok(c),
            Err(e) => e,
        };
        let ask = |q: Question, rx: Receiver<(bool, bool)>| -> Option<(bool, bool)> {
            lock(shared).questions.push_back(q);
            globals.repaint();
            loop {
                match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(v) => return Some(v),
                    Err(RecvTimeoutError::Timeout) => {
                        if !alive.load(Ordering::SeqCst) {
                            return None;
                        }
                    }
                    Err(_) => return None,
                }
            }
        };
        match err {
            ConnectError::HostKeyUnknown { key, fingerprint }
                if {
                    // a parallel connection may have been answered already
                    let o = opts_for(site, globals, shared);
                    o.known_hostkey.as_deref() == Some(fingerprint.as_str())
                } =>
            {
                let _ = key;
                continue;
            }
            ConnectError::HostKeyUnknown { key, fingerprint } => {
                let (tx, rx) = channel();
                match ask(Question::HostKey { key: key.clone(), fingerprint: fingerprint.clone(), reply: tx }, rx) {
                    Some((true, always)) => {
                        trust(shared, globals, &key, &fingerprint, always);
                        continue;
                    }
                    _ => return Err(t("ftp.sess.hostkey_rejected").into()),
                }
            }
            // A changed key is refused, never offered for acceptance (possible attack).
            ConnectError::HostKeyChanged { key, fingerprint, old } => {
                let in_ftp_json = globals.trusted(&key).as_deref() == Some(old.as_str());
                lock(shared).hostkey_refused = Some(HostKeyRefusal { key, fingerprint, old, in_ftp_json });
                globals.repaint();
                return Err(t("ftp.sess.hostkey_changed_rejected").into());
            }
            ConnectError::CertUntrusted { key, message } => {
                if opts.cert_accepted {
                    return Err(message);
                }
                let (tx, rx) = channel();
                match ask(Question::Cert { key: key.clone(), message, reply: tx }, rx) {
                    Some((true, always)) => {
                        trust(shared, globals, &key, "accepted", always);
                        continue;
                    }
                    _ => return Err(t("ftp.sess.cert_rejected").into()),
                }
            }
            ConnectError::Auth(m) => {
                let msg = tf("ftp.remote.auth_failed", &[("msg", &m)]);
                let mut s = lock(shared);
                s.log(LogKind::Error, msg.clone());
                s.auth_failed = true;
                drop(s);
                globals.repaint();
                return Err(msg);
            }
            ConnectError::KeyOnly(m) => {
                lock(shared).log(LogKind::Error, m.clone());
                globals.repaint();
                return Err(m);
            }
            ConnectError::Other(m) => {
                lock(shared).log(LogKind::Error, m.clone());
                // refused or broken while logging in: a signal to use fewer connections
                if is_transient(&m) || m.to_lowercase().contains("tls") || m.contains("421") {
                    let limit = budget.note_drop();
                    lock(shared).log(LogKind::Status, tf("ftp.sess.limit_lowered", &[("limit", &limit)]));
                }
                attempt += 1;
                // transfer and delete connections do not retry here: their task waits in the
                // queue (with backoff) and the pool tries again
                if !me.starts_with("browse") || attempt > settings.reconnect_count || !alive.load(Ordering::SeqCst) {
                    return Err(m);
                }
                lock(shared).log(
                    LogKind::Status,
                    tf("ftp.sess.retry_wait", &[("secs", &settings.reconnect_delay_secs), ("attempt", &attempt), ("max", &settings.reconnect_count)]),
                );
                globals.repaint();
                if !sleep_alive(Duration::from_secs(settings.reconnect_delay_secs), alive, None) {
                    return Err(m);
                }
            }
        }
    }
}

/// A logged-in connection from the server's pool: a parked one if available, otherwise a new
/// one within the limit (waiting for a free place; `browse` goes first).
fn checkout(
    site: &Site,
    globals: &Globals,
    shared: &Arc<Mutex<Shared>>,
    alive: &AtomicBool,
    budget: &Arc<Budget>,
    browse: bool,
    stop: &dyn Fn() -> bool,
) -> Result<(Client, Permit), String> {
    if let Some(x) = budget.take_idle(site.protocol.pool_kind(), browse) {
        return Ok(x);
    }
    let permit = match budget.try_acquire(browse) {
        Some(p) => p,
        None => budget.acquire(browse, stop).ok_or_else(|| crate::ftp::remote::CANCELLED.to_string())?,
    };
    // a connection may have been parked while waiting
    if let Some(x) = budget.take_idle(site.protocol.pool_kind(), browse) {
        return Ok(x);
    }
    let c = connect(site, globals, shared, alive)?;
    Ok((c, permit))
}

/// Gives a healthy connection back to the pool for the next job.
fn checkin(site: &Site, budget: &Budget, conn: Option<(Client, Permit)>) {
    if let Some((c, p)) = conn {
        budget.put_idle(c, p, site.protocol.pool_kind());
    }
}

/// A permanent problem (login refused, key or certificate not accepted): retrying is pointless.
fn is_permanent_connect_error(e: &str) -> bool {
    // the texts are composed above, in whatever language was set then
    crate::i18n::Lang::ALL.iter().any(|&l| {
        let auth = crate::i18n::t_in(l, "ftp.remote.auth_failed");
        e.starts_with(auth.split('{').next().unwrap_or(auth))
            || ["ftp.sess.hostkey_rejected", "ftp.sess.hostkey_changed_rejected", "ftp.sess.cert_rejected"].iter().any(|k| e.contains(crate::i18n::t_in(l, k)))
    })
}

/// "File/folder does not exist (any more)": for a delete that is a success (an earlier,
/// interrupted try already did it).
fn is_gone(e: &str) -> bool {
    let l = e.to_lowercase();
    l.contains("no such file") || l.contains("not found") || l.contains("does not exist") || l.contains("doesn't exist")
        || l.contains("nicht gefunden") || l.contains("existiert nicht") || l.contains("no such directory")
}

fn trust(shared: &Arc<Mutex<Shared>>, globals: &Globals, key: &str, value: &str, always: bool) {
    if always {
        globals.trust(key, value);
    }
    let mut s = lock(shared);
    s.session_trust.retain(|(k, _)| k != key);
    s.session_trust.push((key.to_string(), value.to_string()));
}

fn sleep_alive(d: Duration, alive: &AtomicBool, cancel: Option<&AtomicBool>) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if !alive.load(Ordering::SeqCst) || cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

// ---------------------------------------------------------------------------
// Browsing connection
// ---------------------------------------------------------------------------

fn browse_worker(site: Site, shared: Arc<Mutex<Shared>>, globals: Arc<Globals>, rx: Receiver<Cmd>, alive: Arc<AtomicBool>, budget: Arc<Budget>) {
    let mut client: Option<Client> = None;
    // this connection's share of the server's connection budget
    let mut permit: Option<Permit> = None;
    let mut last_use = Instant::now();
    let set_state = |st: ConnState| {
        lock(&shared).state = Some(st);
        globals.repaint();
    };
    loop {
        let cmd = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => {
                if !alive.load(Ordering::SeqCst) {
                    break;
                }
                // keep the connection open while idle
                if let Some(c) = client.as_mut() {
                    if last_use.elapsed() > Duration::from_secs(45) {
                        last_use = Instant::now();
                        if c.keepalive().is_err() {
                            client = None;
                            permit = None;
                            lock(&shared).log(LogKind::Status, t("ftp.sess.server_closed"));
                        }
                    }
                }
                continue;
            }
            Err(_) => break,
        };
        last_use = Instant::now();
        if matches!(cmd, Cmd::Disconnect) {
            if let Some(mut c) = client.take() {
                c.quit();
            }
            permit = None;
            lock(&shared).tree.clear();
            lock(&shared).log(LogKind::Status, t("ftp.sess.disconnected"));
            set_state(ConnState::Disconnected);
            if !alive.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }
        // (re)connect when needed
        if client.is_none() {
            // a parked connection is taken over at once; otherwise a new one (browsing first)
            let reuse = budget.take_idle(site.protocol.pool_kind(), true);
            let got = match reuse {
                Some(x) => Ok(x),
                None => {
                    if budget.usage_detail().1 > 0 && budget.try_acquire(true).map(|p| permit = Some(p)).is_none() && permit.is_none() {
                        // stays shown while the wait for a free connection lasts
                        set_state(ConnState::Busy(t("ftp.sess.wait_free_conn").into()));
                    } else {
                        set_state(ConnState::Connecting);
                    }
                    let stop = || !alive.load(Ordering::SeqCst);
                    match permit.take() {
                        Some(p) => connect(&site, &globals, &shared, &alive).map(|c| (c, p)),
                        None => checkout(&site, &globals, &shared, &alive, &budget, true, &stop),
                    }
                }
            };
            match got.map(|(c, p)| {
                permit = Some(p);
                c
            }) {
                Ok(mut c) => {
                    let from_site = !site.remote_dir.trim().is_empty() && lock(&shared).remote_dir.is_empty();
                    let start = if from_site {
                        site.remote_dir.trim().to_string()
                    } else {
                        let cur = lock(&shared).remote_dir.clone();
                        if cur.is_empty() {
                            c.pwd().unwrap_or_else(|_| "/".into())
                        } else {
                            cur
                        }
                    };
                    {
                        let mut s = lock(&shared);
                        // a new connection: the server may have changed meanwhile
                        s.tree.clear();
                        s.log(LogKind::Status, t("ftp.sess.connected"));
                        if s.remote_dir.is_empty() {
                            s.remote_dir = start.clone();
                        }
                    }
                    client = Some(c);
                    set_state(ConnState::Connected);
                    if matches!(cmd, Cmd::Connect) {
                        let c = client.as_mut().unwrap();
                        let ok = do_list(c, &start, &shared, &globals);
                        // the server's start folder (or the folder of the last run) is gone: the login folder instead
                        if from_site && ok && lock(&shared).remote_error.is_some() {
                            let home = c.pwd().unwrap_or_else(|_| "/".into());
                            if home != start {
                                lock(&shared).remote_dir = home.clone();
                                do_list(c, &home, &shared, &globals);
                            }
                        }
                        continue;
                    }
                }
                Err(e) => {
                    let timeout = globals.settings().timeout_secs;
                    let mut s = lock(&shared);
                    // the command is dropped: no folder of the tree waits for it any more
                    s.tree.clear();
                    s.log(LogKind::Error, tf("ftp.sess.connect_failed", &[("err", &crate::ftp::remote::shown_error(&e))]));
                    if let Some(h) = crate::ftp::diag::hint_for(&e, timeout) {
                        s.log(LogKind::Status, tf("ftp.sess.cause", &[("hint", &h)]));
                    }
                    drop(s);
                    permit = None;
                    set_state(ConnState::Failed(e));
                    continue;
                }
            }
        }
        let c = client.as_mut().unwrap();
        let ok = run_cmd(c, cmd, &shared, &globals, &alive);
        if !ok {
            // connection probably broken: drop it, next command reconnects
            client = None;
            permit = None;
            budget.note_drop();
            set_state(ConnState::Disconnected);
        } else {
            set_state(ConnState::Connected);
        }
    }
    if let Some(mut c) = client {
        c.quit();
    }
}

fn is_conn_error(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("connection") || e.contains("verbindung") || e.contains("broken pipe") || e.contains("timed out")
        || e.contains("zeitüberschreitung") || e.contains("os error") || e.contains("socket") || e.starts_with("421") // i18n-ok: OS error text
}

/// Whether a name is taken among `entries`, whatever its case (some servers would replace it).
fn name_taken(entries: &[remote::Entry], name: &str) -> bool {
    entries.iter().any(|e| e.name.to_lowercase() == name.to_lowercase())
}

fn do_list(c: &mut Client, dir: &str, shared: &Arc<Mutex<Shared>>, globals: &Globals) -> bool {
    lock(shared).log(LogKind::Status, tf("ftp.sess.listing", &[("dir", &dir)]));
    globals.repaint();
    match c.list(dir) {
        Ok(mut entries) => {
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            let mut s = lock(shared);
            s.log(LogKind::Status, tf("ftp.sess.listed", &[("dir", &dir), ("n", &entries.len())]));
            s.remote_dir = dir.to_string();
            s.tree.fill(dir, &entries);
            s.remote_entries = Some(entries);
            s.remote_error = None;
            s.remote_version += 1;
            drop(s);
            globals.repaint();
            true
        }
        Err(e) => {
            let mut s = lock(shared);
            s.log(LogKind::Error, tf("ftp.sess.list_failed", &[("dir", &dir), ("err", &e)]));
            s.remote_error = Some(e.clone());
            s.remote_version += 1;
            drop(s);
            globals.repaint();
            !is_conn_error(&e)
        }
    }
}

fn run_cmd(c: &mut Client, cmd: Cmd, shared: &Arc<Mutex<Shared>>, globals: &Arc<Globals>, alive: &Arc<AtomicBool>) -> bool {
    let cur = lock(shared).remote_dir.clone();
    let busy = |t: &str| {
        lock(shared).state = Some(ConnState::Busy(t.into()));
        globals.repaint();
    };
    let report = |r: Result<(), String>, what: &str| -> bool {
        match r {
            Ok(()) => true,
            Err(e) => {
                lock(shared).log(LogKind::Error, format!("{what}: {e}"));
                globals.repaint();
                !is_conn_error(&e)
            }
        }
    };
    match cmd {
        Cmd::Connect => {
            lock(shared).tree.clear();
            do_list(c, &cur, shared, globals)
        }
        Cmd::List(dir) => do_list(c, &dir, shared, globals),
        Cmd::Mkdir(path) => {
            lock(shared).log(LogKind::Command, format!("MKD {path}"));
            let ok = report(c.mkdir(&path), t("ftp.sess.mkdir"));
            ok && do_list(c, &cur, shared, globals)
        }
        Cmd::Rename(from, to) => {
            lock(shared).log(LogKind::Command, format!("RNFR {from} → RNTO {to}"));
            let ok = report(c.rename(&from, &to), t("ftp.sess.rename"));
            ok && do_list(c, &cur, shared, globals)
        }
        Cmd::ListDirs(dir) => {
            lock(shared).log(LogKind::Status, tf("ftp.sess.listing", &[("dir", &dir)]));
            let r = c.list(&dir);
            let mut s = lock(shared);
            let ok = match r {
                Ok(entries) => {
                    s.tree.fill(&dir, &entries);
                    true
                }
                Err(e) => {
                    s.log(LogKind::Error, tf("ftp.sess.list_failed", &[("dir", &dir), ("err", &e)]));
                    s.tree.set_error(&dir, remote::shown_error(&e));
                    !is_conn_error(&e)
                }
            };
            s.remote_version += 1;
            drop(s);
            globals.repaint();
            ok
        }
        Cmd::Move { from, to_dir } => {
            let there = match c.list(&to_dir) {
                Ok(e) => e,
                Err(e) => {
                    lock(shared).log(LogKind::Error, tf("ftp.sess.list_failed", &[("dir", &to_dir), ("err", &e)]));
                    globals.repaint();
                    return !is_conn_error(&e);
                }
            };
            let mut ok = true;
            for f in &from {
                let name = remote::file_name(f);
                // a listing may leave out hidden files (plain LIST on some FTP servers): ask for
                // the target itself too, so nothing there is ever replaced
                if name_taken(&there, &name) || c.stat(&remote::join(&to_dir, &name)).is_some() {
                    lock(shared).log(LogKind::Error, tf("ftp.sess.move_exists", &[("name", &name), ("dir", &to_dir)]));
                    continue;
                }
                let to = remote::join(&to_dir, &name);
                lock(shared).log(LogKind::Command, format!("RNFR {f} → RNTO {to}"));
                if !report(c.rename(f, &to), t("ftp.sess.move")) {
                    ok = false;
                    break;
                }
            }
            // the tree reads the folders the entries left and reached anew
            let mut dirs: Vec<String> = from.iter().map(|f| remote::parent(f)).collect();
            dirs.push(to_dir.clone());
            dirs.sort();
            dirs.dedup();
            for d in dirs {
                if !ok {
                    break;
                }
                match c.list(&d) {
                    Ok(e) => lock(shared).tree.fill(&d, &e),
                    Err(e) => {
                        lock(shared).tree.forget(&d);
                        ok = !is_conn_error(&e);
                    }
                }
            }
            ok && do_list(c, &cur, shared, globals)
        }
        Cmd::Chmod(paths, mode) => {
            let mut ok = true;
            for p in paths {
                lock(shared).log(LogKind::Command, format!("CHMOD {mode:o} {p}"));
                ok = report(c.chmod(&p, mode), t("ftp.sess.chmod"));
                if !ok {
                    break;
                }
            }
            ok && do_list(c, &cur, shared, globals)
        }
        Cmd::Download { items, local_dir, open_after } => {
            busy(t("ftp.sess.adding_to_queue"));
            let job = {
                let probe: Vec<QueueItem> = items.iter().map(|(p, _, _)| QueueItem::new(0, Direction::Download, PathBuf::new(), p.clone(), 0)).collect();
                let mut s = lock(shared);
                let id = s.new_job(JobKind::Download, job_title(JobKind::Download, &probe));
                let scanning = items.iter().any(|(_, d, _)| *d);
                if let Some(j) = s.job_mut(id) {
                    j.scanning = scanning;
                }
                id
            };
            let mut stack: Vec<(String, PathBuf)> = Vec::new();
            let mut batch = Vec::new();
            for (path, is_dir, size) in items {
                let name = remote::file_name(&path);
                if is_dir {
                    stack.push((path, local_dir.join(&name)));
                } else {
                    let mut it = QueueItem::new(globals.next_item.fetch_add(1, Ordering::SeqCst), Direction::Download, local_dir.join(&name), path, size);
                    it.open_after = open_after;
                    batch.push(it);
                }
            }
            push_items(shared, globals, &mut batch, job);
            let mut ok = true;
            let big = !stack.is_empty();
            let mut last = Instant::now();
            if big {
                let mut s = lock(shared);
                s.scan = Some(Task::new(t("ftp.sess.scan_title")));
                s.scan_cancel = false;
                s.scan_roots = stack.iter().map(|(r, _)| r.clone()).collect();
            }
            let mut stopped = false;
            while let Some((rdir, ldir)) = stack.pop() {
                if !alive.load(Ordering::SeqCst) {
                    break;
                }
                if !scan_update(shared, globals, &mut last, |t| t.current = rdir.clone()) {
                    stopped = true;
                    break;
                }
                match c.list(&rdir) {
                    Ok(entries) => {
                        if entries.is_empty() {
                            let mut it = QueueItem::new(globals.next_item.fetch_add(1, Ordering::SeqCst), Direction::Download, ldir.clone(), rdir.clone(), 0);
                            it.make_dir = true;
                            batch.push(it);
                        }
                        for e in entries {
                            let rp = remote::join(&rdir, &e.name);
                            if e.is_dir {
                                if !e.is_link {
                                    stack.push((rp, ldir.join(&e.name)));
                                }
                            } else {
                                batch.push(QueueItem::new(globals.next_item.fetch_add(1, Ordering::SeqCst), Direction::Download, ldir.join(&e.name), rp, e.size));
                            }
                        }
                        let n = batch.len() as u64;
                        let bytes: u64 = batch.iter().map(|i| i.size).sum();
                        scan_update(shared, globals, &mut last, |t| {
                            t.dirs_scanned += 1;
                            t.files += n;
                            t.bytes += bytes;
                        });
                        push_items(shared, globals, &mut batch, job);
                    }
                    Err(e) => {
                        lock(shared).log(LogKind::Error, tf("ftp.sess.list_failed", &[("dir", &rdir), ("err", &e)]));
                        if is_conn_error(&e) {
                            ok = false;
                            break;
                        }
                    }
                }
            }
            if let Some(j) = lock(shared).job_mut(job) {
                j.scanning = false;
            }
            if big {
                let t = lock(shared).scan.clone();
                let (dirs, files) = t.map(|t| (t.dirs_scanned, t.files)).unwrap_or((0, 0));
                let msg = if stopped {
                    tf("ftp.sess.scan_cancelled", &[("files", &files), ("dirs", &dirs)])
                } else {
                    tf("ftp.sess.scan_done", &[("files", &files), ("dirs", &dirs)])
                };
                scan_finish(shared, globals, ok && !stopped, msg);
            }
            // put the browse connection back where the person is
            if let Client::Ftp(..) = c {
                let _ = c.is_dir(&cur);
            }
            ok
        }
        Cmd::Disconnect => true,
    }
}

fn push_items(shared: &Arc<Mutex<Shared>>, globals: &Globals, batch: &mut Vec<QueueItem>, job: u64) {
    if batch.is_empty() {
        return;
    }
    let mut s = lock(shared);
    let n = batch.len();
    s.add_to_job(job, batch);
    s.log(LogKind::Status, tf("ftp.sess.added_n", &[("n", &n)]));
    drop(s);
    globals.repaint();
}

// ---------------------------------------------------------------------------
// Transfer connections
// ---------------------------------------------------------------------------

/// Picks the next waiting item this worker may start, honouring the per-tab direction limits and
/// the optional global cap.
fn take_next(shared: &Arc<Mutex<Shared>>, globals: &Globals, prio_only: bool) -> Option<QueueItem> {
    let st = globals.settings();
    let mut s = lock(shared);
    // priority items first, whatever the limits
    let now = Instant::now();
    if let Some(idx) = s.queue.iter().position(|i| i.priority && i.state == ItemState::Queued && i.not_before.is_none_or(|t| t <= now)) {
        let it = &mut s.queue[idx];
        it.state = ItemState::Active;
        it.status = t("ftp.sess.prio_starting").into();
        it.started = Some(Instant::now());
        globals.active_transfers.fetch_add(1, Ordering::SeqCst);
        return Some(it.clone());
    }
    if prio_only || s.paused {
        return None;
    }
    if st.global_limit > 0 && globals.active_transfers.load(Ordering::SeqCst) >= st.global_limit {
        return None;
    }
    let downs = s.active_count(Some(Direction::Download)) as u32;
    let ups = s.active_count(Some(Direction::Upload)) as u32;
    let eligible = |i: &QueueItem| {
        i.state == ItemState::Queued
            && s.job_ready(i)
            && i.not_before.is_none_or(|t| t <= now)
            && match i.dir {
                Direction::Download => st.download_limit == 0 || downs < st.download_limit,
                Direction::Upload => st.upload_limit == 0 || ups < st.upload_limit,
            }
    };
    // the job higher up goes first; within a job, queue order
    let idx = s
        .queue
        .iter()
        .enumerate()
        .filter(|(_, i)| eligible(i))
        .min_by_key(|(k, i)| (s.job_rank(i.job), *k))
        .map(|(k, _)| k)?;
    let it = &mut s.queue[idx];
    it.state = ItemState::Active;
    it.status = t("ftp.sess.starting").into();
    it.started = Some(Instant::now());
    globals.active_transfers.fetch_add(1, Ordering::SeqCst);
    Some(it.clone())
}

fn update_item(shared: &Arc<Mutex<Shared>>, id: u64, f: impl FnOnce(&mut QueueItem)) {
    let mut s = lock(shared);
    if let Some(i) = s.queue.iter_mut().find(|i| i.id == id) {
        f(i);
    }
}

fn finish_item(shared: &Arc<Mutex<Shared>>, globals: &Globals, id: u64, state: ItemState) {
    let clear = globals.settings().clear_successful;
    let mut s = lock(shared);
    if let Some(pos) = s.queue.iter().position(|i| i.id == id) {
        let mut it = s.queue.remove(pos);
        it.finished = Some(chrono::Local::now());
        it.state = state.clone();
        let (job, size, failed) = (it.job, it.size, matches!(state, ItemState::Failed(_)));
        if it.agent.is_some() {
            let bytes = if state == ItemState::Done { it.transferred.max(it.size) } else { 0 };
            // cancelled by the person (or Stop): the request counts as stopped, not failed
            let cancelled = it.cancel.load(Ordering::SeqCst);
            s.agent_done.push((id, crate::agent::uimode::Outcome { local: it.local.clone(), remote: it.remote.clone(), state: state.clone(), bytes, cancelled }));
        }
        if let Some(j) = s.job_mut(job) {
            if failed {
                j.failed += 1;
            } else {
                j.files_done += 1;
                j.bytes_done += size;
            }
        }
        match state {
            ItemState::Done | ItemState::Skipped => {
                if it.state == ItemState::Done {
                    if !it.open_after && !it.edit_after {
                        s.finished_ok += 1;
                    }
                    it.transferred = it.transferred.max(it.size);
                    let msg = match it.dir {
                        Direction::Download => tf("ftp.sess.downloaded", &[("path", &it.remote)]),
                        Direction::Upload => tf("ftp.sess.uploaded", &[("path", &it.remote)]),
                    };
                    s.log(LogKind::Status, msg);
                } else {
                    s.log(LogKind::Status, tf("ftp.sess.skipped", &[("path", &it.remote)]));
                }
                match it.dir {
                    Direction::Upload => s.remote_changed.push(remote::parent(&it.remote)),
                    Direction::Download => {
                        if let Some(p) = it.local.parent() {
                            s.local_changed.push(p.to_path_buf())
                        }
                    }
                }
                if it.open_after && it.state == ItemState::Done {
                    s.to_open.push((it.local.clone(), it.remote.clone()));
                }
                if it.edit_after && it.state == ItemState::Done {
                    s.to_edit.push((it.local.clone(), it.remote.clone()));
                }
                if !clear {
                    s.done.push(it);
                }
            }
            ItemState::Failed(ref e) => {
                s.log(LogKind::Error, tf("ftp.sess.transfer_failed", &[("path", &it.remote), ("err", e)]));
                it.status = e.clone();
                s.failed.push(it);
            }
            _ => {}
        }
    }
    globals.active_transfers.fetch_sub(1, Ordering::SeqCst);
    drop(s);
    globals.repaint();
}

fn transfer_worker(site: Site, shared: Arc<Mutex<Shared>>, globals: Arc<Globals>, alive: Arc<AtomicBool>, budget: Arc<Budget>, prio: bool) {
    // the priority worker asks for a connection like browsing does: the others hand one over
    let has_work = |s: &Shared| {
        let now = Instant::now();
        if prio {
            s.queue.iter().any(|i| i.priority && i.state == ItemState::Queued && i.not_before.is_none_or(|t| t <= now))
        } else {
            !s.paused && s.ready_count() > 0
        }
    };
    let mut conn: Option<(Client, Permit)> = None;
    let mut made_dirs: HashSet<String> = HashSet::new();
    let mut conn_fails = 0u32;
    while alive.load(Ordering::SeqCst) {
        // between files: hand the connection on if browsing needs it or the limit went down
        if conn.is_some() && !prio && budget.should_yield() {
            break;
        }
        if !has_work(&lock(&shared)) {
            break;
        }
        if conn.is_none() {
            let stop = || !alive.load(Ordering::SeqCst) || !has_work(&lock(&shared));
            match checkout(&site, &globals, &shared, &alive, &budget, prio, &stop) {
                Ok(x) => {
                    conn = Some(x);
                    made_dirs.clear();
                }
                Err(e) if e == crate::ftp::remote::CANCELLED => break,
                Err(e) if is_permanent_connect_error(&e) => {
                    give_up(&shared, &e);
                    break;
                }
                Err(e) => {
                    // refused/broken while connecting: no error for the person, just wait
                    conn_fails += 1;
                    let wait = crate::ftp::pool::backoff(conn_fails);
                    lock(&shared).log(LogKind::Status, tf("ftp.sess.server_busy", &[("err", &e), ("secs", &format!("{:.0}", wait.as_secs_f64()))]));
                    globals.repaint();
                    if !sleep_alive(wait, &alive, None) {
                        break;
                    }
                    continue;
                }
            }
        }
        let Some(item) = take_next(&shared, &globals, prio) else { break };
        let settings = globals.settings();
        let c = &mut conn.as_mut().unwrap().0;
        budget.pace_wait(PaceKind::Transfer);
        let started = Instant::now();
        let result = run_item(c, &item, &shared, &globals, &settings, &mut made_dirs);
        match result {
            Ok(st) => {
                conn_fails = 0;
                budget.pace_ok(PaceKind::Transfer);
                if st == ItemState::Done {
                    // measured for this server's profile (speed per connection)
                    budget.note_transfer(item.dir == Direction::Upload, item.size, started.elapsed().as_secs_f64());
                }
                finish_item(&shared, &globals, item.id, st);
            }
            Err(e) if e == crate::ftp::remote::CANCELLED => {
                conn = None; // the data stream was aborted; start fresh
                finish_item(&shared, &globals, item.id, ItemState::Failed(t("ftp.sess.cancelled").into()));
            }
            Err(e) if e.starts_with(AGENT_ERR) => {
                // an access key's file failed: final (a new try would skip its own partial file)
                conn = None;
                finish_item(&shared, &globals, item.id, ItemState::Failed(e.trim_start_matches(AGENT_ERR).to_string()));
            }
            Err(e) if e.starts_with(remote::LOCAL_ERR) => {
                // this computer's side failed (file in use, no access, disk full): the server is
                // not to blame, so no retry and no lower limit. The data stream may be half read.
                conn = None;
                finish_item(&shared, &globals, item.id, ItemState::Failed(e.trim_start_matches(remote::LOCAL_ERR).to_string()))
            }
            Err(e) if is_transient(&e) => {
                // dropped or refused: lower the limit, put the task back, wait with backoff
                conn = None;
                made_dirs.clear();
                let limit = budget.note_drop();
                abort_summary(&shared, item.id, &e, settings.timeout_secs);
                requeue_item(&shared, &globals, &item, &e, limit);
            }
            Err(e) => {
                // the server refused this one file (rights, path …): a real error
                finish_item(&shared, &globals, item.id, ItemState::Failed(e));
            }
        }
    }
    checkin(&site, &budget, conn);
    {
        let mut s = lock(&shared);
        if prio {
            s.prio_workers -= 1;
        } else {
            s.workers -= 1;
        }
    }
    globals.repaint();
}

/// Tries put back without counting as a failure; after this many it gives up.
const MAX_REQUEUE: u32 = 15;

/// Puts a task back into the queue to wait out a backoff (the connection was dropped or
/// refused). A partly written target is overwritten on the next try – it is ours. When nothing
/// was sent yet, the target is not ours and the next try asks as the first would have.
fn requeue_item(shared: &Arc<Mutex<Shared>>, globals: &Globals, item: &QueueItem, err: &str, limit: u32) {
    let mut s = lock(shared);
    let Some(pos) = s.queue.iter().position(|i| i.id == item.id) else { return };
    let tries = s.queue[pos].retries + 1;
    if tries > MAX_REQUEUE {
        drop(s);
        finish_item(shared, globals, item.id, ItemState::Failed(tf("ftp.sess.after_tries", &[("err", &err), ("n", &MAX_REQUEUE)])));
        return;
    }
    let wait = crate::ftp::pool::backoff(tries);
    {
        let it = &mut s.queue[pos];
        it.retries = tries;
        it.state = ItemState::Queued;
        it.not_before = Some(Instant::now() + wait);
        it.partial |= it.transferred > 0;
        it.transferred = 0;
        it.speed = 0.0;
        it.status = tf("ftp.sess.requeue_status", &[("secs", &format!("{:.0}", wait.as_secs_f64())), ("n", &tries)]);
    }
    s.log(
        LogKind::Status,
        tf("ftp.sess.requeue_log", &[("name", &remote::file_name(&item.remote)), ("secs", &format!("{:.0}", wait.as_secs_f64())), ("limit", &limit)]),
    );
    drop(s);
    globals.active_transfers.fetch_sub(1, Ordering::SeqCst);
    globals.repaint();
}

/// "Abbruch beim Hochladen von datei.zip nach 4,2 MB, 38 s nach Start, Server antwortete seit
/// 20 s nicht mehr (Zeitlimit 20 s)" and a hint what usually causes it, into the tab's log.
/// What the log says about trying again after the try that just failed (`retries` came before it).
fn retry_note(retries: u32, max: u32) -> String {
    if retries < max { tf("ftp.sess.abort_retry", &[("n", &(retries + 2)), ("max", &(max + 1))]) } else { t("ftp.sess.abort_no_retry").into() }
}

fn abort_summary(shared: &Arc<Mutex<Shared>>, id: u64, err: &str, timeout: u64) {
    let mut s = lock(shared);
    let Some(it) = s.queue.iter().find(|i| i.id == id).cloned() else { return };
    let what = match it.dir {
        Direction::Upload => "ftp.sess.abort_upload",
        Direction::Download => "ftp.sess.abort_download",
    };
    let name = remote::file_name(&it.remote);
    let mut parts = vec![tf(what, &[("name", &name), ("size", &crate::ftp::local::human_size(it.transferred))])];
    if let Some(start) = it.started {
        parts.push(tf("ftp.sess.abort_after_start", &[("secs", &start.elapsed().as_secs())]));
    }
    if let Some(lp) = it.last_progress {
        let quiet = lp.elapsed().as_secs();
        if quiet >= 2 {
            parts.push(tf("ftp.sess.abort_quiet", &[("quiet", &quiet), ("timeout", &timeout)]));
        }
    } else {
        parts.push(t("ftp.sess.abort_no_data").into());
    }
    let retry = retry_note(it.retries, MAX_REQUEUE);
    s.log(LogKind::Error, format!("{}: {err}{retry}", parts.join(", ")));
    if let Some(h) = crate::ftp::diag::hint_for(err, timeout) {
        s.log(LogKind::Status, tf("ftp.sess.cause", &[("hint", &h)]));
    }
}

fn free_local_name(p: &Path) -> PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1..10000 {
        let c = p.with_file_name(format!("{stem} ({n}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    p.to_path_buf()
}

fn free_remote_name(c: &mut Client, remote: &str) -> String {
    let dir = remote::parent(remote);
    let name = remote::file_name(remote);
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let names: HashSet<String> = c.list(&dir).map(|v| v.into_iter().map(|e| e.name).collect()).unwrap_or_default();
    for n in 1..10000 {
        let cand = format!("{stem} ({n}){ext}");
        if !names.contains(&cand) {
            return remote::join(&dir, &cand);
        }
    }
    remote.to_string()
}

fn mtime_local(p: &Path) -> Option<i64> {
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// Decide what to do with a file that already exists at the target.
fn decide_exists(
    shared: &Arc<Mutex<Shared>>,
    globals: &Globals,
    item: &QueueItem,
    default: ExistsAction,
    target_size: u64,
    target_time: Option<i64>,
    source_time: Option<i64>,
) -> ExistsAction {
    let idx = if item.dir == Direction::Download { 0 } else { 1 };
    let global = lock(&globals.exists_all)[idx];
    let mut action = lock(shared).exists_all[idx].or(global).unwrap_or(default);
    if action == ExistsAction::Ask {
        let (tx, rx) = channel();
        {
            let mut s = lock(shared);
            if let Some(i) = s.queue.iter_mut().find(|i| i.id == item.id) {
                i.state = ItemState::Asking;
                i.status = t("ftp.sess.exists_asking").into();
            }
            s.questions.push_back(Question::Exists { item: item.clone(), target_size, target_time, source_time, reply: tx });
        }
        globals.repaint();
        action = loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok((a, all)) => {
                    if all {
                        lock(shared).exists_all[idx] = Some(a);
                    }
                    break a;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if item.cancel.load(Ordering::SeqCst) {
                        break ExistsAction::Skip;
                    }
                }
                Err(_) => break ExistsAction::Skip,
            }
        };
        update_item(shared, item.id, |i| i.state = ItemState::Active);
    }
    let newer = match (source_time, target_time) {
        (Some(s), Some(t)) => s > t,
        _ => true,
    };
    let size_diff = item.size != target_size;
    match action {
        ExistsAction::OverwriteNewer if !newer => ExistsAction::Skip,
        ExistsAction::OverwriteSize if !size_diff => ExistsAction::Skip,
        ExistsAction::OverwriteSizeOrNewer if !size_diff && !newer => ExistsAction::Skip,
        ExistsAction::OverwriteNewer | ExistsAction::OverwriteSize | ExistsAction::OverwriteSizeOrNewer => ExistsAction::Overwrite,
        a => a,
    }
}

/// The transfer connections cannot connect for good: the queue pauses and says why.
fn give_up(shared: &Arc<Mutex<Shared>>, err: &str) {
    let mut s = lock(shared);
    s.paused = true;
    s.gave_up = Some(err.to_string());
    s.log(LogKind::Error, tf("ftp.sess.queue_stopped", &[("err", &err)]));
}

/// Marks the error of an access key's file (final, the connection starts fresh).
const AGENT_ERR: &str = "AGENT:";

/// What an access key's upload does with what is there (it never asks): Ok(true) send, Ok(false) skip and report,
/// Err never (a link is never written through, a folder never replaced).
pub fn agent_target_rule(existing: Option<&Entry>, overwrite: bool, target: &str) -> Result<bool, String> {
    match existing {
        None => Ok(true),
        Some(e) if e.is_link || e.is_dir => Err(tf("agents.err.exists", &[("path", &target)])),
        Some(_) => Ok(overwrite),
    }
}

/// Counts what goes through for the item's display, and ends when the item is cancelled.
struct Progress<'a, T> {
    inner: T,
    done: u64,
    tick: &'a mut dyn FnMut(u64) -> bool,
}

impl<T: std::io::Write> std::io::Write for Progress<'_, T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.done += n as u64;
        if !(self.tick)(self.done) {
            return Err(std::io::Error::other(remote::CANCELLED));
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<T: std::io::Read> std::io::Read for Progress<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if !(self.tick)(self.done) {
            return Err(std::io::Error::other(remote::CANCELLED));
        }
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        Ok(n)
    }
}

/// A file of an access key: the same checks as the silent mode (the local file is opened through the key's
/// rules, nothing is replaced without overwrite, no link on the server is written through), and no question.
fn run_agent_item(c: &mut Client, item: &QueueItem, key: &crate::agent::grant::AgentKey, shared: &Arc<Mutex<Shared>>, globals: &Arc<Globals>) -> Result<ItemState, String> {
    use crate::agent::grant::{open_local_download, open_local_read, LocalOpen};
    let id = item.id;
    let overwrite = item.force_overwrite;
    let cancel = item.cancel.clone();
    let fail = |e: String| if cancel.load(Ordering::SeqCst) { remote::CANCELLED.to_string() } else { format!("{AGENT_ERR}{e}") };
    let cannot_check = |e: String| format!("{AGENT_ERR}{}", tf("agents.err.cannot_check", &[("path", &item.remote), ("err", &e)]));
    let local_fail = |e: LocalOpen| match e {
        LocalOpen::Denied(d) => format!("{AGENT_ERR}{}", d.message()),
        LocalOpen::Exists(p) => format!("{AGENT_ERR}{}", tf("agents.err.exists", &[("path", &p.display())])),
        LocalOpen::Io(m) => format!("{AGENT_ERR}{m}"),
    };
    let started = Instant::now();
    let mut last_ui = Instant::now();
    let mut tick = |done: u64| {
        if last_ui.elapsed() > Duration::from_millis(150) {
            last_ui = Instant::now();
            let secs = started.elapsed().as_secs_f64().max(0.001);
            update_item(shared, id, |i| {
                i.transferred = done;
                i.speed = done as f64 / secs;
                i.last_progress = Some(Instant::now());
            });
            globals.repaint();
        }
        !cancel.load(Ordering::SeqCst)
    };
    // no link on the server leads the key out of its start folder (an item without one is refused)
    use crate::agent::ops::{confine, holder};
    let start = item.agent_start.as_str();
    let inside = |c: &mut Client, p: &str| confine(c, start, p).map_err(|e| format!("{AGENT_ERR}{}", e.message()));
    match item.dir {
        Direction::Download => {
            inside(c, &holder(&item.remote, start))?;
            let size = match c.lstat_checked(&item.remote).map_err(cannot_check)? {
                None => return Err(format!("{AGENT_ERR}{}", tf("agents.err.not_found", &[("path", &item.remote)]))),
                Some(e) if e.is_dir => return Err(format!("{AGENT_ERR}{}", tf("agents.err.is_folder", &[("path", &item.remote)]))),
                Some(e) => {
                    if e.is_link {
                        inside(c, &item.remote)?;
                    }
                    e.size
                }
            };
            let mut target = match open_local_download(key, &item.local, overwrite) {
                Ok(f) => f,
                Err(LocalOpen::Exists(_)) => return Ok(ItemState::Skipped),
                Err(e) => return Err(local_fail(e)),
            };
            update_item(shared, id, |i| {
                i.size = size;
                i.status = t("ftp.sess.downloading").into();
                i.started = Some(Instant::now());
            });
            lock(shared).log(LogKind::Command, format!("RETR {}", item.remote));
            globals.repaint();
            let mut w = Progress { inner: &mut target.file, done: 0, tick: &mut tick };
            let res = c.read_into(&item.remote, &mut w, u64::MAX);
            let n = match res {
                Ok(n) => n,
                Err(e) => {
                    // failed or stopped: a file this download made is not left half written
                    target.discard();
                    return Err(fail(e));
                }
            };
            update_item(shared, id, |i| i.transferred = n);
            Ok(ItemState::Done)
        }
        Direction::Upload => {
            inside(c, &remote::parent(&item.remote))?;
            c.mkdir_all(&remote::parent(&item.remote)).map_err(fail)?;
            // checked right before sending
            let there = c.lstat_checked(&item.remote).map_err(cannot_check)?;
            if !agent_target_rule(there.as_ref(), overwrite, &item.remote).map_err(|e| format!("{AGENT_ERR}{e}"))? {
                return Ok(ItemState::Skipped);
            }
            let file = open_local_read(key, &item.local).map_err(local_fail)?;
            update_item(shared, id, |i| {
                i.status = t("ftp.sess.uploading").into();
                i.started = Some(Instant::now());
            });
            lock(shared).log(LogKind::Command, format!("STOR {}", item.remote));
            globals.repaint();
            let mut r = Progress { inner: file, done: 0, tick: &mut tick };
            let n = c.write_from(&mut r, &item.remote, !overwrite).map_err(fail)?;
            update_item(shared, id, |i| i.transferred = n);
            Ok(ItemState::Done)
        }
    }
}

fn run_item(
    c: &mut Client,
    item: &QueueItem,
    shared: &Arc<Mutex<Shared>>,
    globals: &Arc<Globals>,
    settings: &Settings,
    made_dirs: &mut HashSet<String>,
) -> Result<ItemState, String> {
    if let Some(key) = item.agent.clone() {
        let key = globals.agent_key_now(&key).map_err(|m| format!("{AGENT_ERR}{m}"))?;
        return run_agent_item(c, item, &key, shared, globals);
    }
    let id = item.id;
    let mut last_ui = Instant::now();
    let started = Instant::now();
    let cancel = item.cancel.clone();
    match item.dir {
        Direction::Download => {
            if item.make_dir {
                std::fs::create_dir_all(&item.local).map_err(|e| remote::local_err(e))?;
                return Ok(ItemState::Done);
            }
            if let Some(p) = item.local.parent() {
                std::fs::create_dir_all(p).map_err(|e| remote::local_err(tf("ftp.sess.local_dir_failed", &[("path", &p.display()), ("err", &e)])))?;
            }
            let mut target = item.local.clone();
            let mut offset = 0;
            if let Some(meta) = std::fs::metadata(&target).ok().filter(|_| !item.replaces()) {
                let remote_time = c.stat(&item.remote).and_then(|e| e.modified);
                let a = decide_exists(shared, globals, item, settings.exists_download, meta.len(), mtime_local(&target), remote_time);
                match a {
                    ExistsAction::Skip => return Ok(ItemState::Skipped),
                    ExistsAction::Rename => target = free_local_name(&target),
                    ExistsAction::Resume => {
                        if meta.len() >= item.size && item.size > 0 {
                            return Ok(ItemState::Skipped);
                        }
                        offset = meta.len();
                    }
                    _ => {}
                }
            }
            update_item(shared, id, |i| {
                i.status = t("ftp.sess.downloading").into();
                i.local = target.clone();
                i.transferred = offset;
                i.start_bytes = offset;
                i.started = Some(Instant::now());
            });
            lock(shared).log(LogKind::Command, format!("RETR {}", item.remote));
            globals.repaint();
            let mut prev = offset;
            let mut prog = |done: u64| {
                globals.down.take(done - prev, globals.settings().speed_limit_down);
                prev = done;
                if last_ui.elapsed() > Duration::from_millis(150) {
                    last_ui = Instant::now();
                    let secs = started.elapsed().as_secs_f64().max(0.001);
                    update_item(shared, id, |i| {
                        i.transferred = done;
                        i.speed = (done - offset) as f64 / secs;
                        i.last_progress = Some(Instant::now());
                    });
                    globals.repaint();
                }
                !cancel.load(Ordering::SeqCst)
            };
            c.download(&item.remote, &target, offset, &mut prog)?;
            Ok(ItemState::Done)
        }
        Direction::Upload => {
            let parent = remote::parent(&item.remote);
            if item.make_dir {
                c.mkdir_all(&item.remote)?;
                return Ok(ItemState::Done);
            }
            if !made_dirs.contains(&parent) {
                c.mkdir_all(&parent)?;
                made_dirs.insert(parent.clone());
            }
            let mut target = item.remote.clone();
            let mut offset = 0;
            if let Some(existing) = c.stat(&item.remote).filter(|e| !e.is_dir && !item.replaces()) {
                let a = decide_exists(shared, globals, item, settings.exists_upload, existing.size, existing.modified, mtime_local(&item.local));
                match a {
                    ExistsAction::Skip => return Ok(ItemState::Skipped),
                    ExistsAction::Rename => target = free_remote_name(c, &item.remote),
                    ExistsAction::Resume => {
                        if existing.size >= item.size && item.size > 0 {
                            return Ok(ItemState::Skipped);
                        }
                        offset = existing.size;
                    }
                    _ => {}
                }
            }
            if !item.local.exists() {
                return Err(remote::local_err(tf("ftp.sess.local_missing", &[("path", &item.local.display())])));
            }
            update_item(shared, id, |i| {
                i.status = t("ftp.sess.uploading").into();
                i.remote = target.clone();
                i.transferred = offset;
                i.start_bytes = offset;
                i.started = Some(Instant::now());
            });
            lock(shared).log(LogKind::Command, format!("STOR {target}"));
            globals.repaint();
            let mut prev = offset;
            let mut prog = |done: u64| {
                globals.up.take(done - prev, globals.settings().speed_limit_up);
                prev = done;
                if last_ui.elapsed() > Duration::from_millis(150) {
                    last_ui = Instant::now();
                    let secs = started.elapsed().as_secs_f64().max(0.001);
                    update_item(shared, id, |i| {
                        i.transferred = done;
                        i.speed = (done - offset) as f64 / secs;
                        i.last_progress = Some(Instant::now());
                    });
                    globals.repaint();
                }
                !cancel.load(Ordering::SeqCst)
            };
            c.upload(&item.local, &target, offset, &mut prog)?;
            Ok(ItemState::Done)
        }
    }
}

/// Builds upload items for local files and folders (folders are walked here).
pub fn upload_items(tab: &Tab, paths: &[PathBuf], remote_dir: &str) -> Vec<QueueItem> {
    let mut out = Vec::new();
    for p in paths {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let r = remote::join(remote_dir, &name);
        walk_upload(tab, p, &r, &mut out);
    }
    out
}

fn walk_upload(tab: &Tab, local: &Path, remote_path: &str, out: &mut Vec<QueueItem>) {
    let Ok(meta) = std::fs::metadata(local) else { return };
    if meta.is_dir() {
        let mut children: Vec<_> = std::fs::read_dir(local).map(|rd| rd.flatten().collect()).unwrap_or_default();
        children.sort_by_key(|e| e.file_name());
        if children.is_empty() {
            let mut it = tab.new_item(Direction::Upload, local.to_path_buf(), remote_path.to_string(), 0);
            it.make_dir = true;
            out.push(it);
        }
        for ch in children {
            let n = ch.file_name().to_string_lossy().to_string();
            walk_upload(tab, &ch.path(), &remote::join(remote_path, &n), out);
        }
    } else {
        out.push(tab.new_item(Direction::Upload, local.to_path_buf(), remote_path.to_string(), meta.len()));
    }
}

/// Live check against a local FTP server (set OSULZER_CONNECT_TEST_FTP=host:port:user:pass to run).
#[cfg(test)]
mod live_tests {
    use super::*;

    fn site() -> Option<Site> {
        let v = std::env::var("OSULZER_CONNECT_TEST_FTP").ok()?;
        let p: Vec<&str> = v.split(':').collect();
        Some(Site {
            host: p[0].into(),
            port: p[1].parse().unwrap(),
            user: p[2].into(),
            password: p[3].into(),
            ..Default::default()
        })
    }

    fn globals() -> Arc<Globals> {
        Arc::new(Globals {
            settings: RwLock::new(Settings::default()),
            trusted: Mutex::new(vec![]),
            trusted_dirty: AtomicBool::new(false),
            active_transfers: AtomicU32::new(0),
            down: RateLimiter::default(),
            up: RateLimiter::default(),
            ctx: egui::Context::default(),
            next_item: AtomicU64::new(1),
            budgets: Mutex::new(Default::default()),
            learned: Mutex::new(Default::default()),
            agent_keys: Mutex::new(None),
            exists_all: Mutex::new([None, None]),
            favs: Mutex::new(Default::default()),
            favs_dirty: AtomicBool::new(false),
        })
    }

    #[test]
    fn refused_keys_and_certificates_are_permanent() {
        for k in ["ftp.sess.hostkey_rejected", "ftp.sess.hostkey_changed_rejected", "ftp.sess.cert_rejected"] {
            for l in crate::i18n::Lang::ALL {
                assert!(is_permanent_connect_error(crate::i18n::t_in(l, k)), "{k} in {l:?}");
            }
        }
        assert!(!is_permanent_connect_error("connection reset"));
    }

    #[test]
    fn globals_start_from_and_return_to_the_saved_state() {
        let mut st = crate::ftp::state::FtpState::default();
        st.trusted.push(("sftp:h:22".into(), "SHA256:abc".into()));
        st.learned.insert("u@h:21".into(), crate::ftp::model::Learned { limit: Some(4), ..Default::default() });
        let g = Globals::new(egui::Context::default(), Settings::default(), &st);
        assert_eq!(g.trusted("sftp:h:22").as_deref(), Some("SHA256:abc"));
        g.trust("ftps:h:21", "accepted");
        let back = g.to_state();
        assert_eq!(back.trusted.len(), 2);
        assert_eq!(back.learned.get("u@h:21").unwrap().limit, Some(4));
    }

    #[test]
    fn changed_state_is_handed_out_once() {
        let g = Globals::new(egui::Context::default(), Settings::default(), &crate::ftp::state::FtpState::default());
        assert!(g.changed_state().is_none());
        g.trust("sftp:h:22", "SHA256:x");
        assert_eq!(g.changed_state().map(|s| s.trusted.len()), Some(1));
        assert!(g.changed_state().is_none());
    }

    fn wait(cond: impl Fn() -> bool, secs: u64, tabs: &[&Tab]) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            for t in tabs {
                t.schedule();
            }
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn live_a_missing_start_folder_falls_back_to_the_login_folder() {
        let Some(mut site) = site() else { return };
        site.remote_dir = "/gibt-es-nicht".into();
        let t = Tab::open(1, site, globals());
        let listed = || { let s = lock(&t.shared); s.remote_entries.is_some() || s.remote_error.is_some() };
        assert!(wait(listed, 20, &[&t]), "the tab lists something");
        assert!(wait(|| lock(&t.shared).remote_entries.is_some(), 10, &[&t]), "the login folder is listed");
        let s = lock(&t.shared);
        assert!(s.remote_error.is_none(), "error: {:?}", s.remote_error);
        assert_eq!(s.remote_dir, "/");
        drop(s);
        t.close();
    }

    #[test]
    fn two_tabs_transfer_in_parallel() {
        let Some(site) = site() else { return };
        let g = globals();
        let tmp = std::env::temp_dir().join(format!("pftp-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let t1 = Tab::open(1, site.clone(), g.clone());
        let t2 = Tab::open(2, site.clone(), g.clone());
        let connected = |t: &Tab| lock(&t.shared).state() == ConnState::Connected && lock(&t.shared).remote_entries.is_some();
        assert!(wait(|| connected(&t1) && connected(&t2), 20, &[&t1, &t2]), "both tabs connect");

        t1.send(Cmd::Download { items: vec![("/a".into(), true, 0)], local_dir: tmp.join("t1"), open_after: false });
        t2.send(Cmd::Download { items: vec![("/b".into(), true, 0)], local_dir: tmp.join("t2"), open_after: false });
        let both_active = Arc::new(AtomicBool::new(false));
        let max_total = Arc::new(AtomicU32::new(0));
        let done = || {
            let a1 = lock(&t1.shared).active_count(None);
            let a2 = lock(&t2.shared).active_count(None);
            if a1 > 0 && a2 > 0 {
                both_active.store(true, Ordering::SeqCst);
            }
            max_total.fetch_max((a1 + a2) as u32, Ordering::SeqCst);
            let s1 = lock(&t1.shared);
            let s2 = lock(&t2.shared);
            s1.done.len() + s1.failed.len() >= 4 && s2.done.len() + s2.failed.len() >= 5 && s1.queue.is_empty() && s2.queue.is_empty()
        };
        assert!(wait(done, 90, &[&t1, &t2]), "transfers finish");
        assert!(lock(&t1.shared).failed.is_empty(), "tab1 failures: {:?}", lock(&t1.shared).failed.iter().map(|i| i.state.clone()).collect::<Vec<_>>());
        assert!(lock(&t2.shared).failed.is_empty(), "tab2 failures");
        assert!(both_active.load(Ordering::SeqCst), "the two tabs transferred at the same time");
        println!("max simultaneous transfers over both tabs: {}", max_total.load(Ordering::SeqCst));
        assert!(max_total.load(Ordering::SeqCst) >= 3);
        assert_eq!(std::fs::metadata(tmp.join("t1/a/file1.bin")).unwrap().len(), 1_500_000);
        assert_eq!(std::fs::metadata(tmp.join("t2/b/sub/data4.bin")).unwrap().len(), 1_500_000);
        assert_eq!(std::fs::read_to_string(tmp.join("t2/b/readme.txt")).unwrap().trim(), "hallo");

        // upload a folder, rename, delete
        let items = upload_items(&t1, &[tmp.join("t1/a")], "/up");
        assert_eq!(items.len(), 4);
        t1.add(items);
        assert!(wait(|| { let s = lock(&t1.shared); s.queue.is_empty() && s.done.len() >= 8 }, 60, &[&t1]), "upload finishes");
        assert!(lock(&t1.shared).failed.is_empty());
        let v0 = lock(&t1.shared).remote_version;
        t1.send(Cmd::Rename("/up/a/file1.bin".into(), "/up/a/renamed.bin".into()));
        assert!(wait(|| lock(&t1.shared).remote_version > v0, 10, &[&t1]));
        t1.send(Cmd::List("/up/a".into()));
        assert!(wait(|| { let s = lock(&t1.shared); s.remote_dir == "/up/a" && s.remote_entries.as_ref().is_some_and(|e| e.iter().any(|x| x.name == "renamed.bin")) }, 10, &[&t1]));
        // second download of the same folder with "skip": nothing is transferred again
        g.settings.write().unwrap().exists_download = ExistsAction::Skip;
        let before = lock(&t2.shared).done.len();
        t2.send(Cmd::Download { items: vec![("/b".into(), true, 0)], local_dir: tmp.join("t2"), open_after: false });
        assert!(wait(|| { let s = lock(&t2.shared); s.done.len() >= before + 5 && s.queue.is_empty() }, 30, &[&t2]));
        assert!(lock(&t2.shared).done[before..].iter().all(|i| i.state == ItemState::Skipped));
        // editor: download for editing, change, save = upload over the server file
        let before_edit = lock(&t1.shared).done.len();
        let mut it = t1.new_item(Direction::Download, tmp.join("edit/readme.txt"), "/up/a/file2.bin".into(), 1_500_000);
        it.edit_after = true;
        t1.add(vec![it]);
        assert!(wait(|| !lock(&t1.shared).to_edit.is_empty(), 20, &[&t1]), "file arrives for the editor");
        let (local, remote) = lock(&t1.shared).to_edit.pop().unwrap();
        std::fs::write(&local, "geändert im Editor
").unwrap();
        let mut up = t1.new_item(Direction::Upload, local.clone(), remote.clone(), 21);
        up.force_overwrite = true;
        t1.add(vec![up]);
        assert!(wait(|| { let s = lock(&t1.shared); s.queue.is_empty() && s.done.len() >= before_edit + 2 }, 20, &[&t1]));
        assert!(lock(&t1.shared).failed.is_empty(), "editor upload failed");
        // the server file was replaced: download it again and compare
        let mut back = t1.new_item(Direction::Download, tmp.join("edit/back.bin"), remote.clone(), 21);
        back.force_overwrite = true;
        t1.add(vec![back]);
        assert!(wait(|| { let s = lock(&t1.shared); s.queue.is_empty() && s.done.len() >= before_edit + 3 }, 20, &[&t1]));
        assert_eq!(std::fs::read_to_string(tmp.join("edit/back.bin")).unwrap(), "geändert im Editor
");

        t1.delete(vec![("/up".into(), true)]);
        // browsing keeps working while the delete connection works
        t1.send(Cmd::List("/b".into()));
        assert!(wait(|| { let s = lock(&t1.shared); !s.deleting && s.task.as_ref().is_some_and(|t| t.finished.is_some()) }, 90, &[&t1]));
        assert!(lock(&t1.shared).deleted.contains(&"/up".to_string()), "{:?} / {:?}", lock(&t1.shared).task.as_ref().map(|t| t.finished.clone()), lock(&t1.shared).log.iter().rev().take(12).map(|l| l.text.clone()).collect::<Vec<_>>());
        let task = lock(&t1.shared).task.clone().expect("delete shows progress");
        println!("delete task: {} folders scanned, {} files, {} folders removed", task.dirs_scanned, task.files, task.dirs_removed);
        assert_eq!((task.files, task.dirs_removed), (4, 2));
        assert!(task.finished.as_ref().is_some_and(|f| f.2));
        let log: Vec<String> = lock(&t1.shared).log.iter().filter(|l| l.kind == LogKind::Error).map(|l| l.text.clone()).collect();
        assert!(log.is_empty(), "errors: {log:?}");
        t1.close();
        t2.close();
    }

    /// Server that requires TLS (OSULZER_CONNECT_TEST_FTPS=host:port:user:pass, self-signed certificate).
    #[test]
    fn plain_ftp_site_upgrades_to_tls() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTPS") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        assert_eq!(site.protocol, crate::ftp::model::Protocol::Ftp);
        let g = globals();
        let tmp = std::env::temp_dir().join(format!("pftp-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let t = Tab::open(1, site, g.clone());
        // the self-signed certificate is asked about once: answer "trust"
        let ok = wait(|| {
            let mut s = lock(&t.shared);
            if let Some(Question::Cert { reply, .. }) = s.questions.front() {
                let _ = reply.send((true, false));
                s.questions.pop_front();
            }
            s.state() == ConnState::Connected && s.remote_entries.is_some()
        }, 20, &[&t]);
        let log: Vec<String> = lock(&t.shared).log.iter().map(|l| l.text.clone()).collect();
        assert!(ok, "connects: {log:?}");
        assert!(log.iter().any(|l| l.contains(crate::i18n::t("ftp.remote.tls_established"))), "{log:?}");
        t.send(Cmd::Download { items: vec![("/b".into(), true, 0)], local_dir: tmp.clone(), open_after: false });
        assert!(wait(|| { let s = lock(&t.shared); s.done.len() + s.failed.len() >= 5 && s.queue.is_empty() }, 60, &[&t]));
        assert!(lock(&t.shared).failed.is_empty(), "{:?}", lock(&t.shared).failed.iter().map(|i| i.state.clone()).collect::<Vec<_>>());
        assert_eq!(std::fs::read_to_string(tmp.join("b/readme.txt")).unwrap().trim(), "hallo");
        t.close();
    }

    /// Server that refuses TLS data connections which don't resume the control connection's TLS
    /// session, like vsftpd with require_ssl_reuse (OSULZER_CONNECT_TEST_FTPS_REUSE=host:port:user:pass).
    /// Many uploads in a row: every data connection must resume, not only the first ones.
    #[test]
    fn data_connections_resume_the_tls_session() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTPS_REUSE") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let g = globals();
        let src = std::env::temp_dir().join(format!("oftp-reuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        for n in 0..30 {
            std::fs::write(src.join(format!("f{n:02}.dat")), format!("file number {n} for the session reuse test")).unwrap();
        }
        let t = Tab::open(1, site, g.clone());
        let ok = wait(|| {
            let mut s = lock(&t.shared);
            if let Some(Question::Cert { reply, .. }) = s.questions.front() {
                let _ = reply.send((true, false));
                s.questions.pop_front();
            }
            s.state() == ConnState::Connected && s.remote_entries.is_some()
        }, 20, &[&t]);
        let log: Vec<String> = lock(&t.shared).log.iter().map(|l| l.text.clone()).collect();
        assert!(ok, "connects and lists: {log:?}");
        let base = format!("/oftp-reuse-{}", std::process::id());
        t.add(upload_items(&t, &[src.clone()], "/"));
        assert!(wait(|| { let s = lock(&t.shared); s.done.len() + s.failed.len() >= 30 && s.queue.is_empty() }, 60, &[&t]));
        assert!(lock(&t.shared).failed.is_empty(), "{:?}", lock(&t.shared).failed.iter().map(|i| i.state.clone()).collect::<Vec<_>>());
        t.send(Cmd::List(base.clone()));
        assert!(wait(|| { let s = lock(&t.shared); s.remote_dir == base && s.remote_entries.as_ref().is_some_and(|e| e.len() == 30) }, 20, &[&t]), "listing after the uploads");
        let log: Vec<String> = lock(&t.shared).log.iter().map(|l| l.text.clone()).collect();
        assert!(!log.iter().any(|l| l.contains("522")), "no data connection was refused: {log:?}");
        t.delete(vec![(base.clone(), true)]);
        assert!(wait(|| lock(&t.shared).deleted.contains(&base), 30, &[&t]), "cleaned up");
        t.close();
        let _ = std::fs::remove_dir_all(&src);
    }

    /// Delete a big folder while the server goes away for a moment (OSULZER_FTP_TEST_BIGDELETE=host:port:user:pass;
    /// the test script restarts the server during the run). The delete must reconnect and finish.
    #[test]
    fn delete_survives_lost_connection() {
        let Ok(v) = std::env::var("OSULZER_FTP_TEST_BIGDELETE") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let g = globals();
        g.settings.write().unwrap().reconnect_delay_secs = 1;
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected, 20, &[&t]));
        t.delete(vec![("/big".into(), true)]);
        // browsing goes on meanwhile
        t.send(Cmd::List("/b".into()));
        let ok = wait(|| { let s = lock(&t.shared); !s.deleting && s.task.as_ref().is_some_and(|t| t.finished.is_some()) }, 120, &[&t]);
        let log: Vec<String> = lock(&t.shared).log.iter().map(|l| l.text.clone()).collect();
        let task = lock(&t.shared).task.clone().unwrap();
        println!("big delete: {} files, {} folders, finished: {:?}", task.files, task.dirs_removed, task.finished.as_ref().map(|f| f.0.clone()));
        let head = |k: &'static str| crate::i18n::t(k).split('{').next().unwrap_or("").to_string();
        let (cause, speed) = (head("ftp.sess.cause"), head("ftp.sess.speed_event"));
        for l in log.iter().filter(|l| l.contains("unterbrochen") || l.contains(&cause) || l.starts_with(&speed)) {
            println!("  {l}");
        }
        assert!(ok, "finishes");
        assert!(task.finished.as_ref().unwrap().2, "finished without giving up");
        assert!(lock(&t.shared).deleted.contains(&"/big".to_string()));
        t.close();
    }

    /// Two tabs to one server limited to 3 connections: browsing, downloads in both tabs and a
    /// deletion share them; the limit is never passed and everything finishes.
    #[test]
    fn budget_shared_by_browse_transfers_and_delete() {
        let Some(site) = site() else { return };
        if std::env::var("OSULZER_FTP_TEST_BUDGET").is_err() {
            return;
        }
        let g = globals();
        g.settings.write().unwrap().max_connections_per_server = 3;
        let tmp = std::env::temp_dir().join(format!("pftp-budget-{}", std::process::id()));
        let t1 = Tab::open(1, site.clone(), g.clone());
        let t2 = Tab::open(2, site.clone(), g.clone());
        let connected = |t: &Tab| lock(&t.shared).state() == ConnState::Connected;
        assert!(wait(|| connected(&t1) && connected(&t2), 20, &[&t1, &t2]));
        t1.delete(vec![("/big2".into(), true)]);
        t1.send(Cmd::Download { items: vec![("/a".into(), true, 0)], local_dir: tmp.join("t1"), open_after: false });
        t2.send(Cmd::Download { items: vec![("/b".into(), true, 0)], local_dir: tmp.join("t2"), open_after: false });
        let max_used = Arc::new(AtomicU32::new(0));
        let done = || {
            max_used.fetch_max(t1.budget.usage().0, Ordering::SeqCst);
            let s1 = lock(&t1.shared);
            let s2 = lock(&t2.shared);
            !s1.deleting && s1.task.as_ref().is_some_and(|t| t.finished.is_some())
                && s1.queue.is_empty() && s2.queue.is_empty() && s1.done.len() >= 4 && s2.done.len() >= 5
        };
        assert!(wait(done, 120, &[&t1, &t2]), "all work finishes");
        println!("most connections open at once: {} (limit 3)", max_used.load(Ordering::SeqCst));
        assert!(max_used.load(Ordering::SeqCst) <= 3);
        assert!(lock(&t1.shared).failed.is_empty() && lock(&t2.shared).failed.is_empty());
        let task = lock(&t1.shared).task.clone().unwrap();
        println!("delete: {:?}", task.finished.as_ref().map(|f| f.0.clone()));
        for l in lock(&t1.shared).log.iter().filter(|l| l.kind == LogKind::Error) { println!("  ERR {}", l.text); }
        assert!(task.finished.unwrap().2);
        // browsing still answers
        t2.send(Cmd::List("/".into()));
        assert!(wait(|| lock(&t2.shared).remote_dir == "/", 10, &[&t2]));
        t1.close();
        t2.close();
    }

    /// A server set to 10 connections: deleting must not open them all at once. New logins come
    /// at least about a second apart and the number of connections grows slowly.
    #[test]
    fn delete_opens_connections_one_by_one() {
        let Ok(v) = std::env::var("OSULZER_FTP_TEST_RAMP") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site {
            host: p[0].into(),
            port: p[1].parse().unwrap(),
            user: p[2].into(),
            password: p[3].into(),
            max_transfers: 10,
            max_connections: 10,
            ..Default::default()
        };
        let g = globals();
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected, 20, &[&t]));
        let started = Instant::now();
        let logins = std::cell::RefCell::new(Vec::<f64>::new());
        let seen = std::cell::Cell::new(lock(&t.shared).log.len());
        t.delete(vec![("/big".into(), true)]);
        let most = std::cell::Cell::new(0u32);
        let ok = wait(
            || {
                let s = lock(&t.shared);
                for l in s.log.iter().skip(seen.get()) {
                    if l.text.starts_with(crate::i18n::t("ftp.remote.connecting").split('{').next().unwrap_or("")) {
                        logins.borrow_mut().push(started.elapsed().as_secs_f64());
                    }
                }
                seen.set(s.log.len());
                most.set(most.get().max(s.del.workers));
                !s.deleting && s.task.as_ref().is_some_and(|t| t.finished.is_some())
            },
            300,
            &[&t],
        );
        let logins = logins.into_inner();
        let most = most.get();
        let gaps: Vec<f64> = logins.windows(2).map(|w| w[1] - w[0]).collect();
        let task = lock(&t.shared).task.clone().unwrap();
        println!("logins at {:?}", logins.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>());
        println!("most delete connections: {most}, result: {:?}", task.finished.as_ref().map(|f| f.0.clone()));
        assert!(ok, "finishes");
        // logins never overlap: each starts after the previous one is done plus a short pause
        assert!(gaps.iter().all(|g| *g > 0.15), "logins one after another: {gaps:?}");
        assert!(task.finished.unwrap().2);
        t.close();
    }

    /// A file opened for the editor while the queue is busy is fetched at once, not after the queue.
    #[test]
    fn editor_file_jumps_the_queue() {
        let Some(site) = site() else { return };
        let g = globals();
        let tmp = std::env::temp_dir().join(format!("pftp-prio-{}", std::process::id()));
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected, 20, &[&t]));
        // fill the queue: 8 slow downloads (the test server sends 512 KiB/s per connection)
        let mut items = vec![];
        for round in 0..2 {
            for n in 1..=4 {
                items.push(t.new_item(Direction::Download, tmp.join(format!("q{round}/file{n}.bin")), format!("/a/file{n}.bin"), 1_500_000));
            }
        }
        t.add(items);
        assert!(wait(|| lock(&t.shared).active_count(None) >= 2, 20, &[&t]));
        let started = Instant::now();
        let mut it = t.new_item(Direction::Download, tmp.join("edit/readme.txt"), "/b/readme.txt".into(), 6);
        it.edit_after = true;
        it.priority = true;
        t.add(vec![it]);
        assert!(wait(|| !lock(&t.shared).to_edit.is_empty(), 20, &[&t]), "editor file arrives");
        let secs = started.elapsed().as_secs_f64();
        let waiting = lock(&t.shared).queued_count();
        println!("editor file after {secs:.1} s, {waiting} downloads still waiting");
        assert!(waiting >= 3, "it did not wait for the queue");
        assert!(secs < 8.0);
        t.close();
    }

    /// Jobs run one after another: a deletion is running, an upload is added behind it and
    /// moved to the top – the deletion pauses while the upload runs and goes on afterwards.
    #[test]
    fn jobs_run_in_order_and_can_be_moved() {
        let Some(mut site) = site() else { return };
        site.jobs_one_by_one = true;
        let g = globals();
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected, 20, &[&t]));
        let src = std::env::temp_dir().join(format!("pftp-jobs-{}", std::process::id()));
        std::fs::create_dir_all(&src).unwrap();
        for n in 0..4 {
            std::fs::write(src.join(format!("f{n}.txt")), vec![b'x'; 20_000]).unwrap();
        }
        // its own folder to delete: many empty sub-folders (no data to send)
        let base = format!("/jobs-del-{}", std::process::id());
        t.send(Cmd::Mkdir(base.clone()));
        for n in 0..1200 {
            t.send(Cmd::Mkdir(format!("{base}/d{n}")));
        }
        t.send(Cmd::List(base.clone()));
        assert!(wait(|| { let s = lock(&t.shared); s.remote_dir == base && s.remote_entries.as_ref().is_some_and(|e| e.len() == 1200) }, 90, &[&t]), "folders made");
        t.delete(vec![(base.clone(), true)]);
        let deleted = || lock(&t.shared).task.as_ref().map(|t| t.files + t.dirs_removed).unwrap_or(0);
        assert!(wait(|| deleted() > 10, 30, &[&t]), "deletion runs");
        let items = upload_items(&t, &[src.clone()], "/");
        t.add(items);
        let (del_job, up_job) = {
            let s = lock(&t.shared);
            assert_eq!(s.jobs.len(), 2);
            assert_eq!(s.jobs[0].kind, JobKind::Delete, "the deletion came first");
            (s.jobs[0].id, s.jobs[1].id)
        };
        // behind the deletion the upload waits
        std::thread::sleep(Duration::from_millis(300));
        t.schedule();
        assert_eq!(lock(&t.shared).active_count(None), 0, "the upload waits behind the deletion");
        lock(&t.shared).move_job(up_job, JobMove::Top);
        t.schedule();
        // the deletion pauses: its counter stops while the upload runs
        assert!(wait(|| lock(&t.shared).del.workers == 0, 20, &[&t]), "deletion paused");
        let at_pause = deleted();
        assert!(wait(|| !lock(&t.shared).jobs.iter().any(|j| j.id == up_job), 60, &[&t]), "upload job finishes");
        let after_upload = deleted();
        println!("deleted {at_pause} files before the upload, {after_upload} when it ended");
        assert_eq!(at_pause, after_upload, "nothing deleted while the upload ran");
        assert_eq!(lock(&t.shared).done.len(), 4);
        // the deletion goes on by itself, then it is stopped
        assert!(wait(|| deleted() > after_upload, 30, &[&t]), "deletion goes on");
        let _ = del_job;
        assert!(wait(|| lock(&t.shared).jobs.is_empty() && !lock(&t.shared).deleting, 60, &[&t]), "all jobs done");
        assert!(lock(&t.shared).deleted.contains(&base), "the deletion finished");
        t.close();
    }

    #[test]
    fn shared_busy_paths_list_queued_deleting_and_scanned_paths() {
        let mut s = Shared::default();
        s.queue.push(QueueItem::new(1, Direction::Upload, PathBuf::new(), "/up/a.bin".into(), 0));
        s.done.push(QueueItem::new(2, Direction::Upload, PathBuf::new(), "/up/done.bin".into(), 0));
        assert_eq!(s.busy_remote_paths(), vec!["/up/a.bin".to_string()]);
        s.deleting = true;
        s.del_roots = vec!["/old".into()];
        s.scan = Some(Task::new("scan".into()));
        s.scan_roots = vec!["/get".into()];
        let b = s.busy_remote_paths();
        assert!(b.contains(&"/old".to_string()) && b.contains(&"/get".to_string()), "{b:?}");
        s.deleting = false;
        s.scan.as_mut().unwrap().finished = Some((String::new(), Instant::now(), true));
        assert_eq!(s.busy_remote_paths(), vec!["/up/a.bin".to_string()]);
    }

    #[test]
    fn a_name_clashes_whatever_its_case() {
        let e = |n: &str| remote::Entry { name: n.into(), ..Default::default() };
        let there = vec![e("B.TXT"), e("x")];
        assert!(name_taken(&there, "b.txt"));
        assert!(name_taken(&there, "X"));
        assert!(!name_taken(&there, "a.txt"));
    }

    #[test]
    fn a_failed_connection_leaves_no_folder_loading() {
        let site = Site { host: "127.0.0.1".into(), port: 1, user: "x".into(), ..Default::default() };
        let g = globals();
        {
            let mut st = g.settings();
            st.reconnect_count = 0;
            g.set_settings(st);
        }
        let t = Tab::open_idle(1, site, g);
        lock(&t.shared).tree.set_loading("/x");
        t.send(Cmd::ListDirs("/x".into()));
        assert!(wait(|| matches!(lock(&t.shared).state, Some(ConnState::Failed(_))), 30, &[&t]), "the connection fails");
        assert!(!lock(&t.shared).tree.node("/x").is_some_and(|n| n.loading), "still loading");
        t.close();
    }

    fn listed_names(t: &Tab, dir: &str) -> Vec<String> {
        let d = dir.to_string();
        let before = lock(&t.shared).remote_version;
        t.send(Cmd::List(d.clone()));
        assert!(wait(|| { let s = lock(&t.shared); s.remote_version > before && s.remote_dir == d && s.remote_entries.is_some() }, 10, &[t]), "{dir} listed");
        let mut n: Vec<String> = lock(&t.shared).remote_entries.clone().unwrap_or_default().into_iter().map(|e| e.name).collect();
        n.sort();
        n
    }

    fn make_tree(t: &Tab, base: &str, dirs: &[&str], files: &[&str]) {
        for d in dirs {
            t.send(Cmd::Mkdir(format!("{base}/{d}")));
        }
        let src = std::env::temp_dir().join(format!("mv-src-{}-{}", std::process::id(), remote::file_name(base)));
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        let mut items = vec![];
        for f in files {
            let p = src.join(remote::file_name(f));
            std::fs::write(&p, f.as_bytes()).unwrap();
            items.push(QueueItem::new(t.globals.next_item.fetch_add(1, Ordering::SeqCst), Direction::Upload, p, format!("{base}/{f}"), f.len() as u64));
        }
        let n = items.len();
        t.add(items);
        assert!(wait(|| { let s = lock(&t.shared); s.queue.is_empty() && s.done.len() + s.failed.len() >= n }, 30, &[t]), "files uploaded");
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn live_listing_dirs_fills_the_tree_and_leaves_the_list_alone() {
        let Some(site) = site() else { return };
        let t = Tab::open(1, site, globals());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected && lock(&t.shared).remote_entries.is_some(), 20, &[&t]));
        let base = format!("/tree-{}", std::process::id());
        t.send(Cmd::Mkdir(base.clone()));
        t.send(Cmd::Mkdir(format!("{base}/kid")));
        listed_names(&t, "/");
        assert!(lock(&t.shared).tree.node("/").and_then(|n| n.dirs.clone()).is_some_and(|d| d.contains(&base[1..].to_string())), "a listing fills the tree");
        t.send(Cmd::ListDirs(base.clone()));
        assert!(wait(|| lock(&t.shared).tree.node(&base).is_some_and(|n| n.dirs.is_some()), 10, &[&t]), "the folder's sub-folders are read");
        let s = lock(&t.shared);
        assert_eq!(s.tree.node(&base).unwrap().dirs.as_deref(), Some(&["kid".to_string()][..]));
        assert_eq!(s.remote_dir, "/", "the list stays where it was");
        drop(s);
        t.delete(vec![(base.clone(), true)]);
        let _ = wait(|| lock(&t.shared).deleted.iter().any(|d| *d == base), 30, &[&t]);
        t.close();
    }

    #[test]
    fn live_move_puts_entries_into_the_target_and_skips_clashes() {
        let Some(site) = site() else { return };
        let t = Tab::open(1, site, globals());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected && lock(&t.shared).remote_entries.is_some(), 20, &[&t]));
        let base = format!("/mv-{}", std::process::id());
        t.send(Cmd::Mkdir(base.clone()));
        make_tree(&t, &base, &["src", "dst", "src/sub"], &["src/a.txt", "src/b.txt", "dst/B.TXT"]);
        t.send(Cmd::Move { from: vec![format!("{base}/src/a.txt"), format!("{base}/src/b.txt"), format!("{base}/src/sub")], to_dir: format!("{base}/dst") });
        assert!(wait(|| lock(&t.shared).log.iter().any(|l| l.text.contains("b.txt") && l.kind == LogKind::Error), 10, &[&t]), "the clash is logged");
        assert_eq!(listed_names(&t, &format!("{base}/dst")), ["B.TXT", "a.txt", "sub"]);
        assert_eq!(listed_names(&t, &format!("{base}/src")), ["b.txt"]);
        t.delete(vec![(base.clone(), true)]);
        let _ = wait(|| lock(&t.shared).deleted.iter().any(|d| *d == base), 30, &[&t]);
        t.close();
    }

    #[test]
    fn live_move_a_folder_one_level_up() {
        let Some(site) = site() else { return };
        let t = Tab::open(1, site, globals());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected && lock(&t.shared).remote_entries.is_some(), 20, &[&t]));
        let base = format!("/up1-{}", std::process::id());
        t.send(Cmd::Mkdir(base.clone()));
        make_tree(&t, &base, &["p", "p/q", "p/q/r"], &["p/q/r/f.txt"]);
        t.send(Cmd::Move { from: vec![format!("{base}/p/q/r")], to_dir: format!("{base}/p") });
        // the tree knows both folders anew without being asked
        let p = format!("{base}/p");
        let q = format!("{base}/p/q");
        assert!(wait(|| lock(&t.shared).tree.node(&p).and_then(|n| n.dirs.clone()) == Some(vec!["q".into(), "r".into()]), 10, &[&t]), "target not re-read: {:?}", lock(&t.shared).tree.node(&p));
        assert_eq!(lock(&t.shared).tree.node(&q).and_then(|n| n.dirs.clone()), Some(vec![]), "source not re-read");
        assert_eq!(listed_names(&t, &format!("{base}/p")), ["q", "r"]);
        assert!(listed_names(&t, &format!("{base}/p/q")).is_empty());
        assert_eq!(listed_names(&t, &format!("{base}/p/r")), ["f.txt"]);
        t.delete(vec![(base.clone(), true)]);
        let _ = wait(|| lock(&t.shared).deleted.iter().any(|d| *d == base), 30, &[&t]);
        t.close();
    }

    /// A folder with folders in folders: every file at every depth reaches the server.
    #[test]
    fn live_upload_of_nested_folders_sends_every_file() {
        let Some(site) = site() else { return };
        let g = globals();
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected && lock(&t.shared).remote_entries.is_some(), 20, &[&t]));
        let name = format!("nest-{}", std::process::id());
        let src = std::env::temp_dir().join(&name);
        let _ = std::fs::remove_dir_all(&src);
        let files = ["top.txt", "a/a1.txt", "a/b/b1.txt", "a/b/b2.txt", "a/b/c/c1.txt", "x/y/z/deep.txt", "x/y/z2/other.txt"];
        for f in files {
            let p = src.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, f.as_bytes()).unwrap();
        }
        let items = upload_items(&t, &[src.clone()], "/up");
        assert_eq!(items.len(), files.len(), "{:?}", items.iter().map(|i| i.remote.clone()).collect::<Vec<_>>());
        t.add(items);
        assert!(wait(|| { let s = lock(&t.shared); s.queue.is_empty() && s.done.len() + s.failed.len() >= files.len() }, 60, &[&t]), "upload finishes");
        let failed: Vec<_> = lock(&t.shared).failed.iter().map(|i| (i.remote.clone(), i.state.clone())).collect();
        assert!(failed.is_empty(), "failed: {failed:?}");
        for f in files {
            let path = format!("/up/{name}/{f}");
            let (dir, file) = (remote::parent(&path), remote::file_name(&path));
            t.send(Cmd::List(dir.clone()));
            let there = wait(|| { let s = lock(&t.shared); s.remote_dir == dir && s.remote_entries.as_ref().is_some_and(|e| e.iter().any(|x| x.name == file)) }, 10, &[&t]);
            assert!(there, "{path} is missing on the server");
        }
        t.delete(vec![(format!("/up/{name}"), true)]);
        let _ = wait(|| lock(&t.shared).deleted.iter().any(|d| d.ends_with(&name)), 30, &[&t]);
        t.close();
        let _ = std::fs::remove_dir_all(&src);
    }

    /// The default: a deletion and an upload to the same server run at the same time.
    #[test]
    fn delete_and_upload_side_by_side() {
        let Some(site) = site() else { return };
        let g = globals();
        let t = Tab::open(1, site, g.clone());
        assert!(wait(|| lock(&t.shared).state() == ConnState::Connected, 20, &[&t]));
        let src = std::env::temp_dir().join(format!("pftp-side-{}", std::process::id()));
        std::fs::create_dir_all(&src).unwrap();
        for n in 0..4 {
            std::fs::write(src.join(format!("s{n}.txt")), vec![b'y'; 300_000]).unwrap();
        }
        let base = format!("/side-del-{}", std::process::id());
        t.send(Cmd::Mkdir(base.clone()));
        for n in 0..1200 {
            t.send(Cmd::Mkdir(format!("{base}/d{n}")));
        }
        t.send(Cmd::List(base.clone()));
        assert!(wait(|| { let s = lock(&t.shared); s.remote_dir == base && s.remote_entries.as_ref().is_some_and(|e| e.len() == 1200) }, 90, &[&t]), "folders made");
        t.delete(vec![(base.clone(), true)]);
        assert!(wait(|| lock(&t.shared).del.workers > 0, 20, &[&t]), "deletion runs");
        t.add(upload_items(&t, &[src.clone()], "/"));
        let both = std::cell::Cell::new(false);
        let ok = wait(
            || {
                let s = lock(&t.shared);
                // files arrived while the deletion was still going
                if s.deleting && s.del.workers > 0 && (s.active_count(None) > 0 || !s.done.is_empty()) && s.task.as_ref().is_some_and(|t| t.finished.is_none()) {
                    both.set(true);
                }
                s.jobs.is_empty() && !s.deleting
            },
            90,
            &[&t],
        );
        for l in lock(&t.shared).log.iter().filter(|l| l.kind != LogKind::Command && l.kind != LogKind::Reply && !["ftp.sess.listing", "ftp.sess.listed", "ftp.sess.list_failed"].iter().any(|k| l.text.starts_with(crate::i18n::t(k).split('{').next().unwrap_or("")))) {
            println!("  {} {}", l.time, l.text);
        }
        assert!(ok, "both jobs finish");
        assert!(both.get(), "deleting and uploading ran at the same time");
        assert!(lock(&t.shared).deleted.contains(&base));
        assert_eq!(lock(&t.shared).done.len(), 4);
        t.close();
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn a_dropped_transfer_says_which_try_failed() {
        crate::i18n::set_lang(crate::i18n::Lang::En);
        // the first try failed: the second of 16 follows
        let first = retry_note(0, 15);
        assert!(first.contains('2') && first.contains("16") && !first.contains('0'), "{first}");
        assert!(retry_note(14, 15).contains("16 of 16"), "{}", retry_note(14, 15));
        // the last one failed: nothing follows
        assert_eq!(retry_note(15, 15), t("ftp.sess.abort_no_retry"));
    }

    #[test]
    fn the_speed_limit_holds_for_blocks_larger_than_a_second_of_it() {
        let t0 = Instant::now();
        let block = 64 * 1024;
        // 16 KiB/s: a block of 64 KiB is four seconds' worth, the next one waits for both
        let mut paid = None;
        assert_eq!(reserve(&mut paid, t0, block, 16), Duration::from_secs(4));
        assert_eq!(reserve(&mut paid, t0 + Duration::from_secs(4), block, 16), Duration::from_secs(4));
        // two connections at once share the limit
        let mut paid = None;
        assert_eq!(reserve(&mut paid, t0, block, 64), Duration::from_secs(1));
        assert_eq!(reserve(&mut paid, t0, block, 64), Duration::from_secs(2));
        // a pause is not saved up for a burst afterwards
        assert_eq!(reserve(&mut paid, t0 + Duration::from_secs(60), block, 64), Duration::from_secs(1));
        // no single wait is longer than the bound, and the debt beyond it is dropped
        let mut paid = None;
        assert_eq!(reserve(&mut paid, t0, block, 1), MAX_WAIT);
        assert_eq!(reserve(&mut paid, t0 + MAX_WAIT, 1024, 1), Duration::from_secs(1));
    }
}

#[cfg(test)]
mod agent_tests {
    use super::*;

    fn globals() -> Arc<Globals> {
        Globals::new(egui::Context::default(), Settings::default(), &crate::ftp::state::FtpState::default())
    }

    fn agent_item(id: u64, key: &Arc<crate::agent::grant::AgentKey>) -> QueueItem {
        let mut it = QueueItem::new(id, Direction::Upload, PathBuf::from(format!("C:/d/{id}.txt")), format!("/w/{id}.txt"), 1);
        it.agent = Some(key.clone());
        it
    }

    #[test]
    fn a_retry_before_anything_was_sent_still_asks_about_an_existing_target() {
        let g = globals();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let it = QueueItem::new(1, Direction::Upload, PathBuf::from("C:/d/1.txt"), "/w/1.txt".into(), 10);
        lock(&shared).queue.push(it.clone());
        // the connection was dead before the "file exists" question was reached
        requeue_item(&shared, &g, &it, "connection lost", 2);
        let q = lock(&shared).queue[0].clone();
        assert_eq!((q.retries, q.partial, q.force_overwrite), (1, false, false));
        assert!(!q.replaces(), "nothing of ours is there: the setting for existing files decides");
    }

    #[test]
    fn a_retry_after_part_of_the_file_went_over_replaces_that_part() {
        let g = globals();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let it = QueueItem::new(1, Direction::Upload, PathBuf::from("C:/d/1.txt"), "/w/1.txt".into(), 10);
        lock(&shared).queue.push(it.clone());
        lock(&shared).queue[0].transferred = 4;
        requeue_item(&shared, &g, &it, "connection lost", 2);
        let q = lock(&shared).queue[0].clone();
        assert!(q.partial && q.replaces() && !q.force_overwrite);
    }

    #[test]
    fn retry_by_hand_starts_from_scratch() {
        let mut it = QueueItem::new(1, Direction::Upload, PathBuf::from("C:/d/1.txt"), "/w/1.txt".into(), 10);
        it.retries = MAX_REQUEUE;
        it.partial = true;
        it.not_before = Some(Instant::now());
        it.state = ItemState::Failed("x".into());
        it.force_overwrite = true;
        it.reset();
        assert_eq!((it.retries, it.partial, it.not_before.is_none(), it.state.clone()), (0, false, true, ItemState::Queued));
        assert!(it.force_overwrite, "what the person chose for this file stays");
    }

    #[test]
    fn a_queued_file_is_sent_with_the_key_as_it_is_now() {
        use crate::agent::grant::{AgentKey, Right};
        let g = globals();
        let mut full = AgentKey::new(7, "Claude", "tok");
        full.rights = [Right::Read, Right::Upload, Right::Overwrite].into_iter().collect();
        let asked = Arc::new(full);
        // nothing read yet (vault locked): the key the request came with stands
        assert_eq!(g.agent_key_now(&asked).unwrap().id, 7);
        // rights taken away meanwhile: the file goes with what is left
        let mut less = (*asked).clone();
        less.rights = [Right::Read].into_iter().collect();
        g.set_agent_keys(&[less.clone()]);
        assert_eq!(g.agent_key_now(&asked).unwrap().rights, less.rights);
        // switched off, or deleted: refused
        let mut off = less.clone();
        off.enabled = false;
        g.set_agent_keys(&[off]);
        assert!(g.agent_key_now(&asked).is_err());
        g.set_agent_keys(&[]);
        assert!(g.agent_key_now(&asked).is_err());
    }

    #[test]
    fn a_big_agent_job_keeps_every_outcome() {
        use crate::agent::uimode::{job_answer, sort_outcomes, JobWait};
        let g = globals();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let key = Arc::new(crate::agent::grant::AgentKey::new(1, "Claude", "tok"));
        let n = 1500u64;
        lock(&shared).queue.extend((1..=n).map(|id| agent_item(id, &key)));
        // a file of a job nobody waits for any more (stopped before)
        lock(&shared).queue.push(agent_item(9999, &key));
        g.active_transfers.fetch_add(n as u32 + 1, Ordering::SeqCst);
        let mut wait = JobWait::new((1..=n).collect());
        finish_item(&shared, &g, 9999, ItemState::Done);
        for id in 1..=n {
            finish_item(&shared, &g, id, ItemState::Done);
            // the app looks now and then; nothing is lost in between
            if id % 700 == 0 {
                sort_outcomes(std::mem::take(&mut lock(&shared).agent_done), &mut [&mut wait]);
            }
        }
        sort_outcomes(std::mem::take(&mut lock(&shared).agent_done), &mut [&mut wait]);
        assert!(!wait.open(lock(&shared).queue.iter().map(|i| i.id)));
        let v = job_answer(false, wait.items.len(), &wait.outcomes).unwrap();
        assert_eq!(v.as_array().unwrap().len(), n as usize);
        assert!(lock(&shared).agent_done.is_empty(), "outcomes nobody waits for are dropped");
    }

    #[test]
    fn a_cancelled_agent_file_counts_as_stopped() {
        let g = globals();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let key = Arc::new(crate::agent::grant::AgentKey::new(1, "Claude", "tok"));
        let it = agent_item(1, &key);
        it.cancel.store(true, Ordering::SeqCst);
        lock(&shared).queue.push(it);
        g.active_transfers.fetch_add(1, Ordering::SeqCst);
        finish_item(&shared, &g, 1, ItemState::Failed(t("ftp.sess.cancelled").into()));
        assert!(lock(&shared).agent_done[0].1.cancelled);
    }

    #[test]
    fn transfer_workers_giving_up_are_noted() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        give_up(&shared, "too many connections");
        let s = lock(&shared);
        assert!(s.paused);
        assert_eq!(s.gave_up.as_deref(), Some("too many connections"));
    }

    fn entry(is_dir: bool, is_link: bool) -> Entry {
        Entry { name: "a.txt".into(), is_dir, is_link, size: 3, ..Default::default() }
    }

    #[test]
    fn agent_uploads_never_ask_about_an_existing_target() {
        // free: sent; there and no overwrite: skipped (reported, never asked)
        assert_eq!(agent_target_rule(None, false, "/w/a.txt"), Ok(true));
        assert_eq!(agent_target_rule(Some(&entry(false, false)), false, "/w/a.txt"), Ok(false));
        assert_eq!(agent_target_rule(Some(&entry(false, false)), true, "/w/a.txt"), Ok(true));
        // never written through a link, never over a folder, even with overwrite
        assert!(agent_target_rule(Some(&entry(false, true)), true, "/w/a.txt").is_err());
        assert!(agent_target_rule(Some(&entry(true, false)), true, "/w/a.txt").is_err());
    }

    #[test]
    fn finished_agent_items_are_reported() {
        let g = Globals::new(egui::Context::default(), Settings::default(), &crate::ftp::state::FtpState::default());
        let shared = Arc::new(Mutex::new(Shared::default()));
        let key = Arc::new(crate::agent::grant::AgentKey::new(1, "Claude", "tok"));
        let mut it = QueueItem::new(5, Direction::Upload, PathBuf::from("C:/d/a.txt"), "/w/a.txt".into(), 3);
        it.agent = Some(key);
        let mut person = QueueItem::new(6, Direction::Upload, PathBuf::from("C:/d/b.txt"), "/w/b.txt".into(), 3);
        person.agent = None;
        lock(&shared).queue.extend([it, person]);
        g.active_transfers.fetch_add(2, Ordering::SeqCst);
        finish_item(&shared, &g, 5, ItemState::Skipped);
        finish_item(&shared, &g, 6, ItemState::Done);
        let s = lock(&shared);
        assert_eq!(s.agent_done.len(), 1);
        assert_eq!((s.agent_done[0].0, s.agent_done[0].1.state.clone()), (5, ItemState::Skipped));
    }
}

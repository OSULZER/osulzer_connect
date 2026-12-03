//! The connection pool of one server (user@host:port), shared by all tabs to it.
//!
//! * A hard limit for all connections together (a per-site "Limit number of
//!   simultaneous connections"); browsing goes first, transfers and deletion share the rest.
//! * Open connections are kept and handed on (idle pool) instead of logging in again per job;
//!   idle ones are checked with a keep-alive and closed after a while.
//! * New logins happen one at a time: the next starts only after the previous one is logged
//!   in, plus 200–500 ms (1–2 s shortly after the server dropped a connection).
//! * Adaptive limit: every dropped/refused connection lowers the limit by one; each calm minute
//!   raises it by one again, up to the configured limit.
//! * Backoff with jitter for retries (1 s, 2 s, 4 s … 30 s plus up to a second).
//! * Two paces: one between the files of transfers, one between delete commands. A drop while
//!   something is being deleted slows the deletion down (that is what floods the server with
//!   commands), otherwise the transfers. Each pause doubles per drop.
//! * What it learned (limit, pauses, measured speed) is kept per server (`Learned`) and is where
//!   the next session starts.

use crate::i18n::{t, tf};
use crate::ftp::model::Learned;
use crate::ftp::remote::Client;
use crate::ftp::session::lock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct St {
    /// 0 = no limit.
    cap: u32,
    /// Lowered limit after drops (grows back while the server is calm).
    adaptive: Option<u32>,
    adaptive_at: Option<Instant>,
    used: u32,
    /// Of those, browsing connections (they do not count against a lowered limit).
    browse_used: u32,
    /// Browsing (and priority) connections waiting for a permit: workers let them go first.
    browse_waiting: u32,
    /// Learned (this or an earlier session): the server took this many without dropping.
    /// Growing above it takes five calm minutes instead of one.
    safe: Option<u32>,
    /// The limit is a built-in default, not the person's or the server's: it holds for the
    /// working connections only, open tabs come on top (else three tabs would use it up and
    /// nothing could ever be transferred).
    browse_on_top: bool,
}

impl St {
    /// The connections the limit counts.
    fn counted(&self) -> u32 {
        if self.browse_on_top { self.used - self.browse_used.min(self.used) } else { self.used }
    }
}

struct Pace {
    delay_ms: u64,
    floor_ms: u64,
    calm: u32,
    next: Instant,
    last_slow: Option<Instant>,
    /// Learned: the server dropped us at this pace, so never go faster than it plus 25 %
    /// (forgotten bit by bit after long calm phases).
    learned_ms: u64,
    /// First pause after a drop, and the longest.
    start_ms: u64,
    max_ms: u64,
}

impl Pace {
    fn new(start_ms: u64, max_ms: u64) -> Pace {
        Pace { delay_ms: 0, floor_ms: 0, calm: 0, next: Instant::now(), last_slow: None, learned_ms: 0, start_ms, max_ms }
    }
}

/// Which pace a wait belongs to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PaceKind {
    /// Between the files of transfers.
    Transfer,
    /// Between delete commands (DELE, RMD, listing a folder to delete).
    Delete,
}

impl PaceKind {
    fn between(self) -> &'static str {
        match self {
            PaceKind::Transfer => t("ftp.pool.between_files"),
            PaceKind::Delete => t("ftp.pool.between_deletes"),
        }
    }
}

#[derive(Default)]
struct Stats {
    down_bytes: u64,
    down_secs: f64,
    down_files: u64,
    up_bytes: u64,
    up_secs: f64,
    up_files: u64,
    best_bps: f64,
    /// Bytes finished since `window_at`, for the total speed over all connections.
    window_at: Option<Instant>,
    window_bytes: u64,
}

/// Longest pause between the files of a transfer: files themselves are the heavy part, so a
/// longer pause would only waste time.
pub const MAX_TRANSFER_PACE_MS: u64 = 250;

struct Idle {
    client: Client,
    permit: Permit,
    kind: String,
    since: Instant,
}

pub struct Budget {
    st: Mutex<St>,
    cv: Condvar,
    pace: Mutex<Pace>,
    dpace: Mutex<Pace>,
    /// Delete connections working now (a drop then slows the deletion, not the transfers).
    deleting: AtomicU32,
    stats: Mutex<Stats>,
    /// Something learned changed since the profile was last saved.
    dirty: AtomicBool,
    last_drop: Mutex<Option<Instant>>,
    drops_total: AtomicU64,
    /// Held while one connection logs in: logins never overlap.
    login: Mutex<()>,
    idle: Mutex<Vec<Idle>>,
    /// Speed changes, numbered, so every tab to this server can show them in its log.
    events: Mutex<(u64, std::collections::VecDeque<(u64, String)>)>,
}

/// One open connection's share of the limit; given back when dropped. `.1`: browsing.
pub struct Permit(Arc<Budget>, bool);

impl Permit {
    /// The connection changes hands between browsing and a worker.
    fn set_browse(&mut self, browse: bool) {
        if self.1 != browse {
            let mut s = lock(&self.0.st);
            if browse {
                s.browse_used += 1;
            } else {
                s.browse_used = s.browse_used.saturating_sub(1);
            }
            self.1 = browse;
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut s = lock(&self.0.st);
        s.used = s.used.saturating_sub(1);
        if self.1 {
            s.browse_used = s.browse_used.saturating_sub(1);
        }
        drop(s);
        self.0.cv.notify_all();
    }
}

pub const MAX_PACE_MS: u64 = 2000;
/// Idle connections are checked with a keep-alive after this long, closed after IDLE_MAX.
const IDLE_CHECK: Duration = Duration::from_secs(20);
const IDLE_MAX: Duration = Duration::from_secs(60);

/// A pseudo-random number in 0..n (time based; enough for jitter).
pub fn jitter(n: u64) -> u64 {
    static SEED: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    let mut x = SEED.fetch_add(t | 1, Ordering::Relaxed) ^ t;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    if n == 0 { 0 } else { x % n }
}

/// Wait before retry number `n` (1, 2, 3 …): 1 s, 2 s, 4 s … at most 30 s, plus 0–1 s at random.
pub fn backoff(n: u32) -> Duration {
    let base = 1u64 << n.saturating_sub(1).min(5);
    Duration::from_millis(base.min(30) * 1000 + jitter(1000))
}

/// Closes a connection without making the caller wait for the server.
fn close_later(mut c: Client) {
    let _ = std::thread::Builder::new().name("close".into()).spawn(move || c.quit());
}

impl Budget {
    pub fn new(cap: u32) -> Arc<Budget> {
        Arc::new(Budget {
            st: Mutex::new(St { cap, used: 0, browse_used: 0, browse_waiting: 0, adaptive: None, adaptive_at: None, safe: None, browse_on_top: false }),
            cv: Condvar::new(),
            pace: Mutex::new(Pace::new(30, MAX_TRANSFER_PACE_MS)),
            dpace: Mutex::new(Pace::new(50, MAX_PACE_MS)),
            deleting: AtomicU32::new(0),
            stats: Mutex::new(Stats::default()),
            dirty: AtomicBool::new(false),
            last_drop: Mutex::new(None),
            drops_total: AtomicU64::new(0),
            login: Mutex::new(()),
            idle: Mutex::new(Vec::new()),
            events: Mutex::new((0, std::collections::VecDeque::new())),
        })
    }

    /// See `St::browse_on_top`.
    pub fn browse_on_top(&self, on: bool) {
        let mut s = lock(&self.st);
        if s.browse_on_top != on {
            s.browse_on_top = on;
            drop(s);
            self.cv.notify_all();
        }
    }

    pub fn set_cap(&self, cap: u32) {
        let mut s = lock(&self.st);
        if s.cap != cap {
            s.cap = cap;
            drop(s);
            self.cv.notify_all();
        }
    }

    /// (open connections, limit in force; 0 = none)
    #[cfg(test)]
    pub fn usage(&self) -> (u32, u32) {
        let mut s = lock(&self.st);
        let eff = self.effective(&mut s);
        (s.used, eff)
    }

    /// (open, limit in force now, configured limit)
    pub fn usage_detail(&self) -> (u32, u32, u32) {
        let mut s = lock(&self.st);
        let eff = self.effective(&mut s);
        (s.used, eff, s.cap)
    }

    fn push_event(&self, text: String) {
        let mut e = lock(&self.events);
        e.0 += 1;
        let n = e.0;
        e.1.push_back((n, text));
        while e.1.len() > 50 {
            e.1.pop_front();
        }
    }

    /// Speed changes after `seen` (returns them and the newest number).
    pub fn events_since(&self, seen: u64) -> (Vec<String>, u64) {
        let e = lock(&self.events);
        (e.1.iter().filter(|(n, _)| *n > seen).map(|(_, t)| t.clone()).collect(), e.0)
    }

    /// The speed in force, in words: connections and pauses.
    /// The server dropped us and we run slower than configured (fewer connections or pauses).
    pub fn is_throttled(&self) -> bool {
        let adaptive = lock(&self.st).adaptive.is_some();
        adaptive || [PaceKind::Transfer, PaceKind::Delete].into_iter().any(|k| self.pace_ms(k) > 0)
    }

    pub fn speed_describe(&self) -> String {
        let mut s = lock(&self.st);
        let eff = self.effective(&mut s);
        let adaptive = s.adaptive.is_some();
        drop(s);
        let conns = if eff == 0 { t("ftp.pool.conns_any").to_string() } else { tf("ftp.pool.conns_max", &[("n", &eff)]) };
        let mut pauses = vec![];
        for k in [PaceKind::Transfer, PaceKind::Delete] {
            let d = self.pace_ms(k);
            if d > 0 {
                pauses.push(tf("ftp.pool.pause_between", &[("ms", &d), ("between", &k.between())]));
            }
        }
        if adaptive || !pauses.is_empty() {
            let pace = if pauses.is_empty() { t("ftp.pool.no_pause").to_string() } else { tf("ftp.pool.pause_list", &[("list", &pauses.join(", "))]) };
            tf("ftp.pool.throttled", &[("conns", &conns), ("pace", &pace)])
        } else {
            tf("ftp.pool.full_speed_conns", &[("conns", &conns)])
        }
    }

    // ----------------------------------------------------------------- learned profile

    /// Starts from what an earlier session learned about this server.
    pub fn apply_learned(&self, l: &Learned) {
        {
            let mut s = lock(&self.st);
            if let Some(lim) = l.limit {
                let lim = lim.max(1);
                if s.cap == 0 || lim < s.cap {
                    s.adaptive = Some(lim);
                    s.safe = Some(lim);
                    s.adaptive_at = Some(Instant::now());
                }
            }
        }
        for (k, pause, learned) in [(PaceKind::Transfer, l.transfer_pause_ms, l.transfer_learned_ms), (PaceKind::Delete, l.delete_pause_ms, l.delete_learned_ms)] {
            let mut p = lock(self.pace_of(k));
            p.learned_ms = learned.min(p.max_ms);
            p.delay_ms = p.delay_ms.max(pause.max(learned).min(p.max_ms));
            // count as slowed down just now: the pause relaxes only after a calm phase
            if p.delay_ms > 0 {
                p.last_slow = Some(Instant::now());
            }
        }
        let mut st = lock(&self.stats);
        st.down_bytes = l.down_bytes;
        st.down_secs = l.down_secs;
        st.down_files = l.down_files;
        st.up_bytes = l.up_bytes;
        st.up_secs = l.up_secs;
        st.up_files = l.up_files;
        st.best_bps = l.best_bps;
        self.drops_total.store(l.drops, Ordering::Relaxed);
    }

    /// What it knows now, to keep for the next session.
    pub fn learned(&self) -> Learned {
        let limit = lock(&self.st).adaptive;
        let (tp, tl) = {
            let p = lock(&self.pace);
            (p.delay_ms, p.learned_ms)
        };
        let (dp, dl) = {
            let p = lock(&self.dpace);
            // the pause from the settings is not something learned
            (if p.delay_ms > p.floor_ms { p.delay_ms } else { 0 }, p.learned_ms)
        };
        let st = lock(&self.stats);
        Learned {
            limit,
            transfer_pause_ms: tp,
            transfer_learned_ms: tl,
            delete_pause_ms: dp,
            delete_learned_ms: dl,
            drops: self.drops_total(),
            down_bytes: st.down_bytes,
            down_secs: st.down_secs,
            down_files: st.down_files,
            up_bytes: st.up_bytes,
            up_secs: st.up_secs,
            up_files: st.up_files,
            best_bps: st.best_bps,
            updated: chrono::Local::now().timestamp(),
        }
    }

    /// True once after something learned changed (for saving the profile).
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::Relaxed)
    }

    /// Forget everything learned: full speed again, measured from scratch.
    #[cfg(test)]
    pub fn reset_learned(&self) {
        {
            let mut s = lock(&self.st);
            s.adaptive = None;
            s.adaptive_at = None;
            s.safe = None;
        }
        for k in [PaceKind::Transfer, PaceKind::Delete] {
            let mut p = lock(self.pace_of(k));
            p.delay_ms = p.floor_ms;
            p.learned_ms = 0;
            p.calm = 0;
            p.last_slow = None;
        }
        *lock(&self.stats) = Stats::default();
        *lock(&self.last_drop) = None;
        self.drops_total.store(0, Ordering::Relaxed);
        self.dirty.store(false, Ordering::Relaxed);
        self.cv.notify_all();
        self.push_event(t("ftp.pool.reset").into());
    }

    /// A file went through: `bytes` in `secs` on one connection.
    pub fn note_transfer(&self, upload: bool, bytes: u64, secs: f64) {
        let mut st = lock(&self.stats);
        if upload {
            st.up_bytes += bytes;
            st.up_secs += secs;
            st.up_files += 1;
        } else {
            st.down_bytes += bytes;
            st.down_secs += secs;
            st.down_files += 1;
        }
        // total speed over all connections: bytes finished within a few seconds
        let now = Instant::now();
        match st.window_at {
            Some(at) if now.duration_since(at) >= Duration::from_secs(5) => {
                let bps = (st.window_bytes + bytes) as f64 / now.duration_since(at).as_secs_f64();
                if bps > st.best_bps {
                    st.best_bps = bps;
                }
                st.window_at = Some(now);
                st.window_bytes = 0;
            }
            Some(_) => st.window_bytes += bytes,
            None => {
                st.window_at = Some(now);
                st.window_bytes = 0;
            }
        }
        self.dirty.store(true, Ordering::Relaxed);
    }

    /// A delete connection starts / ends working.
    pub fn delete_started(&self) {
        self.deleting.fetch_add(1, Ordering::Relaxed);
    }
    pub fn delete_ended(&self) {
        let _ = self.deleting.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_sub(1)));
    }

    pub fn idle_count(&self) -> usize {
        lock(&self.idle).len()
    }

    /// The limit in force (0 = none): the configured one, or the lowered one after drops, which
    /// grows by one for every minute without trouble.
    fn effective(&self, s: &mut St) -> u32 {
        if let Some(a) = s.adaptive {
            // above what the server is known to take, it only grows after five calm minutes
            let (step, words) = if s.safe.is_some_and(|safe| a >= safe) { (300, t("ftp.pool.five_minutes")) } else { (60, t("ftp.pool.one_minute")) };
            let step = Duration::from_secs(step);
            if self.calm_for() > step && s.adaptive_at.is_none_or(|t| t.elapsed() > step) {
                let next = a + 1;
                s.adaptive_at = Some(Instant::now());
                if (s.cap > 0 && next >= s.cap) || (s.cap == 0 && next > 12) {
                    s.adaptive = None;
                    s.safe = None;
                    self.push_event(tf("ftp.pool.faster_full", &[("calm", &words)]));
                } else {
                    s.adaptive = Some(next);
                    self.push_event(tf("ftp.pool.faster_to", &[("calm", &words), ("n", &next)]));
                }
                self.dirty.store(true, Ordering::Relaxed);
                self.cv.notify_all();
            }
        }
        match (s.adaptive, s.cap) {
            (Some(a), 0) => a,
            (Some(a), c) => a.min(c),
            (None, c) => c,
        }
    }

    fn can_take(&self, s: &mut St, browse: bool) -> bool {
        let eff = self.effective(s);
        let hard_ok = s.cap == 0 || s.counted() < s.cap;
        if browse {
            // browsing only has to respect the configured limit
            return hard_ok || s.browse_on_top;
        }
        // workers: the lowered limit counts their connections (browsing comes on top)
        let workers = s.used - s.browse_used.min(s.used);
        let soft_ok = match s.adaptive {
            Some(_) => workers < eff.max(1),
            None => eff == 0 || s.counted() < eff,
        };
        hard_ok && soft_ok && s.browse_waiting == 0
    }

    /// The server dropped or refused a connection (421, reset, aborted handshake): lower the
    /// limit for this server by one (at least 1). Returns the limit now in force.
    ///
    /// Only while at least two connections work side by side: a server that cannot be reached,
    /// or a lone connection that broke (after sleep, a network change), says nothing about how
    /// many connections the server allows, and must not hold the next transfers to one.
    pub fn note_drop(&self) -> u32 {
        {
            let mut s = lock(&self.st);
            if s.used - s.browse_used.min(s.used) < 2 {
                return self.effective(&mut s);
            }
        }
        *lock(&self.last_drop) = Some(Instant::now());
        self.drops_total.fetch_add(1, Ordering::Relaxed);
        let mut s = lock(&self.st);
        // counted in working connections (browsing is not limited by this)
        let base = match s.adaptive {
            Some(a) => a,
            None => {
                let open = (s.used - s.browse_used.min(s.used)).max(1);
                if s.cap > 0 { open.min(s.cap) } else { open }
            }
        };
        let before = base;
        s.adaptive = Some(base.saturating_sub(1).max(1));
        s.safe = s.adaptive;
        s.adaptive_at = Some(Instant::now());
        let eff = self.effective(&mut s);
        drop(s);
        self.dirty.store(true, Ordering::Relaxed);
        // while something is deleted, its stream of commands is what the server objects to:
        // the deletion slows down, the transfers keep their pace
        let kind = if self.deleting.load(Ordering::Relaxed) > 0 { PaceKind::Delete } else { PaceKind::Transfer };
        let paced = self.pace_slow_down(kind);
        // fewer connections now: idle ones above the limit go
        self.trim_idle();
        let pace_txt = match paced {
            Some(ms) => {
                let learned = self.learned_ms(kind);
                let what = match kind {
                    PaceKind::Delete => {
                        let known = if learned > 0 { tf("ftp.pool.learned_deletes", &[("n", &(1000 / learned))]) } else { String::new() };
                        tf("ftp.pool.pause_deletes", &[("ms", &ms), ("known", &known)])
                    }
                    PaceKind::Transfer => tf("ftp.pool.pause_files", &[("ms", &ms)]),
                };
                format!(", {what}")
            }
            None => String::new(),
        };
        if eff < before || paced.is_some() {
            self.push_event(tf("ftp.pool.slower", &[("n", &eff), ("pace", &pace_txt)]));
        }
        eff
    }

    pub fn drops_total(&self) -> u64 {
        self.drops_total.load(Ordering::Relaxed)
    }

    /// How long since the server last dropped a connection.
    pub fn calm_for(&self) -> Duration {
        lock(&self.last_drop).map(|t| t.elapsed()).unwrap_or(Duration::from_secs(3600))
    }

    /// Runs one login: never two at once to this server, and the next only after this one is
    /// done plus 200–500 ms (1–2 s for two minutes after a drop).
    pub fn with_login<T>(&self, f: impl FnOnce() -> T) -> T {
        let _turn = lock(&self.login);
        let r = f();
        let pause = if self.calm_for() < Duration::from_secs(120) { 1000 + jitter(1000) } else { 200 + jitter(300) };
        std::thread::sleep(Duration::from_millis(pause));
        r
    }

    /// A permit if one is free right now (an idle connection of another kind may be closed for it).
    pub fn try_acquire(self: &Arc<Self>, browse: bool) -> Option<Permit> {
        for _ in 0..2 {
            {
                let mut s = lock(&self.st);
                if self.can_take(&mut s, browse) {
                    s.used += 1;
                    if browse {
                        s.browse_used += 1;
                    }
                    return Some(Permit(self.clone(), browse));
                }
            }
            if !self.evict_one() {
                break;
            }
        }
        None
    }

    /// Waits for a permit; `stop` ends the wait (returns None). Idle connections are closed to
    /// make room, so parked connections never block a job.
    pub fn acquire(self: &Arc<Self>, browse: bool, stop: &dyn Fn() -> bool) -> Option<Permit> {
        if browse {
            lock(&self.st).browse_waiting += 1;
        }
        let done = |this: &Self| {
            if browse {
                lock(&this.st).browse_waiting -= 1;
            }
        };
        loop {
            {
                let mut s = lock(&self.st);
                // ignore our own waiting flag when checking
                if browse {
                    s.browse_waiting -= 1;
                }
                let ok = self.can_take(&mut s, browse);
                if browse {
                    s.browse_waiting += 1;
                }
                if ok {
                    s.used += 1;
                    if browse {
                        s.browse_used += 1;
                    }
                    drop(s);
                    done(self);
                    return Some(Permit(self.clone(), browse));
                }
            }
            if self.evict_one() {
                continue;
            }
            if stop() {
                done(self);
                return None;
            }
            let s = lock(&self.st);
            let _ = self.cv.wait_timeout(s, Duration::from_millis(250));
        }
    }

    /// A worker should give its connection back: browsing waits for one, or the limit went down.
    pub fn should_yield(&self) -> bool {
        let mut s = lock(&self.st);
        let eff = self.effective(&mut s);
        let workers = s.used - s.browse_used.min(s.used);
        let over = match s.adaptive {
            Some(_) => workers > eff.max(1),
            None => eff > 0 && s.counted() > eff,
        };
        s.browse_waiting > 0 || over
    }

    fn should_yield_ignoring_waiters(&self) -> bool {
        let mut s = lock(&self.st);
        let eff = self.effective(&mut s);
        let workers = s.used - s.browse_used.min(s.used);
        match s.adaptive {
            Some(_) => workers > eff.max(1),
            None => eff > 0 && s.counted() > eff,
        }
    }

    // ----------------------------------------------------------------- idle pool

    /// An open, logged-in connection of this kind, if one is parked (checked first when it
    /// has been idle a while).
    pub fn take_idle(&self, kind: &str, browse: bool) -> Option<(Client, Permit)> {
        loop {
            let found = {
                let mut v = lock(&self.idle);
                v.iter().position(|i| i.kind == kind).map(|p| v.remove(p))
            };
            let mut idle = found?;
            if idle.since.elapsed() > IDLE_MAX {
                close_later(idle.client);
                continue;
            }
            if idle.since.elapsed() > IDLE_CHECK && idle.client.keepalive().is_err() {
                continue; // gone stale: drop it (and its permit) and look again
            }
            let mut permit = idle.permit;
            permit.set_browse(browse);
            return Some((idle.client, permit));
        }
    }

    /// Parks a healthy connection for the next job (or closes it if the limit went down).
    pub fn put_idle(&self, client: Client, permit: Permit, kind: &str) {
        if self.should_yield_ignoring_waiters() {
            close_later(client);
            drop(permit);
            return;
        }
        lock(&self.idle).push(Idle { client, permit, kind: kind.to_string(), since: Instant::now() });
        self.cv.notify_all();
    }

    /// Closes idle connections that waited too long.
    pub fn prune_idle(&self) {
        let old: Vec<Idle> = {
            let mut v = lock(&self.idle);
            let (old, keep): (Vec<Idle>, Vec<Idle>) = v.drain(..).partition(|i| i.since.elapsed() > IDLE_MAX);
            *v = keep;
            old
        };
        for i in old {
            close_later(i.client);
        }
    }

    /// Closes idle connections while more are open than the limit allows.
    fn trim_idle(&self) {
        loop {
            if !self.should_yield_ignoring_waiters() || !self.evict_one() {
                break;
            }
        }
    }

    /// Closes the oldest idle connection (frees its permit). False if none is parked.
    fn evict_one(&self) -> bool {
        let victim = {
            let mut v = lock(&self.idle);
            if v.is_empty() {
                None
            } else {
                Some(v.remove(0))
            }
        };
        match victim {
            Some(i) => {
                close_later(i.client);
                drop(i.permit);
                true
            }
            None => false,
        }
    }

    /// Closes every parked connection (the tabs to this server are gone).
    pub fn close_idle(&self) {
        while self.evict_one() {}
    }

    // ----------------------------------------------------------------- pace

    fn pace_of(&self, k: PaceKind) -> &Mutex<Pace> {
        match k {
            PaceKind::Transfer => &self.pace,
            PaceKind::Delete => &self.dpace,
        }
    }

    /// The least pause between delete commands (from the settings).
    pub fn set_min_pace(&self, ms: u64) {
        let mut p = lock(&self.dpace);
        if p.floor_ms != ms {
            let old = p.floor_ms;
            p.floor_ms = ms;
            if p.delay_ms < ms || p.delay_ms == old {
                p.delay_ms = ms.max(p.learned_ms);
            }
        }
    }

    /// Before a command of a long job (`kind` says which): keeps all connections to this
    /// server together under its pace.
    pub fn pace_wait(&self, kind: PaceKind) {
        let calm = self.calm_for();
        let wait = {
            let mut p = lock(self.pace_of(kind));
            if p.delay_ms == 0 {
                return;
            }
            // five calm minutes: what was learned is forgotten bit by bit (halved)
            if calm > Duration::from_secs(300) && p.learned_ms > 0 && p.last_slow.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
                p.learned_ms = if p.learned_ms / 2 < 20 { 0 } else { p.learned_ms / 2 };
                self.dirty.store(true, Ordering::Relaxed);
            }
            // 45 s without a drop: halve the pause (not below the setting or what was learned)
            let lowest = p.floor_ms.max(p.learned_ms);
            if calm > Duration::from_secs(45) && p.last_slow.is_none_or(|t| t.elapsed() > Duration::from_secs(45)) && p.delay_ms > lowest {
                let half = p.delay_ms / 2;
                let new = if half < p.start_ms { lowest } else { half.max(lowest) };
                p.delay_ms = new;
                p.last_slow = Some(Instant::now());
                let between = kind.between();
                let txt = if new == 0 { tf("ftp.pool.calm_no_pause", &[("between", &between)]) } else { tf("ftp.pool.calm_shorter", &[("between", &between), ("ms", &new)]) };
                drop(p);
                self.dirty.store(true, Ordering::Relaxed);
                self.push_event(txt);
                p = lock(self.pace_of(kind));
                if p.delay_ms == 0 {
                    return;
                }
            }
            let now = Instant::now();
            let at = p.next.max(now);
            p.next = at + Duration::from_millis(p.delay_ms);
            at - now
        };
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }

    /// A command went through: after 200 calm ones a little faster (10 %), but never below
    /// what the server showed it can take.
    pub fn pace_ok(&self, kind: PaceKind) {
        let mut p = lock(self.pace_of(kind));
        p.calm += 1;
        let lowest = p.floor_ms.max(p.learned_ms);
        if p.calm >= 200 && p.delay_ms > lowest {
            p.delay_ms = (p.delay_ms * 9 / 10).max(lowest);
            p.calm = 0;
            self.dirty.store(true, Ordering::Relaxed);
        }
    }

    /// The pace the server is known to drop us at (0 = none learned).
    pub fn learned_ms(&self, kind: PaceKind) -> u64 {
        lock(self.pace_of(kind)).learned_ms
    }

    /// The server dropped a connection: double the pause (once per 3 s; the first is 30 ms
    /// between files, 50 ms between delete commands; at most 250 ms resp. 2 s).
    pub fn pace_slow_down(&self, kind: PaceKind) -> Option<u64> {
        let mut p = lock(self.pace_of(kind));
        if p.last_slow.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return None;
        }
        p.last_slow = Some(Instant::now());
        let max = p.max_ms;
        // remember: at this pace the server dropped us – stay 25 % below it from now on
        if p.delay_ms > 0 {
            p.learned_ms = p.learned_ms.max(p.delay_ms * 5 / 4).min(max);
        }
        let doubled = if p.delay_ms < p.start_ms { p.start_ms } else { (p.delay_ms * 2).min(max) };
        p.delay_ms = doubled.max(p.learned_ms).max(p.floor_ms);
        p.calm = 0;
        Some(p.delay_ms)
    }

    pub fn pace_ms(&self, kind: PaceKind) -> u64 {
        lock(self.pace_of(kind)).delay_ms
    }

    pub fn pace_describe(&self, kind: PaceKind) -> String {
        let d = self.pace_ms(kind);
        if d == 0 {
            t("ftp.pool.full_speed").into()
        } else {
            tf("ftp.pool.slowed", &[("ms", &d), ("rate", &(1000 / d.max(1)))])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_limits_and_browse_goes_first() {
        let b = Budget::new(2);
        let p1 = b.try_acquire(false).unwrap();
        let _p2 = b.try_acquire(false).unwrap();
        assert!(b.try_acquire(false).is_none());
        assert_eq!(b.usage(), (2, 2));
        drop(p1);
        assert!(b.try_acquire(true).is_some());
        // unlimited
        let u = Budget::new(0);
        let v: Vec<_> = (0..20).filter_map(|_| u.try_acquire(false)).collect();
        assert_eq!(v.len(), 20);
    }

    #[test]
    fn drops_lower_the_limit_one_by_one() {
        let b = Budget::new(5);
        let p: Vec<_> = (0..5).filter_map(|_| b.try_acquire(false)).collect();
        assert_eq!(p.len(), 5);
        assert_eq!(b.note_drop(), 4);
        assert_eq!(b.note_drop(), 3);
        assert!(b.should_yield());
        for _ in 0..5 {
            b.note_drop();
        }
        assert_eq!(b.usage().1, 1);
    }

    #[test]
    fn a_failure_without_connections_working_side_by_side_teaches_nothing() {
        // the server cannot be reached at all, or the one idle connection broke after sleep:
        // that says nothing about how many connections the server allows
        let b = Budget::new(5);
        b.note_drop();
        let _browse = b.try_acquire(true);
        b.note_drop();
        let _one = b.try_acquire(false);
        b.note_drop();
        assert!(!b.is_throttled());
        assert_eq!(b.learned().limit, None);
        assert_eq!(b.pace_ms(PaceKind::Transfer), 0);
        assert!(!b.take_dirty(), "nothing to save for the next start");
        // two working at once and one is dropped: that is the server's limit showing
        let _two = b.try_acquire(false);
        assert_eq!(b.note_drop(), 1);
        assert!(b.is_throttled());
    }

    #[test]
    fn open_tabs_do_not_use_up_a_built_in_limit() {
        // SFTP gets three connections by default; three tabs to the server must still transfer
        let b = Budget::new(3);
        b.browse_on_top(true);
        let tabs: Vec<_> = (0..4).filter_map(|_| b.try_acquire(true)).collect();
        assert_eq!(tabs.len(), 4, "a fourth tab connects too");
        let workers: Vec<_> = (0..5).filter_map(|_| b.try_acquire(false)).collect();
        assert_eq!(workers.len(), 3);
        assert!(!b.should_yield());
        // a limit the person set, or the server's own, counts every connection
        let b = Budget::new(3);
        let tabs: Vec<_> = (0..4).filter_map(|_| b.try_acquire(true)).collect();
        assert_eq!(tabs.len(), 3);
        assert!(b.try_acquire(false).is_none());
    }

    #[test]
    fn slowing_down_is_reported() {
        let _g = crate::i18n::TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let b = Budget::new(4);
        let _p: Vec<_> = (0..3).filter_map(|_| b.try_acquire(false)).collect();
        b.note_drop();
        let (ev, n) = b.events_since(0);
        assert_eq!(n, 1);
        let slower = tf("ftp.pool.slower", &[("n", &2), ("pace", &"\u{0}")]);
        assert!(ev[0].starts_with(slower.split('\u{0}').next().unwrap()), "{ev:?}");
        assert!(b.speed_describe().starts_with(t("ftp.pool.throttled").split('{').next().unwrap()));
        assert!(b.pace_ms(PaceKind::Transfer) >= 30);
        assert_eq!(b.pace_ms(PaceKind::Delete), 0);
    }

    #[test]
    fn throttled_only_after_a_drop() {
        let b = Budget::new(4);
        assert!(!b.is_throttled());
        let _p: Vec<_> = (0..3).filter_map(|_| b.try_acquire(false)).collect();
        b.note_drop();
        assert!(b.is_throttled());
    }

    #[test]
    fn drop_while_deleting_slows_the_deletion_only() {
        let b = Budget::new(4);
        let _p: Vec<_> = (0..3).filter_map(|_| b.try_acquire(false)).collect();
        b.delete_started();
        b.note_drop();
        assert_eq!(b.pace_ms(PaceKind::Transfer), 0);
        assert_eq!(b.pace_ms(PaceKind::Delete), 50);
        // each further drop doubles it
        lock(&b.dpace).last_slow = None;
        b.note_drop();
        assert_eq!(b.pace_ms(PaceKind::Delete), 100);
        b.delete_ended();
        // transfers: doubling, but never more than 250 ms between files
        for _ in 0..10 {
            lock(&b.pace).last_slow = None;
            b.note_drop();
        }
        assert_eq!(b.pace_ms(PaceKind::Transfer), MAX_TRANSFER_PACE_MS);
    }

    #[test]
    fn learned_profile_carries_over_and_resets() {
        let b = Budget::new(8);
        let _p: Vec<_> = (0..5).filter_map(|_| b.try_acquire(false)).collect();
        b.delete_started();
        b.note_drop();
        b.note_transfer(true, 1_000_000, 2.0);
        let l = b.learned();
        assert_eq!(l.limit, Some(4));
        assert_eq!(l.delete_pause_ms, 50);
        assert_eq!(l.up_files, 1);
        assert!(b.take_dirty());
        // a new session to the same server starts where the last one ended
        let n = Budget::new(8);
        n.apply_learned(&l);
        assert_eq!(n.usage().1, 4);
        assert_eq!(n.pace_ms(PaceKind::Delete), 50);
        assert_eq!(n.learned().up_bytes, 1_000_000);
        n.reset_learned();
        assert_eq!(n.usage().1, 8);
        assert_eq!(n.pace_ms(PaceKind::Delete), 0);
        assert_eq!(n.learned().limit, None);
        assert_eq!(n.learned().up_files, 0);
    }

    #[test]
    fn backoff_grows_with_jitter() {
        let a = backoff(1).as_millis();
        let c = backoff(3).as_millis();
        let z = backoff(20).as_millis();
        assert!((1000..2000).contains(&a), "{a}");
        assert!((4000..5000).contains(&c), "{c}");
        assert!((30000..31000).contains(&z), "{z}");
    }
}

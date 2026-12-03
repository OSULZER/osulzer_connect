//! Debug log: when switched on (setting or `--debug`), what the app does is written to
//! `debug.log` in the settings folder and kept in memory for the Log panel. Secrets are never
//! logged: passwords, passphrases and API keys are left out at the places that log.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);
static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
static RING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
const RING_MAX: usize = 4000;
const FILE_MAX: u64 = 8 * 1024 * 1024;

pub fn path() -> PathBuf {
    crate::store::config_dir().join("debug.log")
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    let was = ENABLED.swap(on, Ordering::Relaxed);
    if on && !was {
        let p = path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Keep one older file when the log grows large.
        if std::fs::metadata(&p).map(|m| m.len() > FILE_MAX).unwrap_or(false) {
            let _ = std::fs::rename(&p, p.with_extension("old.log"));
        }
        let f = std::fs::OpenOptions::new().create(true).append(true).open(&p).ok();
        *FILE.lock().unwrap() = f;
        log("debug", format!("debug log started: {} {} on {} ({})", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
    } else if !on && was {
        log_always("debug", "debug log stopped");
        *FILE.lock().unwrap() = None;
    }
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3fZ").to_string()
}

fn log_always(cat: &str, msg: impl AsRef<str>) {
    let line = format!("{} [{cat}] {}", now(), msg.as_ref());
    if let Ok(mut f) = FILE.lock() {
        if let Some(f) = f.as_mut() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    }
    if let Ok(mut r) = RING.lock() {
        r.push_back(line);
        while r.len() > RING_MAX {
            r.pop_front();
        }
    }
}

/// Write one line (only when the debug log is on).
pub fn log(cat: &str, msg: impl AsRef<str>) {
    if enabled() {
        log_always(cat, msg);
    }
}

/// The lines kept in memory, oldest first.
pub fn entries() -> Vec<String> {
    RING.lock().map(|r| r.iter().cloned().collect()).unwrap_or_default()
}

/// The last `n` of `lines` that contain `filter` (given in lower case; empty = all), oldest first.
pub fn tail_matching<'a>(lines: impl DoubleEndedIterator<Item = &'a String>, filter: &str, n: usize) -> Vec<String> {
    let mut out: Vec<String> = lines.rev().filter(|l| filter.is_empty() || l.to_lowercase().contains(filter)).take(n).cloned().collect();
    out.reverse();
    out
}

/// The last `n` lines kept in memory that contain `filter`: what the log panel shows.
pub fn shown(filter: &str, n: usize) -> Vec<String> {
    RING.lock().map(|r| tail_matching(r.iter(), filter, n)).unwrap_or_default()
}

pub fn clear_view() {
    if let Ok(mut r) = RING.lock() {
        r.clear();
    }
}

/// Text with control characters made visible (for terminal output in the log).
pub fn visible(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() >= max {
            out.push('…');
            break;
        }
        match c {
            '\x1b' => out.push_str("\\e"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[macro_export]
macro_rules! dlog {
    ($cat:expr, $($arg:tt)*) => {
        if $crate::debuglog::enabled() {
            $crate::debuglog::log($cat, format!($($arg)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_gets_the_last_matching_lines_in_order() {
        let lines: Vec<String> = ["a one", "b two", "A three", "c four", "a five"].iter().map(|s| s.to_string()).collect();
        assert_eq!(tail_matching(lines.iter(), "", 2), ["c four", "a five"]);
        // the filter is matched without regard to case
        assert_eq!(tail_matching(lines.iter(), "a ", 2), ["A three", "a five"]);
        assert_eq!(tail_matching(lines.iter(), "a ", 10), ["a one", "A three", "a five"]);
        assert!(tail_matching(lines.iter(), "zzz", 10).is_empty());
    }
}

//! The log of what agents did (agents.log in the settings folder). Never holds passwords or keys.

use std::io::Write;
use std::path::Path;

pub fn path() -> std::path::PathBuf {
    crate::store::config_dir().join("agents.log")
}

/// One line: time, key name, server, action, path, result (tab separated).
fn line(time: &str, key_name: &str, server: &str, action: &str, target: &str, result: &str) -> String {
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    format!("{time}\t{}\t{}\t{}\t{}\t{}\n", clean(key_name), clean(server), clean(action), clean(target), clean(result))
}

pub fn write(key_name: &str, server: &str, action: &str, target: &str, result: &str) {
    write_to(&path(), key_name, server, action, target, result);
}

/// The name in the log for an attempt whose key the app does not know.
pub const UNKNOWN_KEY: &str = "?";

/// One line for an attempt with a missing, wrong or switched-off key: what was tried, never the key itself.
pub fn unknown_key(req: &super::ops::Request, why: &str) {
    write(UNKNOWN_KEY, req.server().unwrap_or_default(), req.action(), &req.path_for_log(), why);
}

pub fn write_to(p: &Path, key_name: &str, server: &str, action: &str, target: &str, result: &str) {
    let line = line(&chrono::Local::now().to_rfc3339(), key_name, server, action, target, result);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_line_never_contains_secret() {
        // the log only ever receives the key's name, never its secret or hash
        let secret = crate::agent::grant::new_secret();
        let k = crate::agent::grant::AgentKey::new(1, "claude\tcode\n", &secret);
        let line = line("2026-01-01T00:00:00+01:00", &k.name, "web/prod", "get", "/a\tb", "ok");
        assert!(!line.contains(&secret) && !line.contains(&k.hash));
        assert_eq!(line, "2026-01-01T00:00:00+01:00\tclaude code \tweb/prod\tget\t/a b\tok\n");
        assert_eq!(line.matches('\t').count(), 5);
        assert_eq!(line.matches('\n').count(), 1);
    }

    #[test]
    fn write_appends_to_the_given_file() {
        let d = std::env::temp_dir().join(format!("oconn-audit-{}", std::process::id()));
        let p = d.join("agents.log");
        write_to(&p, "k", "s", "a", "t", "r");
        write_to(&p, "k", "s", "a", "t", "r2");
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }
}

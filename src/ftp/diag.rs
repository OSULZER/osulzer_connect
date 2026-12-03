//! Keeps passwords out of every log, and explains connection errors in plain words.
//! From OSULZER FTP's diagnostics; the connection test itself comes later.

use crate::i18n::{t, tf};
use std::sync::{Mutex, OnceLock};

fn secrets() -> &'static Mutex<Vec<String>> {
    static S: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// Passwords and keys that must never appear in a log.
pub fn add_secret(s: &str) {
    if s.len() >= 3 {
        let mut v = secrets().lock().unwrap_or_else(|e| e.into_inner());
        if !v.iter().any(|x| x == s) {
            v.push(s.to_string());
            v.sort_by_key(|x| std::cmp::Reverse(x.len()));
        }
    }
}

pub fn redact(line: &str) -> String {
    let mut out = line.to_string();
    // the command itself, not a name that ends like it ("BYPASS x")
    let at = out.match_indices("PASS ").map(|(i, _)| i).find(|&i| !out[..i].chars().next_back().is_some_and(char::is_alphanumeric));
    if let Some(i) = at {
        let end = out[i..].find(['\r', '\n']).map(|e| i + e).unwrap_or(out.len());
        out.replace_range(i + 5..end, "********");
    }
    for s in secrets().lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if out.contains(s.as_str()) {
            out = out.replace(s.as_str(), "********");
        }
    }
    out
}

/// One line of a connection into the debug log (when it is on), passwords blacked out.
pub fn write_line(source: &str, text: &str) {
    if crate::debuglog::enabled() {
        crate::debuglog::log("ftp", format!("[{source}] {}", redact(text)));
    }
}

/// The likely cause of a connection error, in plain words.
pub fn hint_for(err: &str, timeout_secs: u64) -> Option<String> {
    let e = err.to_lowercase();
    let has = |s: &[&str]| s.iter().any(|x| e.contains(x));
    let h = if has(&["10060", "timed out", "zeitüberschreitung", "zeitlimit", "wouldblock", "10035"]) { // i18n-ok: error-text keywords
        tf("ftp.diag.hint.timeout", &[("secs", &timeout_secs)])
    } else if has(&["10013", "zugriffsrechte des sockets"]) {
        t("ftp.diag.hint.10013").into()
    } else if has(&["10053", "softwaregesteuert"]) {
        t("ftp.diag.hint.10053").into()
    } else if has(&["10054", "reset", "zurückgesetzt", "broken pipe", "connection aborted", "abgebrochen"]) { // i18n-ok: error-text keywords
        t("ftp.diag.hint.reset").into()
    } else if has(&["10061", "refused", "verweigert"]) {
        t("ftp.diag.hint.refused").into()
    } else if has(&["421", "too many", "zu viele", "max", "limit"]) && has(&["connection", "verbindung", "421"]) {
        t("ftp.diag.hint.too_many").into()
    } else if has(&["425", "data connection", "datenverbindung", "can't open data", "pasv", "epsv"]) {
        t("ftp.diag.hint.data_conn").into()
    } else if has(&["certificate", "zertifikat", "tls", "ssl", "schannel", "0x80090"]) {
        t("ftp.diag.hint.tls").into()
    } else if has(&["530", "login", "anmeldung", "authentication", "auth"]) {
        t("ftp.diag.hint.login").into()
    } else if has(&["11001", "11004", "aufgelöst", "no such host", "resolve"]) { // i18n-ok: error-text keywords
        t("ftp.diag.hint.dns").into()
    } else if has(&["550", "permission", "denied", "zugriff"]) {
        t("ftp.diag.hint.denied").into()
    } else if has(&["552", "quota", "disk full", "no space", "speicherplatz"]) {
        t("ftp.diag.hint.space").into()
    } else {
        return None;
    };
    Some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_hides_added_secret() {
        add_secret("geheim123");
        let out = redact("login failed for user with geheim123 at host");
        assert!(!out.contains("geheim123"), "{out}");
        assert!(out.contains("********"));
    }

    #[test]
    fn redact_hides_pass_command() {
        assert_eq!(redact("PASS whatever-it-is"), "PASS ********");
        assert_eq!(redact("> PASS whatever-it-is"), "> PASS ********");
        // a file name that merely ends like the command is left alone
        assert_eq!(redact("STOR BYPASS list.txt"), "STOR BYPASS list.txt");
    }

    #[test]
    fn hint_for_timeout_mentions_seconds() {
        let h = hint_for("connection timed out", 37).unwrap();
        assert!(h.contains("37"), "{h}");
        assert!(hint_for("all fine", 20).is_none());
    }
}

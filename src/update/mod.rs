//! Update check against the public GitHub "latest release" address. Ported from OSULZER FTP.

pub mod apply;
pub mod sign;

use std::time::Duration;

pub const LATEST_URL: &str = "https://api.github.com/repos/OSULZER/osulzer_connect/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/OSULZER/osulzer_connect/releases/latest";
const DAY: i64 = 24 * 3600;

/// A published version.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: (u64, u64, u64),
    /// The release page (changes, downloads).
    pub page: String,
    pub notes: String,
    /// (file name, download address)
    pub assets: Vec<(String, String)>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&str> {
        self.assets.iter().find(|(n, _)| n == name).map(|(_, u)| u.as_str())
    }
}

/// `v1.2.3` or `1.2.3`; anything else (pre-releases too) is not offered.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let n = |p: &str| if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) { p.parse().ok() } else { None };
    Some((n(parts[0])?, n(parts[1])?, n(parts[2])?))
}

pub fn is_newer(candidate: (u64, u64, u64), current: (u64, u64, u64)) -> bool {
    candidate > current
}

/// This program's version.
pub fn current() -> (u64, u64, u64) {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

pub fn newer(r: &Release) -> bool {
    is_newer(r.version, current())
}

pub fn version_text(v: (u64, u64, u64)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

pub fn parse_release(json: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v["prerelease"].as_bool() == Some(true) || v["draft"].as_bool() == Some(true) {
        return None;
    }
    let version = parse_version(v["tag_name"].as_str()?)?;
    let assets = v["assets"]
        .as_array()?
        .iter()
        .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
        .collect();
    Some(Release { version, page: v["html_url"].as_str()?.to_string(), notes: v["body"].as_str().unwrap_or_default().to_string(), assets })
}

/// Time for a check: switched on and the last one is a day ago (or the clock was set back).
pub fn due(enabled: bool, last: i64, now: i64) -> bool {
    enabled && (now - last >= DAY || last > now)
}

/// The release file that replaces this program on the given system, or None where the program does
/// not replace itself (macOS gets the release page: the app lives in a signed bundle).
pub fn asset_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", _) => Some("osulzer-connect.exe"),
        ("linux", "x86_64") => Some("osulzer-connect-linux-x86_64"),
        _ => None,
    }
}

/// The release file for this system.
pub fn own_asset() -> Option<&'static str> {
    asset_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// The HTTP client: 10 s per call (more for downloads), a generic user agent (nothing about the person).
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).user_agent(format!("osulzer-connect/{}", env!("CARGO_PKG_VERSION"))).build().new_agent()
}

/// The latest release, or None on any problem (no network, rate limit, unexpected answer).
pub fn fetch_latest() -> Option<Release> {
    let mut res = agent(Duration::from_secs(10)).get(LATEST_URL).header("Accept", "application/vnd.github+json").call().ok()?;
    let text = res.body_mut().read_to_string().ok()?;
    parse_release(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{"url":"https://api.github.com/repos/OSULZER/osulzer_connect/releases/1","html_url":"https://github.com/OSULZER/osulzer_connect/releases/tag/v1.2.0","tag_name":"v1.2.0","name":"OSULZER Connect 1.2.0","draft":false,"prerelease":false,"body":"- New: things\n- Fixed: stuff","assets":[{"name":"osulzer-connect.exe","size":20000000,"browser_download_url":"https://github.com/OSULZER/osulzer_connect/releases/download/v1.2.0/osulzer-connect.exe"},{"name":"osulzer-connect.exe.minisig","size":300,"browser_download_url":"https://github.com/OSULZER/osulzer_connect/releases/download/v1.2.0/osulzer-connect.exe.minisig"}]}"#;

    #[test]
    fn versions_compare() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_version("1.2.3-beta.1"), None);
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("x"), None);
        assert!((1, 0, 0) < (1, 0, 1) && (1, 0, 1) < (1, 1, 0) && (1, 1, 0) < (2, 0, 0));
        assert!(is_newer((1, 0, 1), (1, 0, 0)));
        assert!(!is_newer((1, 0, 0), (1, 0, 0)));
        assert!(!is_newer((0, 9, 9), (1, 0, 0)));
        assert_eq!(version_text((1, 10, 0)), "1.10.0");
    }

    #[test]
    fn release_json_fixture() {
        let r = parse_release(FIXTURE).unwrap();
        assert_eq!(r.version, (1, 2, 0));
        assert_eq!(r.page, "https://github.com/OSULZER/osulzer_connect/releases/tag/v1.2.0");
        assert!(r.notes.contains("Fixed"));
        assert_eq!(r.asset("osulzer-connect.exe.minisig"), Some("https://github.com/OSULZER/osulzer_connect/releases/download/v1.2.0/osulzer-connect.exe.minisig"));
        assert_eq!(r.asset("missing"), None);
    }

    #[test]
    fn unexpected_json_is_none() {
        assert!(parse_release(r#"{"message":"API rate limit exceeded"}"#).is_none());
        assert!(parse_release("not json").is_none());
        assert!(parse_release(r#"{"tag_name":"v2.0.0-rc1","html_url":"x","assets":[]}"#).is_none());
        assert!(parse_release(r#"{"tag_name":"v2.0.0","html_url":"x","prerelease":true,"assets":[]}"#).is_none());
    }

    #[test]
    #[ignore = "asks GitHub"]
    fn fetch_latest_live() {
        // before the first release (or without network) this is None, never a panic
        println!("latest: {:?}", fetch_latest().map(|r| r.version));
    }

    #[test]
    fn due_once_a_day() {
        let day = 24 * 3600;
        assert!(!due(false, 0, 10 * day));
        assert!(due(true, 0, 10 * day));
        assert!(!due(true, 10 * day, 10 * day + 23 * 3600));
        assert!(due(true, 10 * day, 10 * day + 25 * 3600));
        assert!(due(true, 10 * day, 9 * day), "clock set back");
    }

    #[test]
    fn asset_names_per_system() {
        assert_eq!(asset_for("windows", "x86_64"), Some("osulzer-connect.exe"));
        assert_eq!(asset_for("linux", "x86_64"), Some("osulzer-connect-linux-x86_64"));
        assert_eq!(asset_for("linux", "aarch64"), None, "no build for it");
        assert_eq!(asset_for("macos", "aarch64"), None, "macOS gets the release page");
    }
}

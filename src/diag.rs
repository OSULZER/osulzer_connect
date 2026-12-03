//! Plain-language help for SSH connection problems: the terminal's last lines are matched
//! against ssh's known messages (the "@@@@" warning boxes and friends).

use crate::i18n::{t, tf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hint {

    /// "REMOTE HOST IDENTIFICATION HAS CHANGED"
    HostKeyChanged,
    /// "UNPROTECTED PRIVATE KEY FILE" / "bad permissions"
    UnprotectedKey,
    /// "Load key ...: invalid format" / "error in libcrypto"
    BadKeyFormat,
    /// "Permission denied (publickey...)"
    Denied,
    /// "Could not resolve hostname"
    UnknownHost,
    /// "Connection refused"
    Refused,
    /// "Connection timed out" / "Operation timed out"
    Timeout,
}

impl Hint {
    pub fn title(self) -> &'static str {
        t(match self {
            Hint::HostKeyChanged => "diag.host_key_changed.title",
            Hint::UnprotectedKey => "diag.unprotected_key.title",
            Hint::BadKeyFormat => "diag.bad_key_format.title",
            Hint::Denied => "diag.denied.title",
            Hint::UnknownHost => "diag.unknown_host.title",
            Hint::Refused => "diag.refused.title",
            Hint::Timeout => "diag.timeout.title",
        })
    }
    pub fn help(self) -> &'static str {
        t(match self {
            Hint::HostKeyChanged => "diag.host_key_changed.help",
            Hint::UnprotectedKey => "diag.unprotected_key.help",
            Hint::BadKeyFormat => "diag.bad_key_format.help",
            Hint::Denied => "diag.denied.help",
            Hint::UnknownHost => "diag.unknown_host.help",
            Hint::Refused => "diag.refused.help",
            Hint::Timeout => "diag.timeout.help",
        })
    }
}

/// The most specific problem visible in these lines, if any.
pub fn detect(lines: &[String]) -> Option<Hint> {
    let text = lines.join("\n").to_lowercase();
    let pairs: [(&str, Hint); 11] = [
        ("remote host identification has changed", Hint::HostKeyChanged),
        ("host key verification failed", Hint::HostKeyChanged),
        ("unprotected private key file", Hint::UnprotectedKey),
        ("bad permissions", Hint::UnprotectedKey),
        ("invalid format", Hint::BadKeyFormat),
        ("error in libcrypto", Hint::BadKeyFormat),
        ("permission denied (", Hint::Denied),
        ("could not resolve hostname", Hint::UnknownHost),
        ("connection refused", Hint::Refused),
        ("connection timed out", Hint::Timeout),
        ("operation timed out", Hint::Timeout),
    ];
    pairs.iter().find(|(p, _)| text.contains(p)).map(|(_, h)| *h)
}

/// Remove a server's old host key from ~/.ssh/known_hosts (`ssh-keygen -R`).
pub fn forget_host_key(host: &str, port: u16) -> Result<(), String> {
    let mut names = vec![host.to_string()];
    if port != 22 && port != 0 {
        names.push(format!("[{host}]:{port}"));
    }
    let mut last = String::new();
    let mut ok = false;
    for n in names {
        let mut c = std::process::Command::new("ssh-keygen");
        c.args(["-R", &n]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        match c.output() {
            Ok(o) if o.status.success() => ok = true,
            Ok(o) => last = String::from_utf8_lossy(&o.stderr).trim().to_string(),
            Err(e) => last = e.to_string(),
        }
    }
    if ok { Ok(()) } else { Err(tf("diag.forget_failed", &[("error", &last)])) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_problems() {
        let l = |s: &str| s.lines().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(detect(&l("@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n@@@@@@@@")), Some(Hint::HostKeyChanged));
        assert_eq!(detect(&l("Load key \"Z:\\\\ssh\\\\k\": invalid format\nuser@h: Permission denied (publickey).")), Some(Hint::BadKeyFormat));
        assert_eq!(detect(&l("ssh: Could not resolve hostname x: Name or service not known")), Some(Hint::UnknownHost));
        assert_eq!(detect(&l("Welcome to Ubuntu")), None);
    }
}

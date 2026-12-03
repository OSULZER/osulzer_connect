//! Opening an authenticated SSH connection (password, agent, then key files), used by the
//! server monitoring of SSH tabs.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use crate::i18n::{t, tf};

#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub key: String,
}

pub enum Reply {
    /// No way in without a password or key passphrase.
    NeedPassword,
    Failed(String),
}


/// What known_hosts says about the key a server showed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostTrust {
    /// The recorded key.
    Known,
    /// Another key than the recorded one.
    Changed,
    /// No record, or known_hosts could not be read.
    Unknown,
}

/// `None`: the check could not be made at all.
pub fn host_trust(check: Option<ssh2::CheckResult>) -> HostTrust {
    match check {
        Some(ssh2::CheckResult::Match) => HostTrust::Known,
        Some(ssh2::CheckResult::Mismatch) => HostTrust::Changed,
        Some(ssh2::CheckResult::NotFound) | Some(ssh2::CheckResult::Failure) | None => HostTrust::Unknown,
    }
}

fn tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|e| tf("files.err.unknown_host", &[("host", &host), ("error", &e)]))?.collect();
    let mut last = String::from(t("files.err.no_address"));
    for a in addrs {
        match TcpStream::connect_timeout(&a, Duration::from_secs(10)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e.to_string(),
        }
    }
    Err(tf("files.err.connect", &[("host", &host), ("port", &port), ("error", &last)]))
}


/// Open an authenticated SSH connection (password, agent, then key files).
pub fn ssh_login(l: &Login) -> Result<ssh2::Session, Reply> {
    let stream = tcp(&l.host, l.port).map_err(Reply::Failed)?;
    let mut sess = ssh2::Session::new().map_err(|e| Reply::Failed(e.to_string()))?;
    sess.set_tcp_stream(stream);
    // a server that stops answering ends the call instead of holding the thread for good
    sess.set_timeout(20_000);
    sess.handshake().map_err(|e| Reply::Failed(tf("files.err.handshake", &[("error", &e)])))?;
    // Host identity: refuse a key that differs from the one recorded in known_hosts, and keep
    // the saved password back until the key is the recorded one.
    let mut check = None;
    if let (Ok(mut kh), Some((key, _))) = (sess.known_hosts(), sess.host_key()) {
        if let Some(home) = dirs::home_dir() {
            let file = home.join(".ssh").join("known_hosts");
            if kh.read_file(&file, ssh2::KnownHostFileKind::OpenSSH).is_ok() {
                check = Some(kh.check_port(&l.host, l.port, key));
            }
        }
    }
    let trust = host_trust(check);
    if trust == HostTrust::Changed {
        return Err(Reply::Failed(tf("files.err.host_key", &[("host", &l.host)])));
    }
    let verified = trust == HostTrust::Known;
    let user = if l.user.is_empty() { whoami() } else { l.user.clone() };
    let who = format!("{user}@{}:{}", l.host, l.port);
    let mut methods = sess.auth_methods(&user).unwrap_or("").to_string();
    if methods.is_empty() {
        methods = "publickey,password,keyboard-interactive".into();
    }
    crate::dlog!("auth", "{who}: connected, server offers {methods:?}");
    // Servers allow only a few attempts (often 6), so the most likely way goes first:
    // the session's key when it has one, else a known password, then agent and usual keys.
    let has_key = !l.key.trim().is_empty();
    let try_password = |sess: &ssh2::Session| -> bool {
        let Some(pw) = l.password.as_deref() else { return false };
        if !verified {
            crate::dlog!("auth", "{who}: host key not recorded yet, the password is not sent");
            return false;
        }
        if methods.contains("password") {
            match sess.userauth_password(&user, pw) {
                Ok(()) if sess.authenticated() => {
                    crate::dlog!("auth", "{who}: logged in with the password");
                    return true;
                }
                Ok(()) => crate::dlog!("auth", "{who}: password not accepted"),
                Err(e) => crate::dlog!("auth", "{who}: password login failed: {e}"),
            }
        }
        // Many servers ask for the password this way instead ("keyboard-interactive").
        if !sess.authenticated() && methods.contains("keyboard-interactive") {
            struct Answer(String);
            impl ssh2::KeyboardInteractivePrompt for Answer {
                fn prompt<'a>(&mut self, _u: &str, _i: &str, prompts: &[ssh2::Prompt<'a>]) -> Vec<String> {
                    prompts.iter().map(|_| self.0.clone()).collect()
                }
            }
            match sess.userauth_keyboard_interactive(&user, &mut Answer(pw.to_string())) {
                Ok(()) if sess.authenticated() => {
                    crate::dlog!("auth", "{who}: logged in with the password (keyboard-interactive)");
                    return true;
                }
                Ok(()) => crate::dlog!("auth", "{who}: keyboard-interactive password not accepted"),
                Err(e) => crate::dlog!("auth", "{who}: keyboard-interactive login failed: {e}"),
            }
        }
        sess.authenticated()
    };
    let try_key = |sess: &ssh2::Session, k: &PathBuf| -> bool {
        if !k.is_file() || !methods.contains("publickey") {
            return false;
        }
        let mut tries: Vec<Option<&str>> = vec![None];
        if let Some(pw) = l.password.as_deref() {
            // A password typed at the terminal may be the key's passphrase.
            tries.push(Some(pw));
        }
        for pass in tries {
            match sess.userauth_pubkey_file(&user, None, k, pass) {
                Ok(()) if sess.authenticated() => {
                    crate::dlog!("auth", "{who}: logged in with key {}{}", k.display(), if pass.is_some() { " (with passphrase)" } else { "" });
                    return true;
                }
                Ok(()) => crate::dlog!("auth", "{who}: key {} not accepted", k.display()),
                Err(e) => crate::dlog!("auth", "{who}: key {}{} failed: {e}", k.display(), if pass.is_some() { " with passphrase" } else { "" }),
            }
        }
        false
    };
    let try_agent = |sess: &ssh2::Session| -> bool {
        if !methods.contains("publickey") {
            return false;
        }
        match sess.userauth_agent(&user) {
            Ok(()) if sess.authenticated() => {
                crate::dlog!("auth", "{who}: logged in with the SSH agent");
                true
            }
            Ok(()) => {
                crate::dlog!("auth", "{who}: agent keys not accepted");
                false
            }
            Err(e) => {
                crate::dlog!("auth", "{who}: no agent ({e})");
                false
            }
        }
    };
    let default_keys: Vec<PathBuf> = dirs::home_dir().map(|h| ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|k| h.join(".ssh").join(k)).collect()).unwrap_or_default();
    let ok = if has_key {
        try_key(&sess, &PathBuf::from(l.key.trim())) || try_password(&sess) || try_agent(&sess)
    } else if l.password.is_some() {
        try_password(&sess) || try_agent(&sess) || default_keys.iter().any(|k| try_key(&sess, k))
    } else {
        try_agent(&sess) || default_keys.iter().any(|k| try_key(&sess, k))
    };
    if (!ok || !sess.authenticated()) && !verified && l.password.is_some() {
        // tried again later: by then the question in the terminal is answered
        return Err(Reply::Failed(tf("files.err.host_unverified", &[("host", &l.host)])));
    }
    if !ok || !sess.authenticated() {
        crate::dlog!("auth", "{who}: not logged in, waiting for a password or passphrase");
        return Err(Reply::NeedPassword);
    }
    Ok(sess)
}


pub fn whoami() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_recorded_host_key_counts_as_known() {
        assert_eq!(host_trust(Some(ssh2::CheckResult::Match)), HostTrust::Known);
        assert_eq!(host_trust(Some(ssh2::CheckResult::Mismatch)), HostTrust::Changed);
        assert_eq!(host_trust(Some(ssh2::CheckResult::NotFound)), HostTrust::Unknown);
        assert_eq!(host_trust(Some(ssh2::CheckResult::Failure)), HostTrust::Unknown);
        assert_eq!(host_trust(None), HostTrust::Unknown);
    }
}

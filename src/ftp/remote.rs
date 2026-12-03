//! One connection to a server: FTP, FTPS (explicit / implicit) or SFTP, behind one interface.
//! Every tab has one connection for browsing and each transfer slot opens its own.

use crate::i18n::{t, tf};
use crate::ftp::model::{Logon, Protocol, Site, TransferMode};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use suppaftp::list::{ListParser, PosixPexQuery};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use suppaftp::{RustlsConnector, RustlsFtpStream};

pub const BUF: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<i64>,
    pub perms: String,
    pub owner: String,
}

#[derive(Debug, Clone)]
pub enum ConnectError {
    /// SFTP host key never seen before.
    HostKeyUnknown { key: String, fingerprint: String },
    /// SFTP host key differs from the one stored – possible attack.
    HostKeyChanged { key: String, fingerprint: String, old: String },
    /// TLS certificate not trusted.
    CertUntrusted { key: String, message: String },
    /// Login refused – retrying would not help.
    Auth(String),
    /// The server takes no password and no key was given: neither a password nor a retry helps.
    KeyOnly(String),
    Other(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::HostKeyUnknown { fingerprint, .. } => {
                f.write_str(&tf("ftp.remote.hostkey_unknown", &[("fp", fingerprint)]))
            }
            ConnectError::HostKeyChanged { fingerprint, .. } => {
                f.write_str(&tf("ftp.remote.hostkey_changed", &[("fp", fingerprint)]))
            }
            ConnectError::CertUntrusted { message, .. } => f.write_str(&tf("ftp.remote.cert_untrusted", &[("msg", message)])),
            ConnectError::Auth(m) => f.write_str(&tf("ftp.remote.auth_failed", &[("msg", m)])),
            ConnectError::KeyOnly(m) | ConnectError::Other(m) => write!(f, "{m}"),
        }
    }
}

/// What ~/.ssh/known_hosts says about a server's host key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownHosts {
    Match,
    Mismatch,
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyVerdict {
    Accept,
    /// Never seen: ask the person.
    Ask,
    /// Differs from a key recorded before: refuse (possible attack), never offer to accept.
    Refuse,
}

/// Decides about an SFTP host key: known_hosts first, then the key accepted in OSULZER Connect.
pub fn hostkey_verdict(known_hosts: KnownHosts, trusted: Option<&str>, fingerprint: &str) -> HostKeyVerdict {
    match (known_hosts, trusted) {
        (KnownHosts::Mismatch, _) => HostKeyVerdict::Refuse,
        (KnownHosts::Match, _) => HostKeyVerdict::Accept,
        (KnownHosts::NotFound, Some(t)) if t == fingerprint => HostKeyVerdict::Accept,
        (KnownHosts::NotFound, Some(_)) => HostKeyVerdict::Refuse,
        (KnownHosts::NotFound, None) => HostKeyVerdict::Ask,
    }
}

/// Looks the server's key up in ~/.ssh/known_hosts (the file OpenSSH and the SSH terminal use).
fn known_hosts_check(sess: &ssh2::Session, host: &str, port: u16) -> KnownHosts {
    let (Some((key, _)), Some(home)) = (sess.host_key(), dirs::home_dir()) else {
        return KnownHosts::NotFound;
    };
    let Ok(text) = std::fs::read_to_string(home.join(".ssh").join("known_hosts")) else {
        return KnownHosts::NotFound;
    };
    check_known_hosts(&text, host, port, key)
}

/// Looks a host key up in the text of a known_hosts file. Lines libssh2 cannot read
/// (`@revoked`, `@cert-authority`, damaged ones) are skipped one by one, so they never hide
/// the lines after them (reading the whole file at once stops at the first such line).
fn check_known_hosts(text: &str, host: &str, port: u16, key: &[u8]) -> KnownHosts {
    let Ok(sess) = ssh2::Session::new() else { return KnownHosts::NotFound };
    let Ok(mut kh) = sess.known_hosts() else { return KnownHosts::NotFound };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let _ = kh.read_str(line, ssh2::KnownHostFileKind::OpenSSH);
    }
    match kh.check_port(host, port, key) {
        ssh2::CheckResult::Match => KnownHosts::Match,
        ssh2::CheckResult::Mismatch => KnownHosts::Mismatch,
        _ => KnownHosts::NotFound,
    }
}

/// One way of logging in to an SFTP server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStep {
    Key,
    Agent,
    Password,
    KeyboardInteractive,
}

/// The login methods to try, in order. With a key and a typed text, the text is tried as the
/// key's passphrase and then as the password (so a server that refuses the key still lets
/// the person in with a password).
pub fn sftp_auth_steps(with_key: bool, pass_empty: bool) -> Vec<AuthStep> {
    match (with_key, pass_empty) {
        (true, true) => vec![AuthStep::Key],
        (true, false) => vec![AuthStep::Key, AuthStep::Password, AuthStep::KeyboardInteractive],
        (false, true) => vec![AuthStep::Agent],
        (false, false) => vec![AuthStep::Password, AuthStep::KeyboardInteractive],
    }
}

/// After a failed SFTP login: a plain hint when the server takes no password and no key was used
/// (`offered` = the server's methods, e.g. "publickey,password").
pub fn sftp_auth_hint(offered: &str, with_key: bool) -> Option<String> {
    let takes_text = offered.split(',').any(|m| matches!(m.trim(), "password" | "keyboard-interactive"));
    (!with_key && !offered.trim().is_empty() && !takes_text).then(|| crate::i18n::t("ftp.remote.key_only").to_string())
}

/// What the connection needs to know besides the site.
#[derive(Clone, Debug, Default)]
pub struct ConnectOpts {
    pub timeout: Duration,
    /// Known SFTP fingerprint for this host, if any.
    pub known_hostkey: Option<String>,
    /// The person already accepted this host's TLS certificate.
    pub cert_accepted: bool,
    /// Password typed in for "ask for password" sites.
    pub password_override: Option<String>,
}

/// What a connection learned about its FTP server.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct FtpInfo {
    /// The server offers SIZE and MDTM (RFC 3659): one file can be asked about without
    /// listing its whole folder.
    pub quick_stat: bool,
}

/// Whether the answer to FEAT names both commands a single-file question needs.
pub fn offers_quick_stat(features: &std::collections::HashMap<String, Option<String>>) -> bool {
    let has = |k: &str| features.keys().any(|f| f.trim().eq_ignore_ascii_case(k));
    has("SIZE") && has("MDTM")
}

/// The server said "no such file" (550), as opposed to failing for another reason.
fn says_missing(e: &suppaftp::FtpError) -> bool {
    matches!(e, suppaftp::FtpError::UnexpectedResponse(r) if r.status == suppaftp::Status::FileUnavailable)
}

/// A date and time in UTC as seconds since 1970.
pub fn utc_secs(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<i64> {
    Some(chrono::NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, second)?.and_utc().timestamp())
}

pub enum Client {
    Ftp(Box<RustlsFtpStream>, Arc<Tickets>, FtpInfo),
    Sftp { _sess: ssh2::Session, sftp: ssh2::Sftp },
}

pub type Log<'a> = &'a mut dyn FnMut(LogKind, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Status,
    Command,
    Reply,
    Error,
}

/// Whether a name from a server's listing may be shown: it is later appended to a local folder, so
/// it must be one name and nothing that the local system reads as a path.
pub fn listable(name: &str, windows: bool) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return false;
    }
    !(windows && name.contains(['\\', ':']))
}

/// The name of a file from the path the SSH library gives for it in a listing of `dir`. The
/// library joins folder and name the way the local system does, on Windows with a backslash, so
/// the name is what follows the folder and not what follows the last slash.
pub fn listed_name(dir: &str, full: &str) -> String {
    match full.strip_prefix(dir) {
        Some(rest) if dir.ends_with('/') => rest.to_string(),
        Some(rest) => rest.strip_prefix(['/', BACKSLASH]).unwrap_or(rest).to_string(),
        None => full.rsplit('/').next().unwrap_or_default().to_string(),
    }
}
const BACKSLASH: char = 0x5c as char;

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => t[..i].to_string(),
    }
}

pub fn file_name(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| tf("ftp.remote.resolve_failed_err", &[("host", &host), ("err", &e)]))?
        .next()
        .ok_or_else(|| tf("ftp.remote.resolve_failed", &[("host", &host)]))
}

fn tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addr = resolve(host, port)?;
    let s = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| tf("ftp.remote.connect_to_failed", &[("addr", &addr), ("err", &e)]))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// One TLS configuration per connection: control and data connections share it, so data
/// connections resume the control connection's TLS session (servers such as vsftpd with
/// `require_ssl_reuse` refuse data connections that don't: "522 ... session reuse required").
fn tls_connector(accept_any: bool, tickets: &Arc<Tickets>) -> Result<RustlsConnector, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let config = if accept_any {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider))).with_no_client_auth()
    } else {
        use rustls_platform_verifier::BuilderVerifierExt;
        builder.with_platform_verifier().map_err(|e| e.to_string())?.with_no_client_auth()
    };
    let mut config = config;
    config.resumption = rustls::client::Resumption::store(tickets.clone());
    Ok(RustlsConnector::from(Arc::new(config)))
}

/// TLS session store of one FTP connection. It counts the TLS 1.3 tickets on hand: each ticket
/// works for one data connection only, and a data connection that only writes (an upload) never
/// reads the new ticket the server sends on it, see [`pick_up_tickets`].
#[derive(Debug)]
pub struct Tickets {
    inner: rustls::client::ClientSessionMemoryCache,
    on_hand: AtomicUsize,
    received: AtomicUsize,
    /// The server sent no ticket on a data connection when one was waited for: never wait again.
    none_on_data: AtomicBool,
}

/// rustls keeps at most this many TLS 1.3 tickets per server.
const MAX_TICKETS: usize = 8;
/// How long an upload waits for the server's ticket when none is left.
const TICKET_WAIT: Duration = Duration::from_secs(2);

impl Default for Tickets {
    fn default() -> Self {
        Self {
            inner: rustls::client::ClientSessionMemoryCache::new(32),
            on_hand: AtomicUsize::new(0),
            received: AtomicUsize::new(0),
            none_on_data: AtomicBool::new(false),
        }
    }
}

impl rustls::client::ClientSessionStore for Tickets {
    fn set_kx_hint(&self, server_name: rustls::pki_types::ServerName<'static>, group: rustls::NamedGroup) {
        self.inner.set_kx_hint(server_name, group)
    }
    fn kx_hint(&self, server_name: &rustls::pki_types::ServerName<'_>) -> Option<rustls::NamedGroup> {
        self.inner.kx_hint(server_name)
    }
    fn set_tls12_session(
        &self,
        server_name: rustls::pki_types::ServerName<'static>,
        value: rustls::client::Tls12ClientSessionValue,
    ) {
        self.inner.set_tls12_session(server_name, value)
    }
    fn tls12_session(&self, server_name: &rustls::pki_types::ServerName<'_>) -> Option<rustls::client::Tls12ClientSessionValue> {
        self.inner.tls12_session(server_name)
    }
    fn remove_tls12_session(&self, server_name: &rustls::pki_types::ServerName<'static>) {
        self.inner.remove_tls12_session(server_name)
    }
    fn insert_tls13_ticket(
        &self,
        server_name: rustls::pki_types::ServerName<'static>,
        value: rustls::client::Tls13ClientSessionValue,
    ) {
        self.inner.insert_tls13_ticket(server_name, value);
        self.received.fetch_add(1, Ordering::SeqCst);
        let _ = self.on_hand.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some((n + 1).min(MAX_TICKETS)));
    }
    fn take_tls13_ticket(
        &self,
        server_name: &rustls::pki_types::ServerName<'static>,
    ) -> Option<rustls::client::Tls13ClientSessionValue> {
        let t = self.inner.take_tls13_ticket(server_name);
        if t.is_some() {
            let _ = self.on_hand.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
        }
        t
    }
}

/// Before an upload's data connection closes: reads the TLS 1.3 ticket the server sent on it, so
/// the next data connection can resume the session too. Tickets already waiting are read without
/// delay; only when none is left does it wait briefly for one.
fn pick_up_tickets<T>(ds: &mut suppaftp::DataStream<T>, tickets: &Tickets)
where
    T: suppaftp::TlsStream<InnerStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>>,
{
    let suppaftp::DataStream::Ssl(tls) = ds else { return };
    let st = tls.mut_ref();
    if st.conn.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
        return;
    }
    let wait = tickets.on_hand.load(Ordering::SeqCst) == 0 && !tickets.none_on_data.load(Ordering::SeqCst);
    let before = tickets.received.load(Ordering::SeqCst);
    let old_timeout = st.sock.read_timeout().ok().flatten();
    let ok = if wait { st.sock.set_read_timeout(Some(TICKET_WAIT)).is_ok() } else { st.sock.set_nonblocking(true).is_ok() };
    if ok {
        loop {
            match st.conn.read_tls(&mut st.sock) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if st.conn.process_new_packets().is_err() {
                        break;
                    }
                    if wait && tickets.received.load(Ordering::SeqCst) > before {
                        break;
                    }
                }
            }
        }
    }
    if wait {
        let _ = st.sock.set_read_timeout(old_timeout);
        if tickets.received.load(Ordering::SeqCst) == before {
            tickets.none_on_data.store(true, Ordering::SeqCst);
        }
    } else {
        let _ = st.sock.set_nonblocking(false);
    }
}

/// For certificates the person chose to trust: any certificate is accepted, but the handshake
/// signatures are still checked.
#[derive(Debug)]
struct AcceptAnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn looks_like_cert_error(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("certificate") || m.contains("zertifikat") || m.contains("untrusted") || m.contains("0x800b") || m.contains("trust")
}

fn perm_string(is_dir: bool, is_link: bool, mode: u32) -> String {
    let mut s = String::with_capacity(10);
    s.push(if is_link { 'l' } else if is_dir { 'd' } else { '-' });
    for shift in [6, 3, 0] {
        let b = (mode >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

fn unix(t: SystemTime) -> Option<i64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64).filter(|s| *s > 0)
}

struct PasswordPrompt(String);
impl ssh2::KeyboardInteractivePrompt for PasswordPrompt {
    fn prompt<'a>(&mut self, _u: &str, _i: &str, prompts: &[ssh2::Prompt<'a>]) -> Vec<String> {
        prompts.iter().map(|_| self.0.clone()).collect()
    }
}

fn ftp_err(e: suppaftp::FtpError) -> String {
    match e {
        suppaftp::FtpError::UnexpectedResponse(r) => {
            let body = String::from_utf8_lossy(&r.body).trim().to_string();
            let code = r.status.code().to_string();
            if body.starts_with(&code) {
                body
            } else {
                format!("{code} {body}")
            }
        }
        other => other.to_string(),
    }
}

fn ssh_err(e: ssh2::Error) -> String {
    e.message().to_string()
}

impl Client {
    pub fn connect(site: &Site, opts: &ConnectOpts, log: Log) -> Result<Client, ConnectError> {
        let host = site.host.trim();
        let port = site.effective_port();
        if host.is_empty() {
            return Err(ConnectError::Other(t("ftp.remote.no_host").into()));
        }
        let user = site.effective_user();
        let pass = opts.password_override.clone().unwrap_or_else(|| site.effective_password());
        log(LogKind::Status, tf("ftp.remote.connecting", &[("host", &host), ("port", &port), ("proto", &site.protocol.label())]));
        match site.protocol {
            Protocol::Sftp => Self::connect_sftp(site, host, port, &user, &pass, opts, log),
            _ => Self::connect_ftp(site, host, port, &user, &pass, opts, log),
        }
    }

    fn connect_ftp(
        site: &Site,
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
        opts: &ConnectOpts,
        log: Log,
    ) -> Result<Client, ConnectError> {
        let timeout = opts.timeout;
        let tickets = Arc::new(Tickets::default());
        let accept_any = site.accept_any_cert || opts.cert_accepted;
        let cert_key = format!("ftps:{host}:{port}");
        let map_tls = |e: String| {
            if looks_like_cert_error(&e) {
                ConnectError::CertUntrusted { key: cert_key.clone(), message: e }
            } else {
                ConnectError::Other(tf("ftp.remote.tls_error", &[("err", &e)]))
            }
        };
        let plain = || -> Result<RustlsFtpStream, ConnectError> {
            let s = tcp(host, port, timeout).map_err(ConnectError::Other)?;
            RustlsFtpStream::connect_with_stream(s).map_err(|e| ConnectError::Other(ftp_err(e)))
        };
        let mut ftp: RustlsFtpStream = match site.protocol {
            Protocol::FtpsImplicit => {
                let addr = resolve(host, port).map_err(ConnectError::Other)?;
                let c = tls_connector(accept_any, &tickets).map_err(ConnectError::Other)?;
                #[allow(deprecated)]
                let f = RustlsFtpStream::connect_secure_implicit(addr, c, host).map_err(|e| map_tls(ftp_err(e)))?;
                let _ = f.get_ref().set_read_timeout(Some(timeout));
                let _ = f.get_ref().set_write_timeout(Some(timeout));
                f
            }
            _ => plain()?,
        };
        log(LogKind::Status, t("ftp.remote.connected_wait_welcome").into());
        if let Some(w) = ftp.get_welcome_msg() {
            for l in w.lines().take(6) {
                log(LogKind::Reply, l.to_string());
            }
        }
        // Default "use explicit FTP over TLS if available": plain FTP sites
        // try AUTH TLS first and only fall back when the server refuses it.
        if matches!(site.protocol, Protocol::Ftp | Protocol::FtpsExplicit) {
            log(LogKind::Command, "AUTH TLS".into());
            let c = tls_connector(accept_any, &tickets).map_err(ConnectError::Other)?;
            match ftp.into_secure(c, host) {
                Ok(f) => {
                    ftp = f;
                    log(LogKind::Status, t("ftp.remote.tls_established").into());
                }
                Err(suppaftp::FtpError::UnexpectedResponse(r)) if site.protocol == Protocol::Ftp => {
                    log(LogKind::Reply, ftp_err(suppaftp::FtpError::UnexpectedResponse(r)));
                    log(LogKind::Status, t("ftp.remote.no_tls").into());
                    ftp = plain()?;
                }
                Err(e) => return Err(map_tls(ftp_err(e))),
            }
        }
        let t = timeout;
        ftp = ftp.passive_stream_builder(move |addr| {
            let s = TcpStream::connect_timeout(&addr, t).map_err(suppaftp::FtpError::ConnectionError)?;
            let _ = s.set_read_timeout(Some(t));
            let _ = s.set_write_timeout(Some(t));
            Ok(s)
        });
        ftp.set_passive_nat_workaround(true);
        if site.transfer_mode == TransferMode::Active {
            ftp = ftp.active_mode(timeout);
        }
        log(LogKind::Command, format!("USER {user}"));
        log(LogKind::Command, "PASS ********".into());
        if let Err(e) = ftp.login(user, pass) {
            let m = ftp_err(e);
            log(LogKind::Error, m.clone());
            return Err(ConnectError::Auth(m));
        }
        log(LogKind::Reply, crate::i18n::t("ftp.remote.logged_in_reply").into());
        let _ = ftp.opts("UTF8", Some("ON"));
        ftp.transfer_type(suppaftp::types::FileType::Binary)
            .map_err(|e| ConnectError::Other(ftp_err(e)))?;
        // asked once per connection; a server without FEAT simply gets its folders listed
        let info = FtpInfo { quick_stat: ftp.feat().map(|f| offers_quick_stat(&f)).unwrap_or(false) };
        Ok(Client::Ftp(Box::new(ftp), tickets, info))
    }

    fn connect_sftp(
        site: &Site,
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
        opts: &ConnectOpts,
        log: Log,
    ) -> Result<Client, ConnectError> {
        use base64::Engine;
        let stream = tcp(host, port, opts.timeout).map_err(ConnectError::Other)?;
        let mut sess = ssh2::Session::new().map_err(|e| ConnectError::Other(ssh_err(e)))?;
        sess.set_tcp_stream(stream);
        sess.set_timeout(opts.timeout.as_millis().min(u32::MAX as u128) as u32);
        sess.handshake().map_err(|e| ConnectError::Other(format!("SSH-Handshake: {}", ssh_err(e))))?;
        // keep the connection alive while it waits in the pool (SSH keep-alive every 30 s)
        sess.set_keepalive(true, 30);
        let fp = sess
            .host_key_hash(ssh2::HashType::Sha256)
            .map(|h| format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(h)))
            .unwrap_or_default();
        let key = format!("sftp:{host}:{port}");
        let known = known_hosts_check(&sess, host, port);
        match hostkey_verdict(known, opts.known_hostkey.as_deref(), &fp) {
            HostKeyVerdict::Accept => {}
            HostKeyVerdict::Ask => return Err(ConnectError::HostKeyUnknown { key, fingerprint: fp }),
            HostKeyVerdict::Refuse => {
                // known_hosts decides first: name it when it is the one that refused
                let old = match (known, &opts.known_hostkey) {
                    (KnownHosts::NotFound, Some(k)) => k.clone(),
                    _ => "~/.ssh/known_hosts".into(),
                };
                return Err(ConnectError::HostKeyChanged { key, fingerprint: fp, old });
            }
        }
        log(LogKind::Status, tf("ftp.remote.hostkey_confirmed", &[("fp", &fp)]));
        let user = if user == "anonymous" && site.logon != Logon::Anonymous { site.user.as_str() } else { user };
        let with_key = site.logon == Logon::KeyFile && !site.key_file.is_empty();
        let offered = sess.auth_methods(user).map(str::to_string).unwrap_or_default();
        let mut last_err = None;
        for step in sftp_auth_steps(with_key, pass.is_empty()) {
            if sess.authenticated() {
                break;
            }
            let r = match step {
                // the typed text is the key's passphrase here, and the password below
                AuthStep::Key => sess.userauth_pubkey_file(user, None, Path::new(&site.key_file), if pass.is_empty() { None } else { Some(pass) }),
                AuthStep::Agent => sess.userauth_agent(user),
                AuthStep::Password => sess.userauth_password(user, pass),
                AuthStep::KeyboardInteractive => sess.userauth_keyboard_interactive(user, &mut PasswordPrompt(pass.to_string())),
            };
            if let Err(e) = r {
                last_err = Some(e);
            }
        }
        if !sess.authenticated() {
            if let Some(hint) = sftp_auth_hint(&offered, with_key) {
                return Err(ConnectError::KeyOnly(hint));
            }
            return Err(ConnectError::Auth(last_err.map(ssh_err).unwrap_or_default()));
        }
        log(LogKind::Status, tf("ftp.remote.logged_in_as", &[("user", &user)]));
        let sftp = sess.sftp().map_err(|e| ConnectError::Other(format!("SFTP: {}", ssh_err(e))))?;
        Ok(Client::Sftp { _sess: sess, sftp })
    }

    pub fn pwd(&mut self) -> Result<String, String> {
        match self {
            Client::Ftp(f, ..) => f.pwd().map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp
                .realpath(Path::new("."))
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .map_err(ssh_err),
        }
    }

    pub fn list(&mut self, dir: &str) -> Result<Vec<Entry>, String> {
        let mut out = match self {
            Client::Ftp(f, ..) => {
                f.cwd(dir).map_err(ftp_err)?;
                match f.mlsd(None) {
                    Ok(lines) => lines.iter().filter_map(|l| parse_mlsd_line(l)).collect(),
                    Err(_) => {
                        let lines = f.list(None).map_err(ftp_err)?;
                        lines.iter().filter_map(|l| parse_list_line(l)).collect()
                    }
                }
            }
            Client::Sftp { sftp, .. } => {
                let items = sftp.readdir(Path::new(dir)).map_err(ssh_err)?;
                let mut v = Vec::new();
                for (p, st) in items {
                    // the server's own name: on Windows `file_name` would cut it at a backslash
                    let name = listed_name(dir, &p.to_string_lossy());
                    let mode = st.perm.unwrap_or(0);
                    let is_link = mode & 0o170000 == 0o120000;
                    let mut is_dir = st.is_dir();
                    let mut size = st.size.unwrap_or(0);
                    if is_link {
                        if let Ok(t) = sftp.stat(Path::new(&join(dir, &name))) {
                            is_dir = t.is_dir();
                            size = t.size.unwrap_or(size);
                        }
                    }
                    v.push(Entry {
                        name,
                        is_dir,
                        is_link,
                        size,
                        modified: st.mtime.map(|m| m as i64),
                        perms: perm_string(is_dir, is_link, mode),
                        owner: format!("{} {}", st.uid.unwrap_or(0), st.gid.unwrap_or(0)),
                    });
                }
                v
            }
        };
        out.retain(|e| listable(&e.name, cfg!(windows)));
        Ok(out)
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.mkdir(path).map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp.mkdir(Path::new(path), 0o755).map_err(ssh_err),
        }
    }

    /// Creates every missing folder of `path`.
    pub fn mkdir_all(&mut self, path: &str) -> Result<(), String> {
        if path == "/" || path.is_empty() {
            return Ok(());
        }
        if self.is_dir(path) {
            return Ok(());
        }
        let p = parent(path);
        if p != path {
            self.mkdir_all(&p)?;
        }
        match self.mkdir(path) {
            Ok(()) => Ok(()),
            Err(e) => {
                if self.is_dir(path) {
                    Ok(())
                } else {
                    Err(e)
                }
            }
        }
    }

    pub fn is_dir(&mut self, path: &str) -> bool {
        match self {
            Client::Ftp(f, ..) => f.cwd(path).is_ok(),
            Client::Sftp { sftp, .. } => sftp.stat(Path::new(path)).map(|s| s.is_dir()).unwrap_or(false),
        }
    }

    pub fn delete_file(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.rm(path).map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp.unlink(Path::new(path)).map_err(ssh_err),
        }
    }

    pub fn remove_dir(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.rmdir(path).map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp.rmdir(Path::new(path)).map_err(ssh_err),
        }
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.rename(from, to).map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp.rename(Path::new(from), Path::new(to), None).map_err(ssh_err),
        }
    }

    pub fn chmod(&mut self, path: &str, mode: u32) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.site(format!("CHMOD {:o} {}", mode, path)).map(|_| ()).map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp
                .setstat(
                    Path::new(path),
                    ssh2::FileStat { size: None, uid: None, gid: None, perm: Some(mode), atime: None, mtime: None },
                )
                .map_err(ssh_err),
        }
    }

    /// Whether one file can be asked about without listing its folder (always on SFTP).
    #[cfg(test)]
    pub fn quick_stat(&self) -> bool {
        match self {
            Client::Ftp(_, _, info) => info.quick_stat,
            Client::Sftp { .. } => true,
        }
    }

    /// Size and time of one remote file, if it exists.
    pub fn stat(&mut self, path: &str) -> Option<Entry> {
        // FTP with SIZE and MDTM: two short questions instead of the folder's whole listing over
        // a data connection of its own. A folder has no SIZE and counts as "no such file" here.
        if let Client::Ftp(f, _, FtpInfo { quick_stat: true }) = self {
            match f.size(path) {
                Ok(size) => {
                    let modified = f.mdtm(path).ok().and_then(|d| utc_secs(d.year() as i32, d.month() as u32, d.day() as u32, d.hour() as u32, d.minute() as u32, d.second() as u32));
                    return Some(Entry { name: file_name(path), is_dir: false, is_link: false, size: size as u64, modified, perms: String::new(), owner: String::new() });
                }
                Err(e) if says_missing(&e) => return None,
                // anything else (the command refused after all): find out the long way
                Err(_) => {}
            }
        }
        match self {
            Client::Ftp(..) => {
                let dir = parent(path);
                let name = file_name(path);
                self.list(&dir).ok()?.into_iter().find(|e| e.name == name)
            }
            Client::Sftp { sftp, .. } => sftp.stat(Path::new(path)).ok().map(|st| Entry {
                name: file_name(path),
                is_dir: st.is_dir(),
                is_link: false,
                size: st.size.unwrap_or(0),
                modified: st.mtime.map(|m| m as i64),
                perms: String::new(),
                owner: String::new(),
            }),
        }
    }

    pub fn keepalive(&mut self) -> Result<(), String> {
        match self {
            Client::Ftp(f, ..) => f.noop().map_err(ftp_err),
            Client::Sftp { sftp, .. } => sftp.realpath(Path::new(".")).map(|_| ()).map_err(ssh_err),
        }
    }

    pub fn quit(&mut self) {
        if let Client::Ftp(f, ..) = self {
            let _ = f.quit();
        }
    }

    /// Download `remote` into `local`, starting at `offset` (resume). `progress` gets the bytes
    /// written so far and returns false to stop.
    pub fn download(
        &mut self,
        remote: &str,
        local: &Path,
        offset: u64,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), String> {
        let mut file = if offset > 0 {
            let mut f = std::fs::OpenOptions::new().write(true).open(local).map_err(local_err)?;
            f.set_len(offset).map_err(local_err)?;
            f.seek(SeekFrom::Start(offset)).map_err(local_err)?;
            f
        } else {
            std::fs::File::create(local).map_err(|e| local_err(tf("ftp.remote.create_failed", &[("path", &local.display()), ("err", &e)])))?
        };
        let mut done = offset;
        match self {
            Client::Ftp(f, ..) => {
                if offset > 0 {
                    f.resume_transfer(offset as usize).map_err(ftp_err)?;
                }
                let mut s = f.retr_as_stream(remote).map_err(ftp_err)?;
                if !pump(&mut s, &mut file, &mut done, Local::Target, progress)? {
                    let _ = f.abort(s);
                    return Err(CANCELLED.into());
                }
                s.finish().map_err(ftp_err)?;
            }
            Client::Sftp { sftp, .. } => {
                let mut r = sftp.open(Path::new(remote)).map_err(ssh_err)?;
                if offset > 0 {
                    r.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
                }
                if !pump(&mut r, &mut file, &mut done, Local::Target, progress)? {
                    return Err(CANCELLED.into());
                }
            }
        }
        file.flush().map_err(local_err)?;
        Ok(())
    }

    pub fn upload(
        &mut self,
        local: &Path,
        remote: &str,
        offset: u64,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), String> {
        let mut file = std::fs::File::open(local).map_err(|e| local_err(format!("{}: {e}", local.display())))?;
        if offset > 0 {
            file.seek(SeekFrom::Start(offset)).map_err(local_err)?;
        }
        let mut done = offset;
        match self {
            Client::Ftp(f, tickets, _) => {
                let mut s = if offset > 0 {
                    f.append_with_stream(remote).map_err(ftp_err)?
                } else {
                    f.put_with_stream(remote).map_err(ftp_err)?
                };
                if !pump(&mut file, &mut s, &mut done, Local::Source, progress)? {
                    let _ = f.abort(s);
                    return Err(CANCELLED.into());
                }
                pick_up_tickets(s.get_mut(), tickets);
                s.finish().map_err(ftp_err)?;
            }
            Client::Sftp { sftp, .. } => {
                use ssh2::{OpenFlags, OpenType};
                // Resuming writes at the offset itself: the APPEND flag is ignored by some servers,
                // and the write position of a newly opened file is its start.
                let flags = if offset > 0 {
                    OpenFlags::WRITE
                } else {
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE
                };
                let mut w = sftp.open_mode(Path::new(remote), flags, 0o644, OpenType::File).map_err(ssh_err)?;
                if offset > 0 {
                    w.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
                }
                if !pump(&mut file, &mut w, &mut done, Local::Source, progress)? {
                    return Err(CANCELLED.into());
                }
                w.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    // ---- careful variants for agents (no link following, errors kept apart from "not there")

    /// One entry without following a link. Ok(None) = it does not exist; Err = could not find out.
    /// On FTP a name that differs only in case counts as existing (servers on Windows treat it as the same).
    pub fn lstat_checked(&mut self, path: &str) -> Result<Option<Entry>, String> {
        match self {
            Client::Ftp(..) => {
                let name = file_name(path);
                let list = self.list(&parent(path))?;
                if let Some(e) = list.iter().find(|e| e.name == name) {
                    return Ok(Some(e.clone()));
                }
                Ok(list.into_iter().find(|e| e.name.to_lowercase() == name.to_lowercase()))
            }
            Client::Sftp { sftp, .. } => match sftp.lstat(Path::new(path)) {
                Ok(st) => {
                    let is_link = st.file_type().is_symlink();
                    Ok(Some(Entry {
                        name: file_name(path),
                        is_dir: st.is_dir() && !is_link,
                        is_link,
                        size: st.size.unwrap_or(0),
                        modified: st.mtime.map(|m| m as i64),
                        perms: String::new(),
                        owner: String::new(),
                    }))
                }
                // SSH_FX_NO_SUCH_FILE
                Err(e) if matches!(e.code(), ssh2::ErrorCode::SFTP(2)) => Ok(None),
                Err(e) => Err(ssh_err(e)),
            },
        }
    }

    /// Where a path really is (links resolved); only SFTP can tell.
    pub fn realpath(&mut self, path: &str) -> Option<String> {
        match self {
            Client::Ftp(..) => None,
            Client::Sftp { sftp, .. } => sftp.realpath(Path::new(path)).ok().map(|p| p.to_string_lossy().replace('\\', "/")),
        }
    }

    /// Reads a remote file into `w`, at most `limit` bytes (more = error). Returns the bytes read.
    pub fn read_into(&mut self, remote: &str, w: &mut dyn Write, limit: u64) -> Result<u64, String> {
        let mut done = 0u64;
        let mut buf = vec![0u8; BUF];
        let mut copy = |r: &mut dyn Read, w: &mut dyn Write| -> Result<bool, String> {
            loop {
                let n = r.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    return Ok(true);
                }
                done += n as u64;
                if done > limit {
                    return Ok(false);
                }
                w.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            }
        };
        match self {
            Client::Ftp(f, ..) => {
                let mut s = f.retr_as_stream(remote).map_err(ftp_err)?;
                if !copy(&mut s, w)? {
                    let _ = f.abort(s);
                    return Err(t("ftp.remote.too_big").into());
                }
                s.finish().map_err(ftp_err)?;
            }
            Client::Sftp { sftp, .. } => {
                let mut r = sftp.open(Path::new(remote)).map_err(ssh_err)?;
                if !copy(&mut r, w)? {
                    return Err(t("ftp.remote.too_big").into());
                }
            }
        }
        w.flush().map_err(|e| e.to_string())?;
        Ok(done)
    }

    /// Writes `r` to a remote file. `exclusive` = refuse when it exists (SFTP checks this on the server;
    /// FTP has no such command, the caller checks right before).
    pub fn write_from(&mut self, r: &mut dyn Read, remote: &str, exclusive: bool) -> Result<u64, String> {
        let mut done = 0u64;
        match self {
            Client::Ftp(f, tickets, _) => {
                let mut s = f.put_with_stream(remote).map_err(ftp_err)?;
                pump(r, &mut s, &mut done, Local::Neither, &mut |_| true)?;
                pick_up_tickets(s.get_mut(), tickets);
                s.finish().map_err(ftp_err)?;
            }
            Client::Sftp { sftp, .. } => {
                use ssh2::{OpenFlags, OpenType};
                let flags = if exclusive {
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE
                } else {
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE
                };
                let mut w = sftp.open_mode(Path::new(remote), flags, 0o644, OpenType::File).map_err(ssh_err)?;
                pump(r, &mut w, &mut done, Local::Neither, &mut |_| true)?;
                w.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok(done)
    }
}

/// One MLSD line ("type=file;size=12;modify=20240101120000;UNIX.mode=0644; name").
pub fn parse_mlsd_line(line: &str) -> Option<Entry> {
    let fl = ListParser::parse_mlsd(line).ok()?;
    let facts = line.split(' ').next().unwrap_or("").to_lowercase();
    let fact = |k: &str| {
        facts
            .split(';')
            .find_map(|f| f.strip_prefix(k).and_then(|v| v.strip_prefix('=')).map(|v| v.to_string()))
    };
    let mode = fact("unix.mode").and_then(|m| u32::from_str_radix(&m, 8).ok());
    let perms = mode
        .map(|m| perm_string(fl.is_directory(), fl.is_symlink(), m))
        .or_else(|| fact("perm"))
        .unwrap_or_default();
    let owner = match (fact("unix.owner").or_else(|| fact("unix.ownername")), fact("unix.group").or_else(|| fact("unix.groupname"))) {
        (Some(o), Some(g)) => format!("{o} {g}"),
        (Some(o), None) => o,
        _ => String::new(),
    };
    Some(Entry {
        name: fl.name().to_string(),
        is_dir: fl.is_directory(),
        is_link: fl.is_symlink(),
        size: fl.size() as u64,
        modified: unix(fl.modified()),
        perms,
        owner,
    })
}

/// Parses one LIST line (Unix or DOS style) into an entry, keeping the owner/group text.
pub fn parse_list_line(line: &str) -> Option<Entry> {
    let fl = ListParser::parse_posix(line).or_else(|_| ListParser::parse_dos(line)).ok()?;
    let mut perms = String::new();
    let mut owner = String::new();
    let toks: Vec<&str> = line.split_whitespace().collect();
    if line.len() > 10 && matches!(line.as_bytes()[0], b'd' | b'-' | b'l') && toks.len() > 4 {
        perms = toks[0].to_string();
        owner = format!("{} {}", toks[2], toks[3]);
    } else if fl.is_file() && !fl.can_read(PosixPexQuery::Owner) {
        perms = "-".into();
    }
    Some(Entry {
        name: fl.name().to_string(),
        is_dir: fl.is_directory(),
        is_link: fl.is_symlink(),
        size: fl.size() as u64,
        modified: unix(fl.modified()),
        perms,
        owner,
    })
}

/// Marks an error as this computer's (file in use, no access, disk full) rather than the
/// server's or the connection's: such a transfer fails at once and nothing is learned from it.
pub const LOCAL_ERR: &str = "LOCAL:";

/// Which end of a copy is the file on this computer (its errors are marked, see `local_err`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Local {
    Source,
    Target,
    Neither,
}

/// Copies `from` into `to` until the source ends. `done` counts the bytes on; `seen` gets the
/// count after every block and returns false to stop. `Ok(true)` = copied to the end.
fn pump(from: &mut dyn Read, to: &mut dyn Write, done: &mut u64, local: Local, seen: &mut dyn FnMut(u64) -> bool) -> Result<bool, String> {
    let err = |e: std::io::Error, side: Local| if local == side { local_err(e) } else { e.to_string() };
    let mut buf = vec![0u8; BUF];
    loop {
        let n = from.read(&mut buf).map_err(|e| err(e, Local::Source))?;
        if n == 0 {
            return Ok(true);
        }
        to.write_all(&buf[..n]).map_err(|e| err(e, Local::Target))?;
        *done += n as u64;
        if !seen(*done) {
            return Ok(false);
        }
    }
}

pub fn local_err(e: impl std::fmt::Display) -> String {
    format!("{LOCAL_ERR}{e}")
}

/// Error value for "the person stopped it" (never shown as is; see `shown_error`).
pub const CANCELLED: &str = "\u{18}cancelled";

/// An error text as it may appear on screen: the cancel marker in the current language.
pub fn shown_error(e: &str) -> String {
    if e == CANCELLED { crate::i18n::t("ftp.sess.cancelled").to_string() } else { e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_listed_file_is_what_follows_its_folder() {
        // on Windows the SSH library joins folder and name with a backslash
        assert_eq!(listed_name("/public_html", "/public_html\\index.php"), "index.php");
        assert_eq!(listed_name("/public_html", "/public_html/index.php"), "index.php");
        assert_eq!(listed_name("/", "/public_html"), "public_html");
        assert_eq!(listed_name("/a/", "/a/b.txt"), "b.txt");
        // a backslash that belongs to the name stays in it
        assert_eq!(listed_name("/a", "/a/odd\\name"), "odd\\name");
        assert_eq!(listed_name("/a", "/a\\odd\\name"), "odd\\name");
    }

    #[test]
    fn a_listed_name_that_would_leave_its_folder_is_not_shown() {
        for windows in [false, true] {
            assert!(listable("notes.txt", windows));
            assert!(listable("..hidden", windows));
            assert!(!listable("", windows));
            assert!(!listable(".", windows));
            assert!(!listable("..", windows));
            assert!(!listable("../../etc/cron.d/x", windows));
            assert!(!listable("a\0b", windows));
        }
        // a backslash or a colon is part of a name on the server, but a path on Windows
        assert!(listable("a\\b", false));
        assert!(listable("12:30.log", false));
        assert!(!listable("..\\..\\Startup\\x.cmd", true));
        assert!(!listable("C:x", true));
    }

    fn ed25519_blob(fill: u8) -> Vec<u8> {
        let mut b = vec![0, 0, 0, 11];
        b.extend_from_slice(b"ssh-ed25519");
        b.extend_from_slice(&[0, 0, 0, 32]);
        b.extend_from_slice(&[fill; 32]);
        b
    }

    #[test]
    fn known_hosts_lines_libssh2_cannot_read_do_not_hide_the_others() {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(ed25519_blob(7));
        let text = format!("# comment\n@revoked * ssh-rsa AAAAbroken\nnot a valid line at all\nweb01.example.com ssh-ed25519 {b64}\n");
        assert_eq!(check_known_hosts(&text, "web01.example.com", 22, &ed25519_blob(7)), KnownHosts::Match);
        assert_eq!(check_known_hosts(&text, "web01.example.com", 22, &ed25519_blob(9)), KnownHosts::Mismatch);
        assert_eq!(check_known_hosts(&text, "other.example.com", 22, &ed25519_blob(7)), KnownHosts::NotFound);
    }

    #[test]
    fn a_key_only_server_says_so_instead_of_a_wrong_password() {
        assert_eq!(sftp_auth_hint("publickey", false), Some(crate::i18n::t("ftp.remote.key_only").to_string()));
        assert_eq!(sftp_auth_hint("publickey,password", false), None);
        assert_eq!(sftp_auth_hint("publickey,keyboard-interactive", false), None);
        // with a key the passphrase (or the key itself) was the problem: no hint about keys
        assert_eq!(sftp_auth_hint("publickey", true), None);
    }

    #[test]
    fn sftp_login_tries_the_password_after_a_refused_key() {
        use AuthStep::*;
        assert_eq!(sftp_auth_steps(true, false), vec![Key, Password, KeyboardInteractive]);
        assert_eq!(sftp_auth_steps(true, true), vec![Key]);
        assert_eq!(sftp_auth_steps(false, true), vec![Agent]);
        assert_eq!(sftp_auth_steps(false, false), vec![Password, KeyboardInteractive]);
    }

    #[test]
    fn hostkey_verdict_table() {
        use HostKeyVerdict::*;
        assert_eq!(hostkey_verdict(KnownHosts::Match, None, "SHA256:a"), Accept);
        assert_eq!(hostkey_verdict(KnownHosts::Mismatch, None, "SHA256:a"), Refuse);
        assert_eq!(hostkey_verdict(KnownHosts::Mismatch, Some("SHA256:a"), "SHA256:a"), Refuse);
        assert_eq!(hostkey_verdict(KnownHosts::NotFound, Some("SHA256:a"), "SHA256:a"), Accept);
        assert_eq!(hostkey_verdict(KnownHosts::NotFound, Some("SHA256:old"), "SHA256:a"), Refuse);
        assert_eq!(hostkey_verdict(KnownHosts::NotFound, None, "SHA256:a"), Ask);
    }

    #[test]
    fn cancel_marker_is_shown_translated() {
        let _g = crate::i18n::TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for l in crate::i18n::Lang::ALL {
            crate::i18n::set_lang(l);
            assert_eq!(shown_error(CANCELLED), crate::i18n::t_in(l, "ftp.sess.cancelled"));
        }
        crate::i18n::set_lang(crate::i18n::Lang::En);
        assert_eq!(shown_error("530 Login incorrect"), "530 Login incorrect");
    }

    /// Server that refuses TLS data connections which don't resume the TLS session, like vsftpd
    /// with require_ssl_reuse (OSULZER_CONNECT_TEST_FTPS_REUSE=host:port:user:pass). Uploads in a row
    /// never read from their data connection, yet each one must still resume the session.
    #[test]
    fn uploads_in_a_row_resume_the_tls_session() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTPS_REUSE") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let opts = ConnectOpts { timeout: Duration::from_secs(10), cert_accepted: true, ..Default::default() };
        let mut c = Client::connect(&site, &opts, &mut |_, _| {}).unwrap_or_else(|e| panic!("{e:?}"));
        let dir = format!("/oftp-reuse-client-{}", std::process::id());
        c.mkdir(&dir).unwrap();
        for n in 0..20 {
            let data = format!("upload {n}");
            let r = c.write_from(&mut data.as_bytes(), &join(&dir, &format!("f{n}.dat")), false);
            assert!(r.is_ok(), "upload {n}: {r:?}");
        }
        assert_eq!(c.list(&dir).unwrap().len(), 20);
        for n in 0..20 {
            c.delete_file(&join(&dir, &format!("f{n}.dat"))).unwrap();
        }
        c.remove_dir(&dir).unwrap();
    }

    #[test]
    fn bytes_are_copied_to_the_end_or_until_told_to_stop() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("gone"))
            }
        }
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("full"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let data: Vec<u8> = (0..BUF * 2 + 100).map(|i| i as u8).collect();
        // to the end: the count goes on from where it stood, and is reported after every block
        let (mut out, mut done, mut seen) = (Vec::new(), 50u64, Vec::new());
        let whole = pump(&mut &data[..], &mut out, &mut done, Local::Neither, &mut |n| {
            seen.push(n);
            true
        });
        assert_eq!(whole, Ok(true));
        assert_eq!(out, data);
        assert_eq!(done, 50 + data.len() as u64);
        assert_eq!(seen.last(), Some(&done));
        assert!(seen.len() >= 3 && seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
        // told to stop after the first block: what was read is written, nothing more is read
        let (mut out, mut done) = (Vec::new(), 0u64);
        assert_eq!(pump(&mut &data[..], &mut out, &mut done, Local::Neither, &mut |_| false), Ok(false));
        assert_eq!(out.len() as u64, done);
        assert!(done > 0 && done < data.len() as u64);
        // an error of the local file is marked as local, one of the server is not
        let mut n = 0;
        let e = pump(&mut Broken, &mut Vec::new(), &mut n, Local::Source, &mut |_| true).unwrap_err();
        assert!(e.starts_with(LOCAL_ERR) && e.ends_with("gone"), "{e}");
        let e = pump(&mut Broken, &mut Vec::new(), &mut n, Local::Target, &mut |_| true).unwrap_err();
        assert_eq!(e, "gone");
        let e = pump(&mut &data[..], &mut Broken, &mut n, Local::Target, &mut |_| true).unwrap_err();
        assert!(e.starts_with(LOCAL_ERR) && e.ends_with("full"), "{e}");
        let e = pump(&mut &data[..], &mut Broken, &mut n, Local::Source, &mut |_| true).unwrap_err();
        assert_eq!(e, "full");
    }

    #[test]
    fn the_features_answer_decides_about_single_file_questions() {
        let feat = |names: &[&str]| names.iter().map(|n| (n.to_string(), None)).collect::<std::collections::HashMap<String, Option<String>>>();
        assert!(offers_quick_stat(&feat(&["MDTM", "SIZE", "UTF8"])));
        assert!(offers_quick_stat(&feat(&["size", " Mdtm"])));
        assert!(!offers_quick_stat(&feat(&["SIZE", "UTF8"])));
        assert!(!offers_quick_stat(&feat(&[])));
        // 550 is "no such file"; any other answer is not taken as that
        let answer = |code: u32| suppaftp::FtpError::UnexpectedResponse(suppaftp::types::Response::new(suppaftp::Status::from(code), vec![]));
        assert!(says_missing(&answer(550)));
        assert!(!says_missing(&answer(500)));
        assert!(!says_missing(&answer(421)));
        assert_eq!(utc_secs(1970, 1, 2, 0, 0, 1), Some(86401));
        assert_eq!(utc_secs(2024, 2, 30, 0, 0, 0), None);
    }

    /// Against the test server (OSULZER_CONNECT_TEST_FTP=host:port:user:pass, with /a/file1.bin):
    /// asking about one file gives what the folder's listing says about it.
    #[test]
    fn live_one_file_is_asked_about_without_listing() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTP") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let opts = ConnectOpts { timeout: Duration::from_secs(20), cert_accepted: true, ..Default::default() };
        let mut c = Client::connect(&site, &opts, &mut |_, _| {}).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(c.quick_stat(), "the test server offers SIZE and MDTM");
        let one = c.stat("/a/file1.bin").expect("the file is there");
        let listed = c.list("/a").unwrap().into_iter().find(|e| e.name == "file1.bin").unwrap();
        assert_eq!((one.name.as_str(), one.is_dir, one.size, one.modified), ("file1.bin", false, listed.size, listed.modified));
        assert_eq!(one.size, 1_500_000);
        assert!(c.stat("/a/no-such-file.bin").is_none());
        // a folder is not a file to overwrite or resume
        assert!(c.stat("/a").is_none_or(|e| e.is_dir));
        // and the connection is still good for the next command
        assert!(c.list("/").is_ok());
    }

    /// Against the test server: what asking about one file costs with and without the folder's
    /// listing, in a folder of 300 files. Prints the times; run with --nocapture to see them.
    #[test]
    fn live_cost_of_asking_about_one_file() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTP") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let opts = ConnectOpts { timeout: Duration::from_secs(20), cert_accepted: true, ..Default::default() };
        let mut c = Client::connect(&site, &opts, &mut |_, _| {}).unwrap_or_else(|e| panic!("{e:?}"));
        let dir = format!("/stat-cost-{}", std::process::id());
        c.mkdir_all(&dir).unwrap();
        let local = std::env::temp_dir().join(format!("oc-stat-cost-{}.txt", std::process::id()));
        std::fs::write(&local, b"x").unwrap();
        for n in 0..300 {
            c.upload(&local, &join(&dir, &format!("f{n}.txt")), 0, &mut |_| true).unwrap();
        }
        let rounds = 100;
        let t0 = std::time::Instant::now();
        for n in 0..rounds {
            assert_eq!(c.stat(&join(&dir, &format!("f{n}.txt"))).map(|e| e.size), Some(1));
        }
        let quick = t0.elapsed();
        let t0 = std::time::Instant::now();
        for n in 0..rounds {
            let name = format!("f{n}.txt");
            assert!(c.list(&dir).unwrap().into_iter().any(|e| e.name == name));
        }
        let listed = t0.elapsed();
        println!("one file asked about {rounds} times in a folder of 300: SIZE+MDTM {quick:?}, by listing {listed:?}");
        for n in 0..300 {
            let _ = c.delete_file(&join(&dir, &format!("f{n}.txt")));
        }
        let _ = c.remove_dir(&dir);
        let _ = std::fs::remove_file(&local);
    }

    /// Read-only check against a server (OSULZER_CONNECT_TEST_FTP=host:port:user:pass):
    /// connects and lists the root and its first folders.
    #[test]
    fn live_server_lists_folders() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTP") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let site = Site { host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), password: p[3].into(), ..Default::default() };
        let opts = ConnectOpts { timeout: Duration::from_secs(20), cert_accepted: true, ..Default::default() };
        let mut log = vec![];
        let c = Client::connect(&site, &opts, &mut |k, m| log.push(format!("{k:?}: {m}")));
        let mut c = c.unwrap_or_else(|e| panic!("{e:?} {log:#?}"));
        let root = c.list("/").unwrap_or_else(|e| panic!("list /: {e}"));
        println!("/: {} entries", root.len());
        for d in root.iter().filter(|e| e.is_dir && e.name != "." && e.name != "..").take(8) {
            let p = join("/", &d.name);
            let n = c.list(&p).unwrap_or_else(|e| panic!("list {p}: {e}")).len();
            println!("{p}: {n} entries");
        }
    }
}

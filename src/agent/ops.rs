//! Carrying out what a script or agent asks for, after checking the access key. Silent: no window, no question.

use super::grant::{check_local, check_remote, need, open_local_download, open_local_read, AgentKey, Denied, LocalOpen, Right, ServerRef};
use super::secrets::Login;
use crate::ftp::convert::{site_from_session, site_from_ssh};
use crate::ftp::model::{Logon, Site};
use crate::ftp::remote::{self, Client, ConnectError, ConnectOpts, Entry};
use crate::i18n::{t, tf};
use crate::session::{Kind, Session};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Largest file `ReadText` returns.
pub const MAX_TEXT: u64 = 1024 * 1024;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Request {
    Servers,
    List { server: String, path: String },
    Stat { server: String, path: String },
    Get { server: String, remote: String, local: PathBuf, overwrite: bool },
    Put { server: String, locals: Vec<PathBuf>, remote_dir: String, overwrite: bool },
    Mkdir { server: String, path: String },
    Rename { server: String, from: String, to: String, overwrite: bool },
    Delete { server: String, path: String, recursive: bool },
    Chmod { server: String, path: String, mode: u32 },
    ReadText { server: String, path: String },
}

impl Request {
    /// Short name for the log.
    pub fn action(&self) -> &'static str {
        match self {
            Request::Servers => "servers",
            Request::List { .. } => "list",
            Request::Stat { .. } => "stat",
            Request::Get { .. } => "download",
            Request::Put { .. } => "upload",
            Request::Mkdir { .. } => "mkdir",
            Request::Rename { .. } => "rename",
            Request::Delete { .. } => "delete",
            Request::Chmod { .. } => "chmod",
            Request::ReadText { .. } => "read_text",
        }
    }
    pub fn server(&self) -> Option<&str> {
        match self {
            Request::Servers => None,
            Request::List { server, .. }
            | Request::Stat { server, .. }
            | Request::Get { server, .. }
            | Request::Put { server, .. }
            | Request::Mkdir { server, .. }
            | Request::Rename { server, .. }
            | Request::Delete { server, .. }
            | Request::Chmod { server, .. }
            | Request::ReadText { server, .. } => Some(server),
        }
    }
    pub fn path_for_log(&self) -> String {
        match self {
            Request::Servers => String::new(),
            Request::List { path, .. } | Request::Stat { path, .. } | Request::Mkdir { path, .. } | Request::Delete { path, .. } | Request::Chmod { path, .. } | Request::ReadText { path, .. } => path.clone(),
            Request::Get { remote, local, .. } => format!("{remote} -> {}", local.display()),
            Request::Put { locals, remote_dir, .. } => format!("{} -> {remote_dir}", locals.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")),
            Request::Rename { from, to, .. } => format!("{from} -> {to}"),
        }
    }
}

/// The rights a request needs.
pub fn required_rights(r: &Request) -> Vec<Right> {
    let with = |base: Right, overwrite: bool| if overwrite { vec![base, Right::Overwrite] } else { vec![base] };
    match r {
        Request::Servers | Request::List { .. } | Request::Stat { .. } | Request::ReadText { .. } => vec![Right::Read],
        Request::Get { overwrite, .. } => with(Right::Read, *overwrite),
        Request::Put { overwrite, .. } => with(Right::Upload, *overwrite),
        Request::Mkdir { .. } => vec![Right::Upload],
        Request::Rename { overwrite, .. } => with(Right::Rename, *overwrite),
        Request::Delete { .. } => vec![Right::Delete],
        Request::Chmod { .. } => vec![Right::Chmod],
    }
}

#[derive(Debug)]
pub enum OpError {
    /// The key may not do this (exit code 3).
    Denied(Denied),
    /// The call itself is wrong (exit code 2).
    Usage(String),
    /// The action failed (exit code 1).
    Failed(String),
    /// A person stopped or refused it (exit code 4; only `--ui` produces this).
    Stopped(String),
    /// The app is locked or cannot be reached (exit code 5; only `--ui` produces this).
    Unavailable(String),
}

impl OpError {
    pub fn exit_code(&self) -> i32 {
        match self {
            OpError::Failed(_) => 1,
            OpError::Usage(_) => 2,
            OpError::Denied(_) => 3,
            OpError::Stopped(_) => 4,
            OpError::Unavailable(_) => 5,
        }
    }
    pub fn message(&self) -> String {
        match self {
            OpError::Denied(d) => d.message(),
            OpError::Usage(m) | OpError::Failed(m) | OpError::Stopped(m) | OpError::Unavailable(m) => m.clone(),
        }
    }
}

impl From<Denied> for OpError {
    fn from(d: Denied) -> Self {
        OpError::Denied(d)
    }
}


/// `Folder/Name` as shown to people and written to the log.
pub fn label(r: &ServerRef) -> String {
    if r.folder.is_empty() { r.name.clone() } else { format!("{}/{}", r.folder, r.name) }
}

/// The server a session stands for, and the saved login for it. A credential session logs in with the
/// credential's user, so its login carries that user and is found by folder, name, protocol, host and port;
/// a session without credential must match the user as well.
fn server_for<'a>(s: &Session, logins: &'a [Login], default_login: &str) -> (ServerRef, Option<&'a Login>) {
    let base = ServerRef::of(s, default_login);
    let login = logins.iter().find(|l| {
        let a = &l.server;
        a.folder == base.folder
            && a.name == base.name
            && a.protocol == base.protocol
            && a.host.trim().eq_ignore_ascii_case(base.host.trim())
            && a.port == base.port
            && (!s.credential.is_empty() || a.user == base.user)
    });
    match login {
        Some(l) => (l.server.clone(), Some(l)),
        None => (base, None),
    }
}

/// The server by `Folder/Name` or by name alone (case ignored), among the servers the key may use.
/// A server the key may not use is refused without saying more about it.
#[cfg(test)]
pub fn resolve_server(sessions: &[Session], key: &AgentKey, query: &str) -> Result<(Session, ServerRef), OpError> {
    resolve_with(sessions, &[], "", key, query)
}

fn resolve_with(sessions: &[Session], logins: &[Login], default_login: &str, key: &AgentKey, query: &str) -> Result<(Session, ServerRef), OpError> {
    let q = query.trim().trim_matches('/');
    let (folder, name) = match q.rsplit_once('/') {
        Some((f, n)) => (Some(f.trim_matches('/')), n),
        None => (None, q),
    };
    let found: Vec<(&Session, ServerRef)> = sessions
        .iter()
        .filter(|s| s.kind.serves_files())
        .filter(|s| s.name.eq_ignore_ascii_case(name) && folder.is_none_or(|f| s.folder.trim_matches('/').eq_ignore_ascii_case(f)))
        .map(|s| (s, server_for(s, logins, default_login).0))
        .collect();
    if found.is_empty() {
        // A key for chosen servers gets the answer it gets for a server it was not given, so it
        // cannot find out which names exist. A key for all servers sees them anyway.
        if !matches!(key.servers, crate::agent::grant::Servers::All) {
            let asked = ServerRef { folder: folder.unwrap_or_default().to_string(), name: name.to_string(), protocol: String::new(), host: String::new(), port: 0, user: String::new() };
            return Err(OpError::Denied(Denied::Server(asked)));
        }
        return Err(OpError::Usage(tf("agents.err.server_not_found", &[("server", &query)])));
    }
    let mut granted: Vec<(&Session, ServerRef)> = found.iter().filter(|(_, r)| key.allows_server(r)).cloned().collect();
    match granted.len() {
        0 => Err(OpError::Denied(Denied::Server(found[0].1.clone()))),
        1 => {
            let (s, r) = granted.remove(0);
            Ok((s.clone(), r))
        }
        _ => {
            let list = granted.iter().map(|(_, r)| label(r)).collect::<Vec<_>>().join(", ");
            Err(OpError::Usage(tf("agents.err.server_ambiguous", &[("server", &query), ("list", &list)])))
        }
    }
}

fn entry_json(e: &Entry) -> Value {
    json!({ "name": e.name, "is_dir": e.is_dir, "size": e.size, "modified": e.modified })
}

/// What the agent part needs from a server connection. `Client` is the real one; tests use a fake.
pub trait RemoteFs {
    fn list(&mut self, dir: &str) -> Result<Vec<Entry>, String>;
    /// Without following a link. Ok(None) = does not exist; Err = could not find out.
    fn lstat(&mut self, path: &str) -> Result<Option<Entry>, String>;
    /// Where a path really is, if the server can tell (SFTP).
    fn realpath(&mut self, path: &str) -> Option<String>;
    fn mkdir_all(&mut self, path: &str) -> Result<(), String>;
    fn delete_file(&mut self, path: &str) -> Result<(), String>;
    fn remove_dir(&mut self, path: &str) -> Result<(), String>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), String>;
    fn chmod(&mut self, path: &str, mode: u32) -> Result<(), String>;
    fn read_into(&mut self, remote: &str, w: &mut dyn Write, limit: u64) -> Result<u64, String>;
    fn write_from(&mut self, r: &mut dyn Read, remote: &str, exclusive: bool) -> Result<u64, String>;
    fn keepalive(&mut self) -> Result<(), String>;
    fn quit(&mut self);
}

impl RemoteFs for Client {
    fn list(&mut self, dir: &str) -> Result<Vec<Entry>, String> {
        Client::list(self, dir)
    }
    fn lstat(&mut self, path: &str) -> Result<Option<Entry>, String> {
        self.lstat_checked(path)
    }
    fn realpath(&mut self, path: &str) -> Option<String> {
        Client::realpath(self, path)
    }
    fn mkdir_all(&mut self, path: &str) -> Result<(), String> {
        Client::mkdir_all(self, path)
    }
    fn delete_file(&mut self, path: &str) -> Result<(), String> {
        Client::delete_file(self, path)
    }
    fn remove_dir(&mut self, path: &str) -> Result<(), String> {
        Client::remove_dir(self, path)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        Client::rename(self, from, to)
    }
    fn chmod(&mut self, path: &str, mode: u32) -> Result<(), String> {
        Client::chmod(self, path, mode)
    }
    fn read_into(&mut self, remote: &str, w: &mut dyn Write, limit: u64) -> Result<u64, String> {
        Client::read_into(self, remote, w, limit)
    }
    fn write_from(&mut self, r: &mut dyn Read, remote: &str, exclusive: bool) -> Result<u64, String> {
        Client::write_from(self, r, remote, exclusive)
    }
    fn keepalive(&mut self) -> Result<(), String> {
        Client::keepalive(self)
    }
    fn quit(&mut self) {
        Client::quit(self)
    }
}

/// `path` equals `root` or lies below it (segment-wise: `/www2` is not below `/www`).
fn below(path: &str, root: &str) -> bool {
    root == "/" || path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/')))
}

/// Refuses `path` unless it really lies in the granted start folder: a link somewhere on the
/// way (or `path` itself, when it is one) may lead anywhere on the server.
///
/// With real paths (SFTP) the deepest part of `path` that exists is resolved and compared
/// with the resolved start folder; what does not exist yet is made new and holds no links.
/// Without them (FTP) no part between the start folder and `path` may be a link at all.
pub fn confine(c: &mut dyn RemoteFs, start: &str, path: &str) -> Result<(), OpError> {
    if start == "/" {
        return Ok(());
    }
    let outside = || OpError::Denied(Denied::Path(path.to_string()));
    // no start folder known: nothing is inside
    if start.is_empty() || !below(path, start) {
        return Err(outside());
    }
    let real = |c: &mut dyn RemoteFs, p: &str| c.realpath(p).and_then(|r| super::grant::normalize_remote(&r).ok());
    let mut at = path.to_string();
    match real(c, start) {
        Some(root) => loop {
            if let Some(r) = real(c, &at) {
                return if below(&r, &root) { Ok(()) } else { Err(outside()) };
            }
            if at == start {
                return Err(outside());
            }
            at = remote::parent(&at);
        },
        None => {
            while at != start {
                if look(c, &at)?.is_some_and(|e| e.is_link) {
                    return Err(outside());
                }
                at = remote::parent(&at);
            }
            Ok(())
        }
    }
}

/// The folder an entry is in, for `confine`: the entry itself may be a link the request deals
/// with as a link (deleted as one, never written through), its folder may not lead out.
pub fn holder(path: &str, start: &str) -> String {
    if path == start { path.to_string() } else { remote::parent(path) }
}

fn local_err(e: LocalOpen) -> OpError {
    match e {
        LocalOpen::Denied(d) => OpError::Denied(d),
        LocalOpen::Exists(p) => OpError::Failed(tf("agents.err.exists", &[("path", &p.display())])),
        LocalOpen::Io(m) => OpError::Failed(m),
    }
}

/// The entry at `path`; an error to find out is an error (never taken as "not there").
fn look(c: &mut dyn RemoteFs, path: &str) -> Result<Option<Entry>, OpError> {
    c.lstat(path).map_err(|e| OpError::Failed(tf("agents.err.cannot_check", &[("path", &path), ("err", &e)])))
}

/// A server a request is about: the session, the server as grants know it, and the password to use.
struct Target {
    session: Session,
    server: ServerRef,
    password: Option<String>,
}

/// The connection settings of a target. An SSH session is reached by SFTP; a credential's user wins over
/// the session's.
fn site_of(t: &Target, default_login: &str) -> Site {
    let mut site = match t.session.kind {
        Kind::Ssh => site_from_ssh(&t.session, default_login, t.password.clone()),
        _ => site_from_session(&t.session, t.password.clone()),
    };
    // the user the grant was matched with: the credential's, or the default login for a session without user
    if !t.session.credential.is_empty() || t.session.user.trim().is_empty() {
        site.user = t.server.user.clone();
    }
    site
}

/// The host keys and certificates the person accepted (ftp.json), read only: nothing is ever written here.
fn trusted() -> Vec<(String, String)> {
    let path = crate::ftp::state::FtpState::path();
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<crate::ftp::state::FtpState>(&t).ok()).map(|s| s.trusted).unwrap_or_default()
}

/// Unknown or changed host keys and untrusted certificates stop a silent request.
fn connect_error(e: ConnectError, host: &str) -> OpError {
    match e {
        ConnectError::HostKeyUnknown { .. } | ConnectError::HostKeyChanged { .. } => OpError::Failed(tf("agents.err.trust_host", &[("host", &host)])),
        ConnectError::CertUntrusted { .. } => OpError::Failed(tf("agents.err.trust_cert", &[("host", &host)])),
        ConnectError::Auth(m) | ConnectError::KeyOnly(m) | ConnectError::Other(m) => OpError::Failed(tf("agents.err.connect_failed", &[("err", &remote::shown_error(&m))])),
    }
}

/// The connection options for a site: only what the person accepted for exactly this host and port.
fn opts_for(site: &Site, trusted: &[(String, String)], timeout: Duration) -> ConnectOpts {
    let host_key = |p: &str| format!("{p}:{}:{}", site.host.trim(), site.effective_port());
    ConnectOpts {
        timeout,
        known_hostkey: trusted.iter().find(|(k, _)| *k == host_key("sftp")).map(|(_, v)| v.clone()),
        cert_accepted: trusted.iter().any(|(k, _)| *k == host_key("ftps")),
        password_override: None,
    }
}

/// A login that needs a password the key does not carry.
fn lacks_password(site: &Site, password: &Option<String>) -> bool {
    site.logon == Logon::Normal && password.is_none() && site.effective_user() != "anonymous"
}

fn connect(t: &Target, default_login: &str, timeout: Duration) -> Result<Client, OpError> {
    let site = site_of(t, default_login);
    if lacks_password(&site, &t.password) {
        return Err(OpError::Failed(t_no_password()));
    }
    let opts = opts_for(&site, &trusted(), timeout);
    let mut log = |_: remote::LogKind, _: String| {};
    Client::connect(&site, &opts, &mut log).map_err(|e| connect_error(e, site.host.trim()))
}

pub fn t_no_password() -> String {
    t("agents.err.no_password").to_string()
}

/// A server as the visible mode opens it in an agent tab: the grant's server, its start path, and the connection
/// settings with the key's own login.
pub struct Resolved {
    pub server: ServerRef,
    pub start: String,
    pub site: Site,
    /// The login needs a password the key does not carry.
    pub lacks_password: bool,
}

/// The server of a request for the visible mode, checked against the key as it is now. A server whose password the
/// key does not carry is marked (the caller refuses it as silent mode does; the person is never asked for it).
pub fn resolve_for_ui(sessions: &[Session], logins: &[Login], default_login: &str, key: &AgentKey, query: &str) -> Result<Resolved, OpError> {
    let (session, sref) = resolve_with(sessions, logins, default_login, key, query)?;
    let start = check_remote(key, &sref, "")?;
    let password = server_for(&session, logins, default_login).1.map(|l| l.password.clone());
    let t = Target { session, server: sref.clone(), password };
    let site = site_of(&t, default_login);
    let lacks_password = lacks_password(&site, &t.password);
    Ok(Resolved { server: sref, start, site, lacks_password })
}

/// A download, checked before anything is fetched: the remote path and the local file it goes to.
pub fn plan_get(key: &AgentKey, sid: &ServerRef, remote: &str, local: &Path) -> Result<(String, PathBuf), OpError> {
    let p = check_remote(key, sid, remote)?;
    // the path as given first: outside the key's folders nothing there is looked at (not even whether it is a folder)
    check_local(key, local, false)?;
    let target = super::uimode::download_target(&p, local);
    check_local(key, &target, false)?;
    Ok((p, target))
}

/// An upload, checked before anything is sent: every local file with its target on the server.
pub fn plan_put(key: &AgentKey, sid: &ServerRef, locals: &[PathBuf], remote_dir: &str) -> Result<Vec<(PathBuf, String)>, OpError> {
    let dir = check_remote(key, sid, remote_dir)?;
    let mut plan: Vec<(PathBuf, String)> = vec![];
    let mut seen = std::collections::HashSet::new();
    for l in locals {
        let real = check_local(key, l, true)?;
        collect_upload(key, sid, &real, &dir, &mut plan, &mut seen)?;
    }
    Ok(plan)
}

/// What a kept connection is filed under: everything the login depends on, not only the name (a session of the same
/// name pointing elsewhere never gets this connection).
fn conn_id(r: &ServerRef) -> String {
    serde_json::to_string(&ServerRef { host: r.host.trim().to_lowercase(), ..r.clone() }).unwrap_or_default()
}

fn stopped(stop: &AtomicBool) -> Result<(), OpError> {
    if stop.load(Ordering::SeqCst) { Err(OpError::Stopped(super::uimode::STOPPED.into())) } else { Ok(()) }
}

/// Carries out requests for one run (CLI) or one MCP process: the sessions and logins it knows, and the
/// connections kept open between requests.
pub struct Runner {
    sessions: Vec<Session>,
    logins: Vec<Login>,
    default_login: String,
    timeout: Duration,
    conns: HashMap<String, (Box<dyn RemoteFs>, Instant)>,
    /// Set by the window (Stop, agent tab closed, remote control off): the request ends at the next step.
    stop: Arc<AtomicBool>,
}

impl Runner {
    pub fn new(sessions: Vec<Session>, logins: Vec<Login>, default_login: &str) -> Runner {
        Runner { sessions, logins, default_login: default_login.to_string(), timeout: Duration::from_secs(20), conns: HashMap::new(), stop: Arc::new(AtomicBool::new(false)) }
    }

    /// The flag that stops this runner's request: checked before connecting, per file sent and per entry deleted.
    pub fn set_stop(&mut self, stop: Arc<AtomicBool>) {
        self.stop = stop;
    }

    /// A ready connection for a server (tests: a fake server).
    #[cfg(test)]
    pub fn insert_connection(&mut self, server: &ServerRef, fs: Box<dyn RemoteFs>) {
        self.conns.insert(conn_id(server), (fs, Instant::now()));
    }

    /// Closes connections unused for longer than `max_idle`.
    pub fn close_idle(&mut self, max_idle: Duration) {
        let old: Vec<String> = self.conns.iter().filter(|(_, (_, at))| at.elapsed() > max_idle).map(|(id, _)| id.clone()).collect();
        for id in old {
            if let Some((mut c, _)) = self.conns.remove(&id) {
                c.quit();
            }
        }
    }

    fn client(&mut self, t: &Target) -> Result<&mut dyn RemoteFs, OpError> {
        stopped(&self.stop)?;
        let id = conn_id(&t.server);
        let fresh = match self.conns.get_mut(&id) {
            Some((c, _)) => c.keepalive().is_err(),
            None => true,
        };
        if fresh {
            self.conns.remove(&id);
            let c = connect(t, &self.default_login, self.timeout)?;
            self.conns.insert(id.clone(), (Box::new(c), Instant::now()));
        }
        let entry = self.conns.get_mut(&id).expect("just inserted");
        entry.1 = Instant::now();
        Ok(entry.0.as_mut())
    }

    /// Checks the key and carries out the request; one line in the log and "last used" on the key.
    pub fn run(&mut self, key: &AgentKey, req: Request) -> Result<Value, OpError> {
        let action = req.action();
        let path = req.path_for_log();
        let mut server = req.server().unwrap_or_default().to_string();
        let res = self.run_checked(key, req, &mut server);
        let result = match &res {
            Ok(_) => "ok".to_string(),
            Err(e) => e.message(),
        };
        super::audit::write(&key.name, &server, action, &path, &result);
        super::grant::touch(key.id);
        res
    }

    fn run_checked(&mut self, key: &AgentKey, req: Request, log_server: &mut String) -> Result<Value, OpError> {
        let stop = self.stop.clone();
        for r in required_rights(&req) {
            need(key, r)?;
        }
        if let Request::Servers = req {
            let list: Vec<Value> = self
                .sessions
                .iter()
                .filter(|s| s.kind.serves_files())
                .filter_map(|s| {
                    let sref = server_for(s, &self.logins, &self.default_login).0;
                    let start = key.grant_for(&sref)?;
                    Some(json!({
                        "server": label(&sref), "name": sref.name, "folder": sref.folder,
                        "protocol": sref.protocol, "host": sref.host, "port": sref.port,
                        "start_path": if start.is_empty() { "/" } else { start }
                    }))
                })
                .collect();
            return Ok(Value::Array(list));
        }
        let (session, sref) = resolve_with(&self.sessions, &self.logins, &self.default_login, key, req.server().unwrap_or_default())?;
        *log_server = label(&sref);
        // checked against the key as it is now: a login whose grant was revoked is refused here
        let start = check_remote(key, &sref, "")?;
        let password = server_for(&session, &self.logins, &self.default_login).1.map(|l| l.password.clone());
        let site = Target { session, server: sref.clone(), password };
        let sid = &sref;
        match req {
            Request::Servers => unreachable!(),
            Request::List { path, .. } => {
                let p = check_remote(key, sid, &path)?;
                let c = self.client(&site)?;
                confine(c, &start, &p)?;
                let entries = c.list(&p).map_err(OpError::Failed)?;
                Ok(Value::Array(entries.iter().filter(|e| e.name != "." && e.name != "..").map(entry_json).collect()))
            }
            Request::Stat { path, .. } => {
                let p = check_remote(key, sid, &path)?;
                let c = self.client(&site)?;
                confine(c, &start, &holder(&p, &start))?;
                match look(c, &p)? {
                    Some(e) => Ok(entry_json(&e)),
                    None => Err(OpError::Failed(tf("agents.err.not_found", &[("path", &p)]))),
                }
            }
            Request::ReadText { path, .. } => {
                let p = check_remote(key, sid, &path)?;
                let c = self.client(&site)?;
                confine(c, &start, &holder(&p, &start))?;
                let e = look(c, &p)?.ok_or_else(|| OpError::Failed(tf("agents.err.not_found", &[("path", &p)])))?;
                if e.is_link {
                    // reading follows the link: only when it leads to a place inside
                    confine(c, &start, &p)?;
                }
                if e.is_dir {
                    return Err(OpError::Failed(tf("agents.err.is_folder", &[("path", &p)])));
                }
                if e.size > MAX_TEXT {
                    return Err(OpError::Failed(tf("agents.err.too_big", &[("path", &p)])));
                }
                let mut bytes = vec![];
                // any other failure keeps its own reason (rights, a dropped connection)
                c.read_into(&p, &mut bytes, MAX_TEXT).map_err(|err| OpError::Failed(format!("{p}: {err}")))?;
                let text = String::from_utf8(bytes).map_err(|_| OpError::Failed(tf("agents.err.not_text", &[("path", &p)])))?;
                Ok(json!({ "text": text }))
            }
            Request::Get { remote: r, local, overwrite, .. } => {
                // before connecting: a local path that is not allowed costs no connection
                let (p, target) = plan_get(key, sid, &r, &local)?;
                let c = self.client(&site)?;
                confine(c, &start, &holder(&p, &start))?;
                match look(c, &p)? {
                    Some(e) if e.is_dir => return Err(OpError::Failed(tf("agents.err.is_folder", &[("path", &p)]))),
                    Some(e) if e.is_link => confine(c, &start, &p)?,
                    Some(_) => {}
                    None => return Err(OpError::Failed(tf("agents.err.not_found", &[("path", &p)]))),
                }
                let mut file = open_local_download(key, &target, overwrite).map_err(local_err)?;
                match c.read_into(&p, &mut file.file, u64::MAX) {
                    Ok(bytes) => Ok(json!([{ "source": p, "target": target.display().to_string(), "bytes": bytes }])),
                    Err(e) => {
                        // a file this download made is not left half written
                        file.discard();
                        Err(OpError::Failed(e))
                    }
                }
            }
            Request::Put { locals, remote_dir, overwrite, .. } => {
                // every local file first: nothing is sent when one of them is not allowed
                let plan = plan_put(key, sid, &locals, &remote_dir)?;
                let c = self.client(&site)?;
                let mut done = vec![];
                let mut failed = vec![];
                for (local, target) in plan {
                    stopped(&stop)?;
                    // before any folder is made: the place must really be inside
                    if let Err(e) = confine(c, &start, &remote::parent(&target)) {
                        failed.push(e.message());
                        continue;
                    }
                    if let Err(e) = c.mkdir_all(&remote::parent(&target)) {
                        failed.push(format!("{target}: {e}"));
                        continue;
                    }
                    // checked right before sending; a link on the server is never written through
                    match look(c, &target) {
                        Err(e) => {
                            failed.push(e.message());
                            continue;
                        }
                        Ok(Some(e)) if e.is_link || e.is_dir || !overwrite => {
                            failed.push(tf("agents.err.exists", &[("path", &target)]));
                            continue;
                        }
                        Ok(_) => {}
                    }
                    let mut file = match open_local_read(key, &local) {
                        Ok(f) => f,
                        Err(e) => {
                            failed.push(local_err(e).message());
                            continue;
                        }
                    };
                    match c.write_from(&mut file, &target, !overwrite) {
                        Ok(bytes) => done.push(json!({ "source": local.display().to_string(), "target": target, "bytes": bytes })),
                        Err(e) => failed.push(format!("{target}: {e}")),
                    }
                }
                if failed.is_empty() {
                    return Ok(Value::Array(done));
                }
                if !done.is_empty() {
                    // what did arrive is on the server: the caller must not send it again blindly
                    let sent: Vec<&str> = done.iter().filter_map(|d| d["target"].as_str()).collect();
                    failed.push(tf("agents.err.put_partial", &[("list", &sent.join(", "))]));
                }
                Err(OpError::Failed(failed.join("\n")))
            }
            Request::Mkdir { path, .. } => {
                let p = check_remote(key, sid, &path)?;
                let c = self.client(&site)?;
                confine(c, &start, &p)?;
                c.mkdir_all(&p).map_err(OpError::Failed)?;
                Ok(json!({ "ok": true }))
            }
            Request::Rename { from, to, overwrite, .. } => {
                let a = check_remote(key, sid, &from)?;
                let b = check_remote(key, sid, &to)?;
                if a == start || a == "/" {
                    return Err(Denied::Path(from).into());
                }
                if b == start || b == "/" {
                    return Err(Denied::Path(to).into());
                }
                let c = self.client(&site)?;
                confine(c, &start, &holder(&a, &start))?;
                confine(c, &start, &holder(&b, &start))?;
                if look(c, &a)?.is_none() {
                    return Err(OpError::Failed(tf("agents.err.not_found", &[("path", &a)])));
                }
                match look(c, &b)? {
                    None => c.rename(&a, &b).map_err(OpError::Failed)?,
                    Some(e) if !overwrite || e.is_dir || e.is_link => return Err(OpError::Failed(tf("agents.err.exists", &[("path", &b)]))),
                    Some(_) => {
                        // the old target is put aside first and only deleted once the new one is in place
                        let aside = remote::join(&remote::parent(&b), &format!(".{}.oconn-old-{}", remote::file_name(&b), std::process::id()));
                        c.rename(&b, &aside).map_err(OpError::Failed)?;
                        if let Err(e) = c.rename(&a, &b) {
                            if c.rename(&aside, &b).is_err() {
                                // not back in place: say where the old file is now
                                return Err(OpError::Failed(tf("agents.err.rename_aside", &[("error", &e), ("path", &aside)])));
                            }
                            return Err(OpError::Failed(e));
                        }
                        let _ = c.delete_file(&aside);
                    }
                }
                Ok(json!({ "ok": true }))
            }
            Request::Delete { path, recursive, .. } => {
                let p = check_remote(key, sid, &path)?;
                if p == start || p == "/" {
                    return Err(Denied::Path(path).into());
                }
                let c = self.client(&site)?;
                confine(c, &start, &holder(&p, &start))?;
                let e = look(c, &p)?.ok_or_else(|| OpError::Failed(tf("agents.err.not_found", &[("path", &p)])))?;
                if e.is_link {
                    // a link is removed itself, never what it points to
                    c.delete_file(&p).map_err(OpError::Failed)?;
                } else if e.is_dir {
                    if !recursive {
                        return Err(OpError::Failed(tf("agents.err.is_folder_use_r", &[("path", &p)])));
                    }
                    let root = c.realpath(&start).unwrap_or_else(|| start.clone());
                    delete_tree(c, &p, &start, &root, &stop)?;
                } else {
                    c.delete_file(&p).map_err(OpError::Failed)?;
                }
                Ok(json!({ "ok": true }))
            }
            Request::Chmod { path, mode, .. } => {
                let p = check_remote(key, sid, &path)?;
                let c = self.client(&site)?;
                confine(c, &start, &holder(&p, &start))?;
                match look(c, &p)? {
                    None => return Err(OpError::Failed(tf("agents.err.not_found", &[("path", &p)]))),
                    Some(e) if e.is_link => return Err(OpError::Failed(tf("agents.err.is_link", &[("path", &p)]))),
                    Some(_) => {}
                }
                c.chmod(&p, mode).map_err(OpError::Failed)?;
                Ok(json!({ "ok": true }))
            }
        }
    }
}

/// Files to send for one local path (folders with everything in them), each with its target on the server.
/// A folder reached twice (a link back up) is sent once.
fn collect_upload(
    key: &AgentKey,
    sid: &ServerRef,
    local: &Path,
    remote_dir: &str,
    out: &mut Vec<(PathBuf, String)>,
    seen: &mut std::collections::HashSet<PathBuf>,
) -> Result<(), OpError> {
    let name = local.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let target = check_remote(key, sid, &remote::join(remote_dir, &name))?;
    let meta = std::fs::metadata(local).map_err(|e| OpError::Failed(e.to_string()))?;
    if meta.is_dir() {
        if !seen.insert(local.to_path_buf()) {
            return Ok(());
        }
        let mut entries: Vec<_> = std::fs::read_dir(local).map_err(|e| OpError::Failed(e.to_string()))?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let real = check_local(key, &e.path(), true)?;
            collect_upload(key, sid, &real, &target, out, seen)?;
        }
    } else if meta.is_file() {
        out.push((local.to_path_buf(), target));
    }
    Ok(())
}

/// Deletes a folder with its content. Links are removed themselves, never followed; a folder that really
/// lies outside the start path (server reports where it is) stops everything before anything is deleted in it.
fn delete_tree(c: &mut dyn RemoteFs, dir: &str, start: &str, start_real: &str, stop: &AtomicBool) -> Result<(), OpError> {
    let outside = || OpError::Denied(Denied::Path(dir.to_string()));
    if !below(dir, start) {
        return Err(outside());
    }
    if let Some(real) = c.realpath(dir) {
        let real = super::grant::normalize_remote(&real).map_err(|_| outside())?;
        if !below(&real, start_real) {
            return Err(outside());
        }
    }
    for e in c.list(dir).map_err(OpError::Failed)? {
        if e.name == "." || e.name == ".." || e.name.contains('/') || e.name.contains('\\') {
            continue;
        }
        // Stop ends it between two entries: what is deleted stays deleted, the rest stays
        stopped(stop)?;
        let p = remote::join(dir, &e.name);
        if e.is_link {
            c.delete_file(&p).map_err(OpError::Failed)?;
        } else if e.is_dir {
            delete_tree(c, &p, start, start_real, stop)?;
        } else {
            c.delete_file(&p).map_err(OpError::Failed)?;
        }
    }
    c.remove_dir(dir).map_err(OpError::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::grant::{AgentKey, Right, ServerGrant, Servers};

    /// An SFTP session for tests.
    fn sess(name: &str, folder: &str) -> Session {
        Session { name: name.into(), folder: folder.into(), kind: Kind::Sftp, host: "ftp.example.com".into(), port: 22, user: "bob".into(), ..Default::default() }
    }

    fn sref(s: &Session) -> ServerRef {
        ServerRef::of(s, "")
    }

    fn grant(s: &Session, start: &str) -> ServerGrant {
        ServerGrant { server: sref(s), start_path: start.into() }
    }

    fn key_with(rights: &[Right], servers: Servers) -> AgentKey {
        let mut k = AgentKey::new(1, "Testschlüssel", "oconn_x");
        k.rights = rights.iter().copied().collect();
        k.servers = servers;
        k
    }

    fn login(s: &Session) -> Login {
        Login { server: sref(s), password: "geheim".into() }
    }

    #[test]
    fn required_rights_table() {
        let s = || "Web".to_string();
        let p = || "/a".to_string();
        assert_eq!(required_rights(&Request::Servers), vec![Right::Read]);
        assert_eq!(required_rights(&Request::List { server: s(), path: p() }), vec![Right::Read]);
        assert_eq!(required_rights(&Request::Stat { server: s(), path: p() }), vec![Right::Read]);
        assert_eq!(required_rights(&Request::ReadText { server: s(), path: p() }), vec![Right::Read]);
        assert_eq!(required_rights(&Request::Get { server: s(), remote: p(), local: "C:/x".into(), overwrite: false }), vec![Right::Read]);
        assert_eq!(required_rights(&Request::Get { server: s(), remote: p(), local: "C:/x".into(), overwrite: true }), vec![Right::Read, Right::Overwrite]);
        assert_eq!(required_rights(&Request::Put { server: s(), locals: vec![], remote_dir: p(), overwrite: false }), vec![Right::Upload]);
        assert_eq!(required_rights(&Request::Put { server: s(), locals: vec![], remote_dir: p(), overwrite: true }), vec![Right::Upload, Right::Overwrite]);
        assert_eq!(required_rights(&Request::Mkdir { server: s(), path: p() }), vec![Right::Upload]);
        assert_eq!(required_rights(&Request::Rename { server: s(), from: p(), to: p(), overwrite: false }), vec![Right::Rename]);
        assert_eq!(required_rights(&Request::Rename { server: s(), from: p(), to: p(), overwrite: true }), vec![Right::Rename, Right::Overwrite]);
        assert_eq!(required_rights(&Request::Delete { server: s(), path: p(), recursive: true }), vec![Right::Delete]);
        assert_eq!(required_rights(&Request::Chmod { server: s(), path: p(), mode: 0o644 }), vec![Right::Chmod]);
    }

    #[test]
    fn exit_codes() {
        assert_eq!(OpError::Failed(String::new()).exit_code(), 1);
        assert_eq!(OpError::Usage(String::new()).exit_code(), 2);
        assert_eq!(OpError::Denied(Denied::NoKey).exit_code(), 3);
        assert_eq!(OpError::Stopped(String::new()).exit_code(), 4);
        assert_eq!(OpError::Unavailable(String::new()).exit_code(), 5);
    }

    #[test]
    fn resolve_server_by_path_name_and_ambiguous() {
        let sessions = vec![sess("Kunde", "A"), sess("Kunde", "B"), sess("Shop", ""), sess("Geheim", "")];
        let all = key_with(&[Right::Read], Servers::All);
        assert_eq!(resolve_server(&sessions, &all, "Shop").unwrap().0.name, "Shop");
        assert_eq!(resolve_server(&sessions, &all, "shop").unwrap().0.name, "Shop");
        assert_eq!(resolve_server(&sessions, &all, "B/Kunde").unwrap().0.folder, "B");
        assert_eq!(resolve_server(&sessions, &all, "/b/kunde").unwrap().0.folder, "B");
        match resolve_server(&sessions, &all, "Kunde") {
            Err(OpError::Usage(m)) => assert!(m.contains("A/Kunde") && m.contains("B/Kunde"), "{m}"),
            other => panic!("{:?}", other.map(|s| s.0.name)),
        }
        // only sessions that are file servers
        assert!(matches!(resolve_server(&sessions, &all, "gibt-es-nicht"), Err(OpError::Usage(_))));
        // a server the key may not use is denied, without details
        let only_shop = key_with(&[Right::Read], Servers::Only(vec![grant(&sessions[2], "")]));
        match resolve_server(&sessions, &only_shop, "Geheim") {
            Err(OpError::Denied(d)) => assert!(!d.message().contains("ftp.example.com") && !d.message().contains("Geheim"), "{}", d.message()),
            other => panic!("{:?}", other.map(|s| s.0.name)),
        }
        // and a name that does not exist gets the very same answer: a key learns nothing about
        // the servers it was not given
        let unknown = resolve_server(&sessions, &only_shop, "gibt-es-nicht").map(|s| s.0.name).unwrap_err();
        let hidden = resolve_server(&sessions, &only_shop, "Geheim").map(|s| s.0.name).unwrap_err();
        assert_eq!((unknown.exit_code(), unknown.message()), (hidden.exit_code(), hidden.message()));
        // with only one "Kunde" granted, the bare name is clear
        let only_a = key_with(&[Right::Read], Servers::Only(vec![grant(&sessions[0], "")]));
        assert_eq!(resolve_server(&sessions, &only_a, "Kunde").unwrap().0.folder, "A");
    }

    #[test]
    fn servers_listing_hides_credentials() {
        let (kunde, shop) = (sess("Kunde", "A"), sess("Shop", ""));
        let key = key_with(&[Right::Read], Servers::Only(vec![grant(&shop, "/www")]));
        let mut r = Runner::new(vec![kunde.clone(), shop.clone()], vec![login(&shop)], "");
        let v = r.run(&key, Request::Servers).unwrap();
        let text = v.to_string();
        assert!(text.contains("Shop") && text.contains("/www"), "{text}");
        assert!(!text.contains("Kunde") && !text.contains("bob") && !text.contains("geheim"), "{text}");
    }

    #[test]
    fn missing_right_is_denied_before_connecting() {
        let key = key_with(&[Right::Read], Servers::All);
        let mut r = Runner::new(vec![sess("Kunde", "")], vec![], "");
        let res = r.run(&key, Request::Delete { server: "Kunde".into(), path: "/x".into(), recursive: false });
        assert!(matches!(res, Err(OpError::Denied(Denied::Right(Right::Delete)))));
    }

    #[test]
    fn server_without_password_says_so() {
        let key = key_with(&[Right::Read], Servers::All);
        let mut r = Runner::new(vec![sess("Kunde", "")], vec![], "");
        match r.run(&key, Request::List { server: "Kunde".into(), path: "/".into() }) {
            Err(OpError::Failed(m)) => assert_eq!(m, t("agents.err.no_password")),
            other => panic!("{:?}", other.map_err(|e| e.message())),
        }
    }

    #[test]
    fn unknown_host_key_is_refused_silently() {
        for e in [
            ConnectError::HostKeyUnknown { key: "sftp:h:22".into(), fingerprint: "SHA256:x".into() },
            ConnectError::HostKeyChanged { key: "sftp:h:22".into(), fingerprint: "SHA256:x".into(), old: "~/.ssh/known_hosts".into() },
        ] {
            let r = connect_error(e, "h.example.com");
            assert_eq!(r.exit_code(), 1);
            assert!(r.message().contains("h.example.com"), "{}", r.message());
        }
        let r = connect_error(ConnectError::CertUntrusted { key: "ftps:h:21".into(), message: "self signed".into() }, "h.example.com");
        assert_eq!(r.exit_code(), 1);
        assert!(r.message().contains("h.example.com"));
        // a wrong password stays an ordinary failure
        assert_eq!(connect_error(ConnectError::Auth("530 Login incorrect".into()), "h").exit_code(), 1);
    }

    #[test]
    fn ssh_session_is_reached_by_sftp() {
        let ssh = Session { kind: Kind::Ssh, name: "Box".into(), host: "box.example.com".into(), port: 2222, user: "root".into(), ..Default::default() };
        let sr = sref(&ssh);
        assert_eq!((sr.protocol.as_str(), sr.port), ("sftp", 2222));
        let target = Target { session: ssh.clone(), server: sr.clone(), password: Some("pw".into()) };
        let site = site_of(&target, "");
        assert_eq!((site.protocol, site.effective_port(), site.user.as_str(), site.password.as_str()), (crate::ftp::model::Protocol::Sftp, 2222, "root", "pw"));
        // and a granted SSH session is listed and found like any file server
        let key = key_with(&[Right::Read], Servers::Only(vec![ServerGrant { server: sr, start_path: "/srv".into() }]));
        let mut r = Runner::new(vec![ssh], vec![], "");
        assert!(r.run(&key, Request::Servers).unwrap().to_string().contains("Box"));
        // no saved password and no key file: refused with the clear message, not tried
        match r.run(&key, Request::List { server: "Box".into(), path: "/srv".into() }) {
            Err(OpError::Failed(m)) => assert_eq!(m, t_no_password()),
            other => panic!("{:?}", other.map_err(|e| e.message())),
        }
    }

    #[test]
    fn connect_options_only_trust_this_host_and_port() {
        let site = |host: &str, port: u16, proto| Site { host: host.into(), port, protocol: proto, ..Default::default() };
        let list = vec![
            ("sftp:other.example.com:22".to_string(), "SHA256:other".to_string()),
            ("ftps:other.example.com:21".to_string(), "accepted".to_string()),
            ("sftp:h.example.com:2222".to_string(), "SHA256:wrongport".to_string()),
            ("sftp:h.example.com:22".to_string(), "SHA256:mine".to_string()),
            ("ftps:h.example.com:21".to_string(), "accepted".to_string()),
        ];
        let d = Duration::from_secs(7);
        use crate::ftp::model::Protocol;
        let none = opts_for(&site("new.example.com", 22, Protocol::Sftp), &list, d);
        assert_eq!((none.known_hostkey, none.cert_accepted, none.timeout), (None, false, d));
        let sftp = opts_for(&site("h.example.com", 22, Protocol::Sftp), &list, d);
        assert_eq!(sftp.known_hostkey.as_deref(), Some("SHA256:mine"));
        assert!(!opts_for(&site("h.example.com", 21, Protocol::Ftp), &[], d).cert_accepted);
        let ftps = opts_for(&site("h.example.com", 21, Protocol::Ftp), &list, d);
        assert!(ftps.cert_accepted && ftps.known_hostkey.is_none());
        assert!(!opts_for(&site("h.example.com", 990, Protocol::FtpsImplicit), &list, d).cert_accepted);
        assert!(opts_for(&site("h.example.com", 22, Protocol::Sftp), &list, d).password_override.is_none());
    }

    #[test]
    fn session_without_user_connects_as_the_matched_default_login() {
        let mut s = sess("NoUser", "");
        s.user = String::new();
        let sr = ServerRef::of(&s, "oliver");
        assert_eq!(sr.user, "oliver");
        let target = Target { session: s.clone(), server: sr.clone(), password: Some("pw".into()) };
        assert_eq!(site_of(&target, "oliver").user, "oliver");
        let ftp = Session { kind: Kind::Ftp, ..s };
        let sr = ServerRef::of(&ftp, "oliver");
        let target = Target { session: ftp, server: sr.clone(), password: Some("pw".into()) };
        assert_eq!(site_of(&target, "oliver").user, "oliver");
    }

    #[test]
    fn credential_session_uses_the_credentials_login() {
        let mut s = sess("Cred", "");
        s.user = String::new();
        s.credential = "ftp-admin".into();
        // the login carries the credential's user
        let login = Login { server: ServerRef { user: "admin".into(), ..sref(&s) }, password: "pw".into() };
        let (r, l) = server_for(&s, std::slice::from_ref(&login), "");
        assert_eq!(r.user, "admin");
        assert!(l.is_some());
        // a grant for that server decides; a revoked one refuses even though the login is still there
        let granted = key_with(&[Right::Read], Servers::Only(vec![ServerGrant { server: r.clone(), start_path: String::new() }]));
        assert!(resolve_with(std::slice::from_ref(&s), std::slice::from_ref(&login), "", &granted, "Cred").is_ok());
        let revoked = key_with(&[Right::Read], Servers::Only(vec![]));
        assert!(matches!(resolve_with(std::slice::from_ref(&s), std::slice::from_ref(&login), "", &revoked, "Cred"), Err(OpError::Denied(_))));
        let target = Target { session: s, server: r.clone(), password: Some("pw".into()) };
        assert_eq!(site_of(&target, "").user, "admin");
        // without credential, a login for another user does not fit
        let plain = sess("Plain", "");
        let other = Login { server: ServerRef { user: "other".into(), ..sref(&plain) }, password: "pw".into() };
        assert!(server_for(&plain, &[other], "").1.is_none());
    }

    #[test]
    fn run_writes_one_audit_line_without_secrets() {
        let shop = sess("Shop", "Web");
        let mut key = key_with(&[Right::Read], Servers::All);
        // unique per run: the log outlives the test, and Windows hands process ids out again
        key.name = format!("audit-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let mut r = Runner::new(vec![shop.clone()], vec![login(&shop)], "");
        let count = || std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default().lines().filter(|l| l.contains(&key.name)).count();
        assert_eq!(count(), 0);
        let _ = r.run(&key, Request::Servers);
        assert_eq!(count(), 1, "exactly one line per request");
        let log = std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default();
        let line = log.lines().find(|l| l.contains(&key.name)).unwrap_or_else(|| panic!("no line in {log}"));
        assert!(line.contains("servers") && line.ends_with("ok"), "{line}");
        assert!(!line.contains("geheim") && !line.contains(&key.hash), "{line}");
        // a request for a server is logged with its Folder/Name
        r.insert_connection(&sref(&shop), Box::new(FakeFs::with(&[("/x", Node::File(vec![]))])));
        r.run(&key, Request::Stat { server: "web/shop".into(), path: "/x".into() }).unwrap();
        assert_eq!(count(), 2, "exactly one more line");
        let log = std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default();
        assert!(log.lines().any(|l| l.contains(&key.name) && l.contains("Web/Shop") && l.contains("stat")), "{log}");
    }

    /// Against a real server: OSULZER_CONNECT_TEST_FTP=host:port:user:pass (writes and deletes below /oconn-agent-test).
    #[test]
    #[ignore]
    fn agent_ops_live() {
        let Ok(v) = std::env::var("OSULZER_CONNECT_TEST_FTP") else { return };
        let p: Vec<&str> = v.split(':').collect();
        let session = Session { name: "live".into(), kind: Kind::Ftp, host: p[0].into(), port: p[1].parse().unwrap(), user: p[2].into(), accept_any_cert: true, ..Default::default() };
        let tmp = std::env::temp_dir().join(format!("oconn-live-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("proj")).unwrap();
        std::fs::create_dir_all(tmp.join("other")).unwrap();
        std::fs::write(tmp.join("proj/a.txt"), "eins").unwrap();
        let grants = Servers::Only(vec![grant(&session, "/oconn-agent-test")]);
        let mut up = key_with(&[Right::Read, Right::Upload], grants.clone());
        up.local_dirs = vec![tmp.join("proj")];
        let mut all = key_with(&Right::ALL, grants);
        all.local_dirs = vec![tmp.join("proj")];
        let mut s = Runner::new(vec![session.clone()], vec![Login { server: sref(&session), password: p[3].into() }], "");
        let srv = || "live".to_string();
        let _ = s.run(&all, Request::Delete { server: srv(), path: "/oconn-agent-test".into(), recursive: true });
        s.run(&up, Request::Mkdir { server: srv(), path: "/oconn-agent-test".into() }).unwrap();
        s.run(&up, Request::Put { server: srv(), locals: vec![tmp.join("proj/a.txt")], remote_dir: "/oconn-agent-test".into(), overwrite: false }).unwrap();
        // exists, no overwrite
        std::fs::write(tmp.join("proj/a.txt"), "zwei").unwrap();
        assert!(s.run(&up, Request::Put { server: srv(), locals: vec![tmp.join("proj/a.txt")], remote_dir: "/oconn-agent-test".into(), overwrite: false }).is_err());
        let txt = s.run(&up, Request::ReadText { server: srv(), path: "/oconn-agent-test/a.txt".into() }).unwrap();
        assert_eq!(txt["text"], "eins");
        // with the right and overwrite
        s.run(&all, Request::Put { server: srv(), locals: vec![tmp.join("proj/a.txt")], remote_dir: "/oconn-agent-test".into(), overwrite: true }).unwrap();
        let txt = s.run(&up, Request::ReadText { server: srv(), path: "/oconn-agent-test/a.txt".into() }).unwrap();
        assert_eq!(txt["text"], "zwei");
        // download outside the allowed local folders
        assert!(matches!(
            s.run(&up, Request::Get { server: srv(), remote: "/oconn-agent-test/a.txt".into(), local: tmp.join("other/a.txt"), overwrite: false }),
            Err(OpError::Denied(_))
        ));
        // rename onto an existing target without overwrite
        s.run(&up, Request::Put { server: srv(), locals: vec![tmp.join("proj/a.txt")], remote_dir: "/oconn-agent-test/sub".into(), overwrite: false }).unwrap();
        assert!(s.run(&all, Request::Rename { server: srv(), from: "/oconn-agent-test/sub/a.txt".into(), to: "/oconn-agent-test/a.txt".into(), overwrite: false }).is_err());
        // delete without the right
        assert!(matches!(s.run(&up, Request::Delete { server: srv(), path: "/oconn-agent-test/a.txt".into(), recursive: false }), Err(OpError::Denied(_))));
        // never the start path itself
        assert!(s.run(&all, Request::Delete { server: srv(), path: "/oconn-agent-test".into(), recursive: true }).is_err());
        s.run(&all, Request::Delete { server: srv(), path: "/oconn-agent-test/sub".into(), recursive: true }).unwrap();
        s.run(&all, Request::Delete { server: srv(), path: "/oconn-agent-test/a.txt".into(), recursive: false }).unwrap();
    }

    // ---- a server in memory, with links, case-insensitive names and failures on demand

    #[derive(Clone, Debug, PartialEq)]
    enum Node {
        Dir,
        File(Vec<u8>),
        Link(String),
    }

    #[derive(Default)]
    struct FakeFs {
        nodes: std::collections::BTreeMap<String, Node>,
        case_insensitive: bool,
        /// links are reported as folders (some FTP servers do this)
        links_look_like_dirs: bool,
        fail_lstat: bool,
        /// the n-th rename (1-based) fails
        fail_rename_at: Option<usize>,
        /// every rename from the n-th on (1-based) fails
        fail_renames_from: Option<usize>,
        renames: usize,
        /// a real path is reported (SFTP)
        has_realpath: bool,
        /// set after the first file deleted or written (the person presses Stop meanwhile)
        trip: Option<Arc<AtomicBool>>,
        /// a download breaks off after the first bytes
        fail_read: bool,
    }

    impl FakeFs {
        fn with(paths: &[(&str, Node)]) -> FakeFs {
            let mut f = FakeFs { has_realpath: true, ..Default::default() };
            f.nodes.insert("/".into(), Node::Dir);
            for (p, n) in paths {
                f.nodes.insert(p.to_string(), n.clone());
            }
            f
        }
        /// Follows links in every segment.
        fn resolve(&self, path: &str) -> String {
            let mut cur = String::from("/");
            for seg in path.split('/').filter(|s| !s.is_empty()) {
                let next = if cur == "/" { format!("/{seg}") } else { format!("{cur}/{seg}") };
                cur = match self.nodes.get(&next) {
                    Some(Node::Link(t)) => self.resolve(t),
                    _ => next,
                };
            }
            cur
        }
        /// Resolves the parent, keeps the last name.
        fn resolve_parent(&self, path: &str) -> String {
            let parent = remote::parent(path);
            remote::join(&self.resolve(&parent), &remote::file_name(path))
        }
        fn find(&self, path: &str) -> Option<String> {
            let p = self.resolve_parent(path);
            if self.nodes.contains_key(&p) {
                return Some(p);
            }
            if self.case_insensitive {
                return self.nodes.keys().find(|k| k.to_lowercase() == p.to_lowercase()).cloned();
            }
            None
        }
        fn entry(&self, name: &str, n: &Node) -> Entry {
            let link = matches!(n, Node::Link(_));
            Entry {
                name: name.to_string(),
                is_dir: matches!(n, Node::Dir) || (link && self.links_look_like_dirs),
                is_link: link && !self.links_look_like_dirs,
                size: if let Node::File(d) = n { d.len() as u64 } else { 0 },
                ..Default::default()
            }
        }
        fn file(&self, path: &str) -> Option<&Vec<u8>> {
            match self.nodes.get(path) {
                Some(Node::File(d)) => Some(d),
                _ => None,
            }
        }
    }

    impl RemoteFs for FakeFs {
        fn list(&mut self, dir: &str) -> Result<Vec<Entry>, String> {
            let d = self.resolve(dir);
            let prefix = if d == "/" { "/".to_string() } else { format!("{d}/") };
            Ok(self
                .nodes
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix) && k.len() > prefix.len() && !k[prefix.len()..].contains('/'))
                .map(|(k, n)| self.entry(&k[prefix.len()..], n))
                .collect())
        }
        fn lstat(&mut self, path: &str) -> Result<Option<Entry>, String> {
            if self.fail_lstat {
                return Err("550 cannot list".into());
            }
            Ok(self.find(path).map(|k| self.entry(&remote::file_name(path), &self.nodes[&k].clone())))
        }
        fn realpath(&mut self, path: &str) -> Option<String> {
            self.has_realpath.then(|| self.resolve(path))
        }
        fn mkdir_all(&mut self, path: &str) -> Result<(), String> {
            let mut cur = String::new();
            for seg in path.split('/').filter(|s| !s.is_empty()) {
                cur = format!("{cur}/{seg}");
                let real = self.resolve(&cur);
                self.nodes.entry(real).or_insert(Node::Dir);
            }
            Ok(())
        }
        fn delete_file(&mut self, path: &str) -> Result<(), String> {
            let p = self.resolve_parent(path);
            match self.nodes.get(&p) {
                Some(Node::File(_)) | Some(Node::Link(_)) => {
                    self.nodes.remove(&p);
                    if let Some(t) = &self.trip {
                        t.store(true, Ordering::SeqCst);
                    }
                    Ok(())
                }
                _ => Err(format!("550 not a file: {p}")),
            }
        }
        fn remove_dir(&mut self, path: &str) -> Result<(), String> {
            let p = self.resolve_parent(path);
            if !matches!(self.nodes.get(&p), Some(Node::Dir)) {
                return Err(format!("550 not a folder: {p}"));
            }
            if self.nodes.keys().any(|k| k.starts_with(&format!("{p}/"))) {
                return Err("550 not empty".into());
            }
            self.nodes.remove(&p);
            Ok(())
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
            self.renames += 1;
            if self.fail_rename_at == Some(self.renames) || self.fail_renames_from.is_some_and(|n| self.renames >= n) {
                return Err("553 rename failed".into());
            }
            let (a, b) = (self.resolve_parent(from), self.resolve_parent(to));
            let moved: Vec<(String, Node)> = self.nodes.iter().filter(|(k, _)| **k == a || k.starts_with(&format!("{a}/"))).map(|(k, n)| (k.clone(), n.clone())).collect();
            if moved.is_empty() {
                return Err("550 no such file".into());
            }
            for (k, n) in moved {
                self.nodes.remove(&k);
                self.nodes.insert(format!("{b}{}", &k[a.len()..]), n);
            }
            Ok(())
        }
        fn chmod(&mut self, _path: &str, _mode: u32) -> Result<(), String> {
            Ok(())
        }
        fn read_into(&mut self, remote: &str, w: &mut dyn Write, limit: u64) -> Result<u64, String> {
            let p = self.resolve(remote);
            let d = self.file(&p).cloned().ok_or("550 no such file")?;
            if d.len() as u64 > limit {
                return Err("too big".into());
            }
            if self.fail_read {
                w.write_all(&d[..d.len() / 2]).map_err(|e| e.to_string())?;
                return Err("426 connection closed".into());
            }
            w.write_all(&d).map_err(|e| e.to_string())?;
            Ok(d.len() as u64)
        }
        fn write_from(&mut self, r: &mut dyn Read, remote: &str, exclusive: bool) -> Result<u64, String> {
            // like real servers: writing to a link writes where it points
            let p = self.resolve(remote);
            if exclusive && self.nodes.contains_key(&p) {
                return Err("4 file exists".into());
            }
            let mut d = vec![];
            r.read_to_end(&mut d).map_err(|e| e.to_string())?;
            let n = d.len() as u64;
            self.nodes.insert(p, Node::File(d));
            if let Some(t) = &self.trip {
                t.store(true, Ordering::SeqCst);
            }
            Ok(n)
        }
        fn keepalive(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn quit(&mut self) {}
    }

    fn fake_session(fs: FakeFs) -> Runner {
        let web = sess("Web", "");
        let mut s = Runner::new(vec![web.clone()], vec![login(&web)], "");
        s.insert_connection(&sref(&web), Box::new(fs));
        s
    }

    fn web_key(rights: &[Right], local: Vec<PathBuf>) -> AgentKey {
        let mut k = key_with(rights, Servers::Only(vec![grant(&sess("Web", ""), "/site")]));
        k.local_dirs = local;
        k
    }

    /// Runs a request and hands back the fake server to look at.
    fn after(fs: FakeFs, key: &AgentKey, req: Request) -> (Result<Value, OpError>, FakeFs) {
        let mut s = fake_session(fs);
        let r = s.run(key, req);
        let (c, _) = s.conns.remove(&conn_id(&sref(&sess("Web", "")))).unwrap();
        // the box holds our FakeFs; get it back through a raw pointer cast
        let raw = Box::into_raw(c) as *mut FakeFs;
        (r, *unsafe { Box::from_raw(raw) })
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oconn-ops-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn stop_ends_a_recursive_delete_at_the_next_entry() {
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/data", Node::Dir), ("/site/data/a", Node::File(vec![])), ("/site/data/b", Node::File(vec![])), ("/site/data/c", Node::File(vec![]))]);
        let mut fs = fs;
        let stop = Arc::new(AtomicBool::new(false));
        fs.trip = Some(stop.clone());
        let mut s = fake_session(fs);
        s.set_stop(stop);
        let k = web_key(&[Right::Delete], vec![]);
        let r = s.run(&k, Request::Delete { server: "Web".into(), path: "data".into(), recursive: true });
        assert!(matches!(&r, Err(OpError::Stopped(m)) if m == super::super::uimode::STOPPED), "{:?}", r.map_err(|e| e.message()));
        let (c, _) = s.conns.remove(&conn_id(&sref(&sess("Web", "")))).unwrap();
        let fs = *unsafe { Box::from_raw(Box::into_raw(c) as *mut FakeFs) };
        assert!(fs.nodes.contains_key("/site/data/b") && fs.nodes.contains_key("/site/data/c"), "{:?}", fs.nodes.keys().collect::<Vec<_>>());
        assert!(fs.nodes.contains_key("/site/data"));
        // a stopped runner connects to nothing more
        let k = web_key(&[Right::Read], vec![]);
        let r = s.run(&k, Request::List { server: "Web".into(), path: "/site".into() });
        assert!(matches!(r, Err(OpError::Stopped(_))), "{:?}", r.map_err(|e| e.message()));
    }

    #[test]
    fn stop_ends_an_upload_before_the_next_file() {
        let d = tmpdir("stopput");
        for n in ["a.txt", "b.txt"] {
            std::fs::write(d.join(n), n).unwrap();
        }
        let mut fs = FakeFs::with(&[("/site", Node::Dir)]);
        let stop = Arc::new(AtomicBool::new(false));
        fs.trip = Some(stop.clone());
        let mut s = fake_session(fs);
        s.set_stop(stop);
        let k = web_key(&[Right::Upload], vec![d.clone()]);
        let r = s.run(&k, Request::Put { server: "Web".into(), locals: vec![d.join("a.txt"), d.join("b.txt")], remote_dir: "/site".into(), overwrite: false });
        assert!(matches!(r, Err(OpError::Stopped(_))), "{:?}", r.map_err(|e| e.message()));
        let (c, _) = s.conns.remove(&conn_id(&sref(&sess("Web", "")))).unwrap();
        let fs = *unsafe { Box::from_raw(Box::into_raw(c) as *mut FakeFs) };
        assert!(fs.nodes.contains_key("/site/a.txt") && !fs.nodes.contains_key("/site/b.txt"));
    }

    #[test]
    fn a_kept_connection_is_only_used_for_the_same_server() {
        // a connection to Web on ftp.example.com is open; the session Web now points elsewhere (port 1: refused)
        let old = sess("Web", "");
        let mut moved = old.clone();
        moved.host = "127.0.0.1".into();
        moved.port = 1;
        let mut s = Runner::new(vec![moved.clone()], vec![login(&moved)], "");
        s.insert_connection(&sref(&old), Box::new(FakeFs::with(&[("/site", Node::Dir), ("/site/old.txt", Node::File(vec![]))])));
        let k = key_with(&[Right::Read], Servers::All);
        let r = s.run(&k, Request::List { server: "Web".into(), path: "/site".into() });
        assert!(r.is_err(), "the other server's connection was used: {:?}", r.ok());
    }

    #[test]
    fn a_failed_download_leaves_no_partial_file() {
        let d = tmpdir("partial");
        std::fs::write(d.join("keep.txt"), "lokal").unwrap();
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"server-data".to_vec()))]);
        fs.fail_read = true;
        let k = web_key(&[Right::Read, Right::Overwrite], vec![d.clone()]);
        let (r, _) = after(fs, &k, Request::Get { server: "Web".into(), remote: "a.txt".into(), local: d.join("new.txt"), overwrite: false });
        assert!(r.is_err());
        assert!(!d.join("new.txt").exists(), "the half file is gone");
    }

    /// A start folder with a link in it that leads out, and a file out there.
    fn fs_with_a_way_out(realpath: bool) -> FakeFs {
        let mut fs = FakeFs::with(&[
            ("/site", Node::Dir),
            ("/site/out", Node::Link("/etc".into())),
            ("/site/conf", Node::Link("/etc/passwd".into())),
            ("/site/real.txt", Node::File(b"ok".to_vec())),
            ("/site/alias", Node::Link("/site/real.txt".into())),
            ("/etc", Node::Dir),
            ("/etc/passwd", Node::File(b"root".to_vec())),
        ]);
        fs.has_realpath = realpath;
        fs
    }

    fn denied(r: &Result<Value, OpError>) -> bool {
        matches!(r, Err(OpError::Denied(_)))
    }

    #[test]
    fn nothing_is_read_through_a_linked_folder_that_leads_out() {
        for realpath in [true, false] {
            let k = web_key(&Right::ALL, vec![]);
            let w = || "Web".to_string();
            let (r, _) = after(fs_with_a_way_out(realpath), &k, Request::ReadText { server: w(), path: "/site/out/passwd".into() });
            assert!(denied(&r), "read, realpath {realpath}: {:?}", r.map_err(|e| e.message()));
            let (r, _) = after(fs_with_a_way_out(realpath), &k, Request::List { server: w(), path: "/site/out".into() });
            assert!(denied(&r), "list, realpath {realpath}: {:?}", r.map_err(|e| e.message()));
            let (r, _) = after(fs_with_a_way_out(realpath), &k, Request::Stat { server: w(), path: "/site/out/passwd".into() });
            assert!(denied(&r), "stat, realpath {realpath}: {:?}", r.map_err(|e| e.message()));
        }
    }

    #[test]
    fn nothing_is_changed_through_a_linked_folder_that_leads_out() {
        for realpath in [true, false] {
            let k = web_key(&Right::ALL, vec![]);
            let w = || "Web".to_string();
            let (r, fs) = after(fs_with_a_way_out(realpath), &k, Request::Delete { server: w(), path: "/site/out/passwd".into(), recursive: false });
            assert!(denied(&r) && fs.nodes.contains_key("/etc/passwd"), "delete, realpath {realpath}");
            let (r, fs) = after(fs_with_a_way_out(realpath), &k, Request::Mkdir { server: w(), path: "/site/out/new".into() });
            assert!(denied(&r) && !fs.nodes.contains_key("/etc/new"), "mkdir, realpath {realpath}");
            let (r, fs) = after(fs_with_a_way_out(realpath), &k, Request::Rename { server: w(), from: "/site/real.txt".into(), to: "/site/out/x".into(), overwrite: false });
            assert!(denied(&r) && !fs.nodes.contains_key("/etc/x"), "rename, realpath {realpath}");
            let (r, _) = after(fs_with_a_way_out(realpath), &k, Request::Chmod { server: w(), path: "/site/out/passwd".into(), mode: 0o777 });
            assert!(denied(&r), "chmod, realpath {realpath}");
            let d = tmpdir(&format!("out-{realpath}"));
            std::fs::write(d.join("x"), "boese").unwrap();
            let mut k2 = k.clone();
            k2.local_dirs = vec![d.clone()];
            let (r, fs) = after(fs_with_a_way_out(realpath), &k2, Request::Put { server: w(), locals: vec![d.join("x")], remote_dir: "/site/out".into(), overwrite: true });
            assert!(r.is_err() && !fs.nodes.contains_key("/etc/x"), "put, realpath {realpath}");
        }
    }

    #[test]
    fn a_linked_file_is_read_only_when_it_really_lies_inside() {
        let k = web_key(&Right::ALL, vec![]);
        let w = || "Web".to_string();
        let (r, _) = after(fs_with_a_way_out(true), &k, Request::ReadText { server: w(), path: "/site/conf".into() });
        assert!(denied(&r), "{:?}", r.map_err(|e| e.message()));
        let (r, _) = after(fs_with_a_way_out(true), &k, Request::ReadText { server: w(), path: "/site/alias".into() });
        assert_eq!(r.map_err(|e| e.message()).unwrap(), json!({ "text": "ok" }));
        // a server that cannot tell where a link leads: no link is read at all
        let (r, _) = after(fs_with_a_way_out(false), &k, Request::ReadText { server: w(), path: "/site/conf".into() });
        assert!(denied(&r));
        let (r, _) = after(fs_with_a_way_out(false), &k, Request::ReadText { server: w(), path: "/site/alias".into() });
        assert!(denied(&r));
        // plain files stay readable either way
        for realpath in [true, false] {
            let (r, _) = after(fs_with_a_way_out(realpath), &k, Request::ReadText { server: w(), path: "/site/real.txt".into() });
            assert_eq!(r.map_err(|e| e.message()).unwrap(), json!({ "text": "ok" }));
        }
    }

    #[test]
    fn recursive_delete_of_a_link_removes_only_the_link() {
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/current", Node::Link("/releases/1".into())), ("/releases", Node::Dir), ("/releases/1", Node::Dir), ("/releases/1/a.txt", Node::File(b"a".to_vec()))]);
        let k = web_key(&[Right::Delete], vec![]);
        let (r, fs) = after(fs, &k, Request::Delete { server: "Web".into(), path: "current".into(), recursive: true });
        assert!(r.is_ok(), "{:?}", r.err().map(|e| e.message()));
        assert!(fs.nodes.contains_key("/releases/1/a.txt"), "target untouched");
        assert!(!fs.nodes.contains_key("/site/current"), "link gone");
    }

    #[test]
    fn recursive_delete_never_follows_links_inside() {
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/data", Node::Dir), ("/site/data/up", Node::Link("/shared".into())), ("/site/data/f.txt", Node::File(vec![])), ("/shared", Node::Dir), ("/shared/x", Node::File(b"x".to_vec()))]);
        let k = web_key(&[Right::Delete], vec![]);
        let (r, fs) = after(fs, &k, Request::Delete { server: "Web".into(), path: "/site/data".into(), recursive: true });
        assert!(r.is_ok(), "{:?}", r.err().map(|e| e.message()));
        assert!(fs.nodes.contains_key("/shared/x"));
        assert!(!fs.nodes.contains_key("/site/data"));
    }

    #[test]
    fn folder_that_really_lies_outside_is_not_deleted() {
        // the server reports the link as a folder, but tells where it really is
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/current", Node::Link("/releases/1".into())), ("/releases", Node::Dir), ("/releases/1", Node::Dir), ("/releases/1/a.txt", Node::File(b"a".to_vec()))]);
        fs.links_look_like_dirs = true;
        let k = web_key(&[Right::Delete], vec![]);
        let (r, fs) = after(fs, &k, Request::Delete { server: "Web".into(), path: "/site/current".into(), recursive: true });
        assert!(matches!(r, Err(OpError::Denied(_))), "{:?}", r.map(|_| ()).map_err(|e| e.message()));
        assert!(fs.nodes.contains_key("/releases/1/a.txt"));
    }

    #[test]
    fn upload_without_overwrite_refuses_a_name_in_other_case() {
        let d = tmpdir("case");
        std::fs::write(d.join("Index.html"), "neu").unwrap();
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/index.html", Node::File(b"alt".to_vec()))]);
        fs.case_insensitive = true;
        let k = web_key(&[Right::Upload], vec![d.clone()]);
        let (r, fs) = after(fs, &k, Request::Put { server: "Web".into(), locals: vec![d.join("Index.html")], remote_dir: "/site".into(), overwrite: false });
        assert!(r.is_err());
        assert_eq!(fs.file("/site/index.html"), Some(&b"alt".to_vec()));
    }

    #[test]
    fn upload_refuses_when_the_target_cannot_be_checked() {
        let d = tmpdir("nocheck");
        std::fs::write(d.join("a.txt"), "neu").unwrap();
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"alt".to_vec()))]);
        fs.fail_lstat = true;
        let k = web_key(&[Right::Upload], vec![d.clone()]);
        let (r, fs) = after(fs, &k, Request::Put { server: "Web".into(), locals: vec![d.join("a.txt")], remote_dir: "/site".into(), overwrite: false });
        assert!(r.is_err());
        assert_eq!(fs.file("/site/a.txt"), Some(&b"alt".to_vec()));
    }

    #[test]
    fn upload_never_writes_through_a_link_on_the_server() {
        let d = tmpdir("link");
        std::fs::write(d.join("conf"), "boese").unwrap();
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/conf", Node::Link("/etc/passwd".into())), ("/etc", Node::Dir), ("/etc/passwd", Node::File(b"root".to_vec()))]);
        let k = web_key(&[Right::Upload, Right::Overwrite], vec![d.clone()]);
        let (r, fs) = after(fs, &k, Request::Put { server: "Web".into(), locals: vec![d.join("conf")], remote_dir: "/site".into(), overwrite: true });
        assert!(r.is_err());
        assert_eq!(fs.file("/etc/passwd"), Some(&b"root".to_vec()));
    }

    #[test]
    fn upload_new_and_overwrite_with_right() {
        let d = tmpdir("put");
        std::fs::write(d.join("a.txt"), "eins").unwrap();
        let fs = FakeFs::with(&[("/site", Node::Dir)]);
        let k = web_key(&[Right::Upload, Right::Overwrite], vec![d.clone()]);
        let mut s = fake_session(fs);
        s.run(&k, Request::Put { server: "Web".into(), locals: vec![d.join("a.txt")], remote_dir: "/site/sub".into(), overwrite: false }).unwrap();
        std::fs::write(d.join("a.txt"), "zwei").unwrap();
        assert!(s.run(&k, Request::Put { server: "Web".into(), locals: vec![d.join("a.txt")], remote_dir: "/site/sub".into(), overwrite: false }).is_err());
        s.run(&k, Request::Put { server: "Web".into(), locals: vec![d.join("a.txt")], remote_dir: "/site/sub".into(), overwrite: true }).unwrap();
        let v = s.run(&k, Request::ReadText { server: "Web".into(), path: "/site/sub/a.txt".into() });
        assert!(v.is_err(), "ReadText needs Read");
        let rk = web_key(&[Right::Read], vec![d.clone()]);
        assert_eq!(s.run(&rk, Request::ReadText { server: "Web".into(), path: "sub/a.txt".into() }).unwrap()["text"], "zwei");
    }

    #[test]
    fn rename_with_overwrite_keeps_the_target_when_it_fails() {
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"neu".to_vec())), ("/site/b.txt", Node::File(b"alt".to_vec()))]);
        fs.fail_rename_at = Some(2); // putting the old one aside works, the real rename fails
        let k = web_key(&[Right::Rename, Right::Overwrite], vec![]);
        let (r, fs) = after(fs, &k, Request::Rename { server: "Web".into(), from: "a.txt".into(), to: "b.txt".into(), overwrite: true });
        assert!(r.is_err());
        assert_eq!(fs.file("/site/b.txt"), Some(&b"alt".to_vec()), "old target back in place");
        assert_eq!(fs.file("/site/a.txt"), Some(&b"neu".to_vec()));
    }

    #[test]
    fn rename_with_overwrite_says_where_the_old_file_is_when_it_cannot_be_put_back() {
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"neu".to_vec())), ("/site/b.txt", Node::File(b"alt".to_vec()))]);
        fs.fail_renames_from = Some(2); // put aside, then the server stops renaming altogether
        let k = web_key(&[Right::Rename, Right::Overwrite], vec![]);
        let (r, fs) = after(fs, &k, Request::Rename { server: "Web".into(), from: "a.txt".into(), to: "b.txt".into(), overwrite: true });
        let m = r.unwrap_err().message();
        let aside = fs.nodes.keys().find(|k| k.contains("oconn-old")).expect("the old file still lies aside").clone();
        assert!(m.contains(&aside), "{m}");
    }

    #[test]
    fn a_text_read_that_breaks_off_says_why() {
        let mut fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"server-data".to_vec()))]);
        fs.fail_read = true;
        let k = web_key(&[Right::Read], vec![]);
        let (r, _) = after(fs, &k, Request::ReadText { server: "Web".into(), path: "a.txt".into() });
        let m = r.unwrap_err().message();
        assert!(m.contains("426"), "{m}");
        // a file over the limit is still refused as too big, before anything is read
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/big.txt", Node::File(vec![b'x'; MAX_TEXT as usize + 1]))]);
        let (r, _) = after(fs, &k, Request::ReadText { server: "Web".into(), path: "big.txt".into() });
        assert_eq!(r.unwrap_err().message(), tf("agents.err.too_big", &[("path", &"/site/big.txt")]));
    }

    #[test]
    fn an_upload_that_fails_in_part_says_what_was_sent() {
        let d = tmpdir("putpart");
        std::fs::write(d.join("one.txt"), "eins").unwrap();
        std::fs::write(d.join("two.txt"), "zwei").unwrap();
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/up", Node::Dir), ("/site/up/two.txt", Node::File(b"alt".to_vec()))]);
        let k = web_key(&[Right::Upload], vec![d.clone()]);
        let (r, fs) = after(fs, &k, Request::Put { server: "Web".into(), locals: vec![d.join("one.txt"), d.join("two.txt")], remote_dir: "up".into(), overwrite: false });
        assert_eq!(fs.file("/site/up/one.txt"), Some(&b"eins".to_vec()));
        let m = r.unwrap_err().message();
        assert!(m.contains("/site/up/two.txt"), "{m}");
        assert!(m.contains("/site/up/one.txt"), "the file that did arrive is named: {m}");
    }

    #[test]
    fn rename_with_overwrite_replaces_and_cleans_up() {
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"neu".to_vec())), ("/site/b.txt", Node::File(b"alt".to_vec()))]);
        let k = web_key(&[Right::Rename, Right::Overwrite], vec![]);
        let (r, fs) = after(fs, &k, Request::Rename { server: "Web".into(), from: "a.txt".into(), to: "b.txt".into(), overwrite: true });
        assert!(r.is_ok());
        assert_eq!(fs.file("/site/b.txt"), Some(&b"neu".to_vec()));
        assert_eq!(fs.nodes.len(), 3, "nothing left over: {:?}", fs.nodes.keys().collect::<Vec<_>>());
    }

    #[test]
    fn rename_out_of_the_start_path_is_denied() {
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(vec![]))]);
        let k = web_key(&[Right::Rename], vec![]);
        let (r, _) = after(fs, &k, Request::Rename { server: "Web".into(), from: "a.txt".into(), to: "/tmp/a.txt".into(), overwrite: false });
        assert!(matches!(r, Err(OpError::Denied(_))));
    }

    #[test]
    fn silent_download_to_a_share_outside_the_folders_is_refused_untouched() {
        let d = tmpdir("share");
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"server".to_vec()))]);
        let k = web_key(&[Right::Read], vec![d]);
        let mut s = fake_session(fs);
        let share = PathBuf::from(if cfg!(windows) { "\\\\192.0.2.1\\x\\y" } else { "/net/192.0.2.1/x/y" });
        let started = std::time::Instant::now();
        let e = s.run(&k, Request::Get { server: "Web".into(), remote: "a.txt".into(), local: share.clone(), overwrite: false }).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(1), "the share was contacted");
        assert_eq!(e.exit_code(), 3);
        assert_eq!(e.message(), Denied::Path(share.display().to_string()).message());
    }

    #[test]
    fn download_never_replaces_a_local_file_without_overwrite() {
        let d = tmpdir("get");
        std::fs::write(d.join("a.txt"), "lokal").unwrap();
        let fs = FakeFs::with(&[("/site", Node::Dir), ("/site/a.txt", Node::File(b"server".to_vec()))]);
        let k = web_key(&[Right::Read], vec![d.clone()]);
        let mut s = fake_session(fs);
        assert!(s.run(&k, Request::Get { server: "Web".into(), remote: "a.txt".into(), local: d.clone(), overwrite: false }).is_err());
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "lokal");
        s.run(&k, Request::Get { server: "Web".into(), remote: "a.txt".into(), local: d.join("b.txt"), overwrite: false }).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "server");
    }

    #[test]
    fn upload_of_a_folder_that_links_back_up_ends() {
        let d = tmpdir("loop");
        std::fs::create_dir_all(d.join("proj").join("sub")).unwrap();
        std::fs::write(d.join("proj").join("sub").join("f.txt"), "x").unwrap();
        let link = d.join("proj").join("sub").join("up");
        #[cfg(windows)]
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(d.join("proj")).output().unwrap().status.success();
        #[cfg(unix)]
        let ok = std::os::unix::fs::symlink(d.join("proj"), &link).is_ok();
        assert!(ok);
        let fs = FakeFs::with(&[("/site", Node::Dir)]);
        let k = web_key(&[Right::Upload], vec![d.clone()]);
        let (r, fs) = after(fs, &k, Request::Put { server: "Web".into(), locals: vec![d.join("proj")], remote_dir: "/site".into(), overwrite: false });
        assert!(r.is_ok(), "{:?}", r.err().map(|e| e.message()));
        assert!(fs.nodes.contains_key("/site/proj/sub/f.txt"));
    }

    #[test]
    fn visible_mode_resolves_the_login_and_checks_paths() {
        let web = sess("Web", "");
        let k = web_key(&[Right::Read, Right::Upload], vec![]);
        let r = resolve_for_ui(std::slice::from_ref(&web), &[login(&web)], "", &k, "Web").unwrap();
        assert_eq!((r.site.password.as_str(), r.start.as_str(), label(&r.server).as_str()), ("geheim", "/site", "Web"));
        assert!(!r.lacks_password);
        // without a sealed password it is marked (refused by the caller, never asked for)
        assert!(resolve_for_ui(std::slice::from_ref(&web), &[], "", &k, "Web").unwrap().lacks_password);
        let d = tmpdir("uiplan");
        std::fs::write(d.join("f.txt"), "x").unwrap();
        let other = tmpdir("uiplan-other");
        std::fs::write(other.join("g.txt"), "x").unwrap();
        let k = web_key(&[Right::Read, Right::Upload], vec![d.clone()]);
        let sid = sref(&web);
        assert_eq!(plan_get(&k, &sid, "a.txt", &d).unwrap(), ("/site/a.txt".to_string(), d.join("a.txt")));
        assert_eq!(plan_get(&k, &sid, "a.txt", &other.join("a.txt")).unwrap_err().exit_code(), 3);
        assert_eq!(plan_get(&k, &sid, "/etc/passwd", &d).unwrap_err().exit_code(), 3);
        let plan = plan_put(&k, &sid, &[d.join("f.txt")], "up").unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].1, "/site/up/f.txt");
        assert_eq!(plan_put(&k, &sid, &[other.join("g.txt")], "up").unwrap_err().exit_code(), 3);
        assert_eq!(plan_put(&k, &sid, &[d.join("f.txt")], "/etc").unwrap_err().exit_code(), 3);
    }
}

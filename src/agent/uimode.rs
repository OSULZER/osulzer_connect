//! Agent FTP requests carried out visibly in the running app (`--ui`). The decisions live here, apart from the
//! window code: what needs the person's OK, how answers look, which tab an agent may use.

use super::grant::{AgentKey, Agents, Denied, ServerRef};
use super::ops::{OpError, Request, Resolved};
use super::secrets::Login;
use crate::ftp::session::ItemState;
use crate::session::Session;
use crate::i18n::tf;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The answer while the lock screen is on.
pub const LOCKED: &str = "app locked";
/// The answer after Stop in the remote control banner.
pub const STOPPED: &str = "stopped by the person";
/// The answer after the person refused it ("ask" mode).
pub const REFUSED: &str = "refused by the person";

/// An agent tab: a file tab opened for an access key, logged in with the key's login.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentMark {
    pub key_id: u64,
    pub key_name: String,
    pub server: ServerRef,
}

/// The answer to a request that worked.
pub fn ok(result: Value) -> Value {
    json!({ "ok": true, "result": result })
}

/// The answer to a request that did not work, with the exit code for the caller.
pub fn fail(e: &OpError) -> Value {
    json!({ "ok": false, "code": e.exit_code(), "error": e.message() })
}

/// Nothing is opened while the lock screen is on.
pub fn refuse_locked(locked: bool) -> Option<Value> {
    locked.then(|| fail(&OpError::Unavailable(LOCKED.into())))
}

/// The lock screen refuses a request before anything else runs (no logins, no paths): the answer, and the key and
/// request when the token is known (for the log line).
pub fn refuse_locked_request(locked: bool, agents: &Agents, args: &Value) -> Option<(Value, Option<(AgentKey, Request)>)> {
    let answer = refuse_locked(locked)?;
    let known = accept(agents, args).ok().map(|(key, _, req)| (key, req));
    Some((answer, known))
}

/// What needs the person's OK in "ask" mode: everything that changes something (put, mkdir, mv, rm, chmod),
/// and a download only when it replaces a local file. Give it the checked request (`prepare`): a download looks
/// whether its resolved target exists, as given (never resolved again).
pub fn ftp_needs_approval(req: &Request) -> bool {
    match req {
        Request::Servers | Request::List { .. } | Request::Stat { .. } | Request::ReadText { .. } => false,
        Request::Get { local, overwrite, .. } => *overwrite && local.exists(),
        Request::Put { .. } | Request::Mkdir { .. } | Request::Rename { .. } | Request::Delete { .. } | Request::Chmod { .. } => true,
    }
}

/// Where a download goes: into a folder under the remote file's name, otherwise the path itself.
pub fn download_target(remote: &str, local: &Path) -> PathBuf {
    if local.is_dir() { local.join(crate::ftp::remote::file_name(remote)) } else { local.to_path_buf() }
}

/// A request from the control port (`{"key": token, "request": ...}`): the enabled key for the token, the
/// token itself (it opens the key's logins) and the request.
pub fn accept(agents: &Agents, args: &Value) -> Result<(AgentKey, String, Request), OpError> {
    let token = args["key"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or(Denied::NoKey)?;
    let key = agents.find(token).cloned().ok_or(Denied::BadKey)?;
    let req = serde_json::from_value::<Request>(args["request"].clone()).map_err(|e| OpError::Usage(e.to_string()))?;
    Ok((key, token.to_string(), req))
}

/// The agent tab of this key for this server among the tabs' marks (never a tab of the person).
pub fn find_agent_tab<'a>(marks: impl IntoIterator<Item = Option<&'a AgentMark>>, key_id: u64, server: &ServerRef) -> Option<usize> {
    marks.into_iter().position(|m| m.is_some_and(|m| m.key_id == key_id && m.server.same(server)))
}

/// What a request does, for the person (the approval and the banner): key name comes separately.
pub fn describe(l: crate::i18n::Lang, req: &Request) -> String {
    use crate::i18n::{t_in, tf_in};
    let local = |p: &Path| p.display().to_string();
    match req {
        Request::Servers => t_in(l, "agents.ui.do.servers").to_string(),
        Request::List { server, path } => tf_in(l, "agents.ui.do.list", &[("path", path), ("server", server)]),
        Request::Stat { server, path } => tf_in(l, "agents.ui.do.stat", &[("path", path), ("server", server)]),
        Request::ReadText { server, path } => tf_in(l, "agents.ui.do.read_text", &[("path", path), ("server", server)]),
        Request::Get { server, remote, local: to, overwrite } => {
            let k = if *overwrite { "agents.ui.do.download_over" } else { "agents.ui.do.download" };
            tf_in(l, k, &[("path", remote), ("server", server), ("local", &local(to))])
        }
        Request::Put { server, locals, remote_dir, overwrite } => {
            let k = if *overwrite { "agents.ui.do.upload_over" } else { "agents.ui.do.upload" };
            let files = locals.iter().map(|p| local(p)).collect::<Vec<_>>().join(", ");
            tf_in(l, k, &[("local", &files), ("path", remote_dir), ("server", server)])
        }
        Request::Mkdir { server, path } => tf_in(l, "agents.ui.do.mkdir", &[("path", path), ("server", server)]),
        Request::Rename { server, from, to, .. } => tf_in(l, "agents.ui.do.rename", &[("path", from), ("to", to), ("server", server)]),
        Request::Delete { server, path, recursive } => {
            let k = if *recursive { "agents.ui.do.delete_all" } else { "agents.ui.do.delete" };
            tf_in(l, k, &[("path", path), ("server", server)])
        }
        Request::Chmod { server, path, mode } => tf_in(l, "agents.ui.do.chmod", &[("path", path), ("server", server), ("mode", &format!("{mode:o}"))]),
    }
}

/// The folder the agent tab shows after a request: (path as given, show its parent instead).
pub fn folder_to_show(req: &Request) -> Option<(String, bool)> {
    match req {
        Request::Servers => None,
        Request::List { path, .. } => Some((path.clone(), false)),
        Request::Put { remote_dir, .. } => Some((remote_dir.clone(), false)),
        Request::Get { remote: path, .. }
        | Request::Stat { path, .. }
        | Request::ReadText { path, .. }
        | Request::Mkdir { path, .. }
        | Request::Delete { path, .. }
        | Request::Chmod { path, .. } => Some((path.clone(), true)),
        Request::Rename { to, .. } => Some((to.clone(), true)),
    }
}

/// The agent tab's queue stopped because connecting failed for good (login refused, host key refused, the
/// transfer connections gave up): the job would never end, so it ends with this error. A pause of the person
/// alone keeps the job waiting.
pub fn connection_gave_up(paused: bool, gave_up: Option<&str>, state: &crate::ftp::session::ConnState) -> Option<String> {
    if !paused {
        return None;
    }
    match (gave_up, state) {
        (Some(e), _) => Some(e.to_string()),
        (None, crate::ftp::session::ConnState::Failed(e)) => Some(e.clone()),
        _ => None,
    }
}

/// One finished file of a transfer job.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub local: PathBuf,
    pub remote: String,
    pub state: ItemState,
    pub bytes: u64,
    /// The person (or Stop) cancelled it while it ran.
    pub cancelled: bool,
}

/// The files of one agent job and what became of them so far.
pub struct JobWait {
    pub items: HashSet<u64>,
    pub outcomes: Vec<Outcome>,
}

impl JobWait {
    pub fn new(items: Vec<u64>) -> JobWait {
        JobWait { items: items.into_iter().collect(), outcomes: vec![] }
    }
    /// Some of its files are still in the queue.
    pub fn open(&self, mut queue: impl Iterator<Item = u64>) -> bool {
        queue.any(|id| self.items.contains(&id))
    }
}

/// Hands each finished agent file to the job waiting for it; files nobody waits for (of stopped requests) go.
pub fn sort_outcomes(done: Vec<(u64, Outcome)>, waits: &mut [&mut JobWait]) {
    for (id, o) in done {
        if let Some(w) = waits.iter_mut().find(|w| w.items.contains(&id)) {
            w.outcomes.push(o);
        }
    }
}

/// The answer once a transfer job is over, shaped as the silent mode answers. Files that never finished or were
/// cancelled while running (the person cancelled the job) mean it was stopped.
pub fn job_answer(download: bool, expected: usize, outcomes: &[Outcome]) -> Result<Value, OpError> {
    if outcomes.len() < expected || outcomes.iter().any(|o| o.cancelled) {
        return Err(OpError::Stopped(STOPPED.into()));
    }
    let mut done = vec![];
    let mut failed = vec![];
    for o in outcomes {
        let local = o.local.display().to_string();
        let target = if download { local.clone() } else { o.remote.clone() };
        match &o.state {
            ItemState::Done => {
                let (source, target) = if download { (o.remote.clone(), local) } else { (local, o.remote.clone()) };
                done.push(json!({ "source": source, "target": target, "bytes": o.bytes }));
            }
            ItemState::Skipped => failed.push(tf("agents.err.exists", &[("path", &target)])),
            ItemState::Failed(e) => failed.push(format!("{target}: {e}")),
            _ => failed.push(format!("{target}: ?")),
        }
    }
    if failed.is_empty() { Ok(Value::Array(done)) } else { Err(OpError::Failed(failed.join("\n"))) }
}

/// A transfer, checked: download or upload, each local file with its remote path and size, overwrite.
pub struct Transfer {
    pub download: bool,
    pub files: Vec<(PathBuf, String, u64)>,
    pub overwrite: bool,
}

/// A request checked through (server, rights, paths, password), ready to be asked about and carried out.
pub struct Prepared {
    pub key: AgentKey,
    pub req: Request,
    pub logins: Vec<Login>,
    /// The server (all but `Servers`).
    pub found: Option<Resolved>,
    /// The server as the log names it.
    pub server: String,
    /// The folder the agent tab shows afterwards.
    pub show: Option<String>,
    pub transfer: Option<Transfer>,
    /// In "ask" mode the person confirms it first (decided on the checked paths).
    pub needs_approval: bool,
}

/// A request refused while it was checked; key and request when known (for the log).
#[derive(Debug)]
pub struct Refused {
    pub key: Option<AgentKey>,
    pub req: Option<Request>,
    pub server: String,
    pub error: OpError,
}

/// Checks a request completely before anyone is asked: the rights of the key as it is now, the server, every remote
/// and local path (as silent mode does), then the password. Touches the disk (local paths), so it runs off the
/// window's thread.
pub fn prepare(key: AgentKey, req: Request, sessions: &[Session], logins: Vec<Login>, default_login: &str) -> Result<Prepared, Refused> {
    let query = req.server().unwrap_or_default().to_string();
    let refuse = |key: &AgentKey, req: &Request, server: &str, error: OpError| Refused { key: Some(key.clone()), req: Some(req.clone()), server: server.to_string(), error };
    for r in super::ops::required_rights(&req) {
        if let Err(d) = super::grant::need(&key, r) {
            return Err(refuse(&key, &req, &query, OpError::Denied(d)));
        }
    }
    if let Request::Servers = req {
        return Ok(Prepared { key, req, logins, found: None, server: String::new(), show: None, transfer: None, needs_approval: false });
    }
    let found = super::ops::resolve_for_ui(sessions, &logins, default_login, &key, &query).map_err(|e| refuse(&key, &req, &query, e))?;
    let server = super::ops::label(&found.server);
    let (transfer, checked) = match &req {
        Request::Get { server: s, remote, local, overwrite } => {
            let (p, target) = super::ops::plan_get(&key, &found.server, remote, local).map_err(|e| refuse(&key, &req, &server, e))?;
            let checked = Request::Get { server: s.clone(), remote: p.clone(), local: target.clone(), overwrite: *overwrite };
            (Some(Transfer { download: true, files: vec![(target, p, 0)], overwrite: *overwrite }), checked)
        }
        Request::Put { locals, remote_dir, overwrite, .. } => {
            let plan = super::ops::plan_put(&key, &found.server, locals, remote_dir).map_err(|e| refuse(&key, &req, &server, e))?;
            let files = plan.into_iter().map(|(l, r)| {
                let size = std::fs::metadata(&l).map(|m| m.len()).unwrap_or(0);
                (l, r, size)
            });
            (Some(Transfer { download: false, files: files.collect(), overwrite: *overwrite }), req.clone())
        }
        _ => (None, req.clone()),
    };
    if found.lacks_password {
        return Err(refuse(&key, &req, &server, OpError::Failed(super::ops::t_no_password())));
    }
    let show = folder_to_show(&req).and_then(|(p, parent)| {
        let p = super::grant::check_remote(&key, &found.server, &p).ok()?;
        Some(if parent { crate::ftp::remote::parent(&p) } else { p })
    });
    let needs_approval = ftp_needs_approval(&checked);
    Ok(Prepared { key, req, logins, found: Some(found), server, show, transfer, needs_approval })
}

/// `prepare` for a request from the control port: the key for its token, the key's own logins (sealed with the
/// token, so this works with a locked vault), then every check.
pub fn prepare_request(agents: &Agents, args: &Value, sessions: &[Session], default_login: &str) -> Result<Prepared, Refused> {
    let (key, token, req) = accept(agents, args).map_err(|error| {
        // a request that can be read, with a key that is not known: the attempt is logged
        if let Ok(req) = serde_json::from_value::<Request>(args["request"].clone()) {
            super::audit::unknown_key(&req, &error.message());
        }
        Refused { key: None, req: None, server: String::new(), error }
    })?;
    let logins = match super::secrets::logins_for(&key, &token) {
        Ok(l) => l,
        Err(e) if e == super::secrets::NO_ENTRY => vec![],
        Err(e) => return Err(Refused { server: req.server().unwrap_or_default().to_string(), key: Some(key), req: Some(req), error: OpError::Failed(e) }),
    };
    prepare(key, req, sessions, logins, default_login)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sref(name: &str) -> ServerRef {
        ServerRef { folder: "web".into(), name: name.into(), protocol: "sftp".into(), host: "h1".into(), port: 22, user: "bob".into() }
    }

    #[test]
    fn locked_app_refuses_before_any_other_work() {
        let mut agents = Agents::default();
        agents.add("Claude", "good-token");
        let args = json!({ "key": "good-token", "request": Request::List { server: "web01".into(), path: "/x".into() } });
        assert!(refuse_locked_request(false, &agents, &args).is_none());
        let (v, known) = refuse_locked_request(true, &agents, &args).expect("refused");
        assert_eq!(v["code"], 5);
        // the key is named for the log line when the token is known
        let (k, req) = known.expect("key known");
        assert_eq!((k.name.as_str(), req.action()), ("Claude", "list"));
        let (v, known) = refuse_locked_request(true, &agents, &json!({ "key": "wrong" })).expect("refused");
        assert_eq!(v["code"], 5);
        assert!(known.is_none());
    }

    #[test]
    fn approval_is_decided_on_the_target_as_given() {
        // a resolved target is never resolved again: a folder there is replaced, so it is asked about
        let dir = std::env::temp_dir().join(format!("oconn-uimode-given-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let get = Request::Get { server: "web01".into(), remote: "/a/missing.txt".into(), local: dir.clone(), overwrite: true };
        assert!(ftp_needs_approval(&get));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_request_refused_when_locked() {
        let v = refuse_locked(true).expect("refused");
        assert_eq!(v["ok"], false);
        assert_eq!(v["code"], 5);
        assert_eq!(v["error"], "app locked");
        assert!(refuse_locked(false).is_none());
    }

    #[test]
    fn approval_table_for_ftp() {
        let s = || "web01".to_string();
        let p = || "/x".to_string();
        assert!(!ftp_needs_approval(&Request::Servers));
        assert!(!ftp_needs_approval(&Request::List { server: s(), path: p() }));
        assert!(!ftp_needs_approval(&Request::Stat { server: s(), path: p() }));
        assert!(!ftp_needs_approval(&Request::ReadText { server: s(), path: p() }));
        assert!(ftp_needs_approval(&Request::Put { server: s(), locals: vec![], remote_dir: p(), overwrite: false }));
        assert!(ftp_needs_approval(&Request::Mkdir { server: s(), path: p() }));
        assert!(ftp_needs_approval(&Request::Rename { server: s(), from: p(), to: p(), overwrite: false }));
        assert!(ftp_needs_approval(&Request::Delete { server: s(), path: p(), recursive: false }));
        assert!(ftp_needs_approval(&Request::Chmod { server: s(), path: p(), mode: 0o644 }));
        // a download asks only when it replaces a local file
        let dir = std::env::temp_dir().join(format!("oconn-uimode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("there.txt");
        std::fs::write(&existing, b"x").unwrap();
        let get = |local: PathBuf, overwrite: bool| Request::Get { server: s(), remote: "/a/there.txt".into(), local, overwrite };
        assert!(!ftp_needs_approval(&get(dir.join("new.txt"), true)));
        assert!(!ftp_needs_approval(&get(existing.clone(), false)));
        assert!(ftp_needs_approval(&get(existing.clone(), true)));
        // into a folder: the file of the same name there counts
        assert!(ftp_needs_approval(&get(dir.clone(), true)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An attempt with a key the app does not know is in the log, without the key that was tried.
    #[test]
    fn an_attempt_with_an_unknown_key_is_in_the_log() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = format!("/tried-{nanos}");
        let args = json!({ "key": "oconn_not-a-real-key", "request": Request::Delete { server: "web".into(), path: path.clone(), recursive: false } });
        assert!(prepare_request(&Agents::default(), &args, &[], "").is_err());
        let log = std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains(&path)).collect();
        assert_eq!(mine.len(), 1, "{mine:?}");
        let f: Vec<&str> = mine[0].split('\t').collect();
        assert_eq!((f[1], f[2], f[3], f[4]), ("?", "web", "delete", path.as_str()));
        assert!(!mine[0].contains("not-a-real-key"));
    }

    #[test]
    fn wrong_token_on_control_port_is_refused() {
        let mut agents = Agents::default();
        let key = agents.add("Claude", "good-token");
        let args = |token: &str| json!({ "key": token, "request": Request::Servers });
        let (k, token, req) = accept(&agents, &args("good-token")).expect("accepted");
        assert_eq!((k.id, token.as_str(), req.action()), (key.id, "good-token", "servers"));
        let e = accept(&agents, &args("wrong")).unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert!(!e.message().contains("wrong"), "the token is never repeated");
        // a key switched off is refused the same way
        agents.keys[0].enabled = false;
        assert_eq!(accept(&agents, &args("good-token")).unwrap_err().exit_code(), 3);
        // no token at all, or no request that can be read
        assert_eq!(accept(&agents, &json!({ "request": Request::Servers })).unwrap_err().exit_code(), 3);
        agents.keys[0].enabled = true;
        assert_eq!(accept(&agents, &json!({ "key": "good-token", "request": "nonsense" })).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn agent_tab_is_reused_only_for_same_key_and_server() {
        let mine = AgentMark { key_id: 7, key_name: "Claude".into(), server: sref("web01") };
        let other_key = AgentMark { key_id: 8, ..mine.clone() };
        let other_server = AgentMark { server: sref("web02"), ..mine.clone() };
        // a person's tab (no mark) of the same server is never used
        let marks = [None, Some(&other_key), Some(&other_server), None];
        assert_eq!(find_agent_tab(marks, 7, &sref("web01")), None);
        let marks = [None, Some(&other_key), Some(&other_server), Some(&mine)];
        assert_eq!(find_agent_tab(marks, 7, &sref("web01")), Some(3));
        // the same name pointing elsewhere is another server
        let mut moved = sref("web01");
        moved.host = "h2".into();
        assert_eq!(find_agent_tab(marks, 7, &moved), None);
    }

    #[test]
    fn the_person_is_told_key_server_action_and_path() {
        use crate::i18n::Lang;
        let put = Request::Put { server: "web/web01".into(), locals: vec![PathBuf::from("C:/site/index.html")], remote_dir: "/www".into(), overwrite: true };
        let en = describe(Lang::En, &put);
        assert!(en.contains("C:/site/index.html") && en.contains("/www") && en.contains("web/web01") && en.contains("replacing"), "{en}");
        let de = describe(Lang::De, &Request::Delete { server: "web01".into(), path: "/www/alt".into(), recursive: true });
        assert_eq!(de, "/www/alt auf web01 mit allem darin löschen");
    }

    #[test]
    fn folder_shown_after_a_request() {
        let s = || "web01".to_string();
        assert_eq!(folder_to_show(&Request::List { server: s(), path: "/www".into() }), Some(("/www".into(), false)));
        assert_eq!(folder_to_show(&Request::Mkdir { server: s(), path: "/www/neu".into() }), Some(("/www/neu".into(), true)));
        assert_eq!(folder_to_show(&Request::Rename { server: s(), from: "/a/x".into(), to: "/b/y".into(), overwrite: false }), Some(("/b/y".into(), true)));
        assert_eq!(folder_to_show(&Request::Put { server: s(), locals: vec![], remote_dir: "/up".into(), overwrite: false }), Some(("/up".into(), false)));
        assert_eq!(folder_to_show(&Request::Servers), None);
    }

    #[test]
    fn a_job_ends_when_the_tab_gives_up_connecting() {
        use crate::ftp::session::ConnState;
        assert_eq!(connection_gave_up(true, None, &ConnState::Failed("login refused".into())), Some("login refused".to_string()));
        // the transfer connections gave up while browsing still works
        assert_eq!(connection_gave_up(true, Some("too many connections"), &ConnState::Connected), Some("too many connections".to_string()));
        // paused by the person, or still trying: the job waits
        assert_eq!(connection_gave_up(true, None, &ConnState::Connected), None);
        assert_eq!(connection_gave_up(false, None, &ConnState::Failed("x".into())), None);
    }

    mod prepared {
        use super::*;
        use crate::agent::grant::{Right, ServerGrant, Servers};
        use crate::agent::secrets::Login;
        use crate::session::{Kind, Session};

        fn web() -> Session {
            Session { name: "Web".into(), kind: Kind::Sftp, host: "ftp.example.com".into(), port: 22, user: "bob".into(), ..Default::default() }
        }
        fn login() -> Vec<Login> {
            vec![Login { server: ServerRef::of(&web(), ""), password: "geheim".into() }]
        }
        fn key(rights: &[Right], dir: &Path) -> AgentKey {
            let mut k = AgentKey::new(1, "Claude", "tok");
            k.rights = rights.iter().copied().collect();
            k.servers = Servers::Only(vec![ServerGrant { server: ServerRef::of(&web(), ""), start_path: "/site".into() }]);
            k.local_dirs = vec![dir.to_path_buf()];
            k
        }
        fn dirs(name: &str) -> (PathBuf, PathBuf) {
            let base = std::env::temp_dir().join(format!("oconn-prep-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let (inside, outside) = (base.join("in"), base.join("out"));
            std::fs::create_dir_all(&inside).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(inside.join("there.txt"), "x").unwrap();
            std::fs::write(outside.join("secret.txt"), "x").unwrap();
            (inside, outside)
        }
        fn get(local: PathBuf, overwrite: bool) -> Request {
            Request::Get { server: "Web".into(), remote: "there.txt".into(), local, overwrite }
        }

        #[test]
        fn paths_outside_the_key_are_refused_before_anyone_is_asked() {
            let (inside, outside) = dirs("outside");
            let k = key(&[Right::Read, Right::Overwrite, Right::Upload], &inside);
            // a get or put outside the key's folders: code 3, nothing to approve (no existence check of the path)
            let e = prepare(k.clone(), get(outside.join("secret.txt"), true), &[web()], login(), "").err().unwrap();
            assert_eq!(e.error.exit_code(), 3);
            let put = Request::Put { server: "Web".into(), locals: vec![outside.join("secret.txt")], remote_dir: "/site".into(), overwrite: false };
            assert_eq!(prepare(k.clone(), put, &[web()], login(), "").err().unwrap().error.exit_code(), 3);
            // outside the start path on the server
            let put = Request::Put { server: "Web".into(), locals: vec![inside.join("there.txt")], remote_dir: "/etc".into(), overwrite: false };
            assert_eq!(prepare(k.clone(), put, &[web()], login(), "").err().unwrap().error.exit_code(), 3);
            // the approval is decided on the checked target
            assert!(prepare(k.clone(), get(inside.clone(), true), &[web()], login(), "").unwrap().needs_approval);
            assert!(!prepare(k.clone(), get(inside.join("new.txt"), true), &[web()], login(), "").unwrap().needs_approval);
            let put = Request::Put { server: "Web".into(), locals: vec![inside.join("there.txt")], remote_dir: "up".into(), overwrite: false };
            let p = prepare(k.clone(), put, &[web()], login(), "").unwrap();
            assert!(p.needs_approval);
            let t = p.transfer.unwrap();
            assert_eq!((t.download, t.files.len(), t.files[0].1.as_str(), t.files[0].2), (false, 1, "/site/up/there.txt", 1));
            // paths fine, but no sealed password: code 1, after the path checks
            assert_eq!(prepare(k, get(inside.join("new.txt"), false), &[web()], vec![], "").err().unwrap().error.exit_code(), 1);
        }

        #[test]
        fn download_to_a_share_outside_the_folders_is_refused_untouched() {
            let (inside, _) = dirs("share");
            let k = key(&[Right::Read], &inside);
            let share = PathBuf::from(if cfg!(windows) { "\\\\192.0.2.1\\x\\y" } else { "/net/192.0.2.1/x/y" });
            let started = std::time::Instant::now();
            let e = prepare(k, get(share.clone(), false), &[web()], login(), "").err().unwrap().error;
            assert!(started.elapsed() < std::time::Duration::from_secs(1), "the share was contacted");
            assert_eq!(e.exit_code(), 3);
            // the refusal names the path as given, whatever lies there
            assert_eq!(e.message(), Denied::Path(share.display().to_string()).message());
        }

        #[test]
        fn rights_are_checked_again_after_approval() {
            let (inside, _) = dirs("rights");
            let mut k = key(&[Right::Read, Right::Upload], &inside);
            let mkdir = || Request::Mkdir { server: "Web".into(), path: "neu".into() };
            assert!(prepare(k.clone(), mkdir(), &[web()], login(), "").unwrap().needs_approval);
            // the key lost the right while the person was asked: the second check refuses
            k.rights.remove(&Right::Upload);
            let e = prepare(k, mkdir(), &[web()], login(), "").err().unwrap();
            assert_eq!(e.error.exit_code(), 3);
            assert_eq!(e.key.map(|k| k.name), Some("Claude".to_string()));
        }
    }

    #[test]
    fn answers_carry_ok_and_exit_code() {
        assert_eq!(ok(json!([1])), json!({ "ok": true, "result": [1] }));
        let v = fail(&OpError::Stopped(STOPPED.into()));
        assert_eq!((v["ok"].clone(), v["code"].clone(), v["error"].clone()), (json!(false), json!(4), json!(STOPPED)));
    }

    #[test]
    fn job_answer_like_silent_mode() {
        let done = |l: &str, r: &str, bytes: u64| Outcome { local: l.into(), remote: r.into(), state: ItemState::Done, bytes, cancelled: false };
        let v = job_answer(true, 1, &[done("C:/d/a.txt", "/w/a.txt", 5)]).unwrap();
        assert_eq!(v, json!([{ "source": "/w/a.txt", "target": "C:/d/a.txt", "bytes": 5 }]));
        let v = job_answer(false, 1, &[done("C:/d/a.txt", "/w/a.txt", 5)]).unwrap();
        assert_eq!(v, json!([{ "source": "C:/d/a.txt", "target": "/w/a.txt", "bytes": 5 }]));
        // an existing target is skipped and reported, never asked about
        let skipped = Outcome { state: ItemState::Skipped, ..done("C:/d/b.txt", "/w/b.txt", 0) };
        let e = job_answer(false, 2, &[done("C:/d/a.txt", "/w/a.txt", 5), skipped]).unwrap_err();
        assert_eq!(e.exit_code(), 1);
        assert!(e.message().contains("/w/b.txt"), "{}", e.message());
        let failed = Outcome { state: ItemState::Failed("no space".into()), ..done("C:/d/c.txt", "/w/c.txt", 0) };
        assert!(job_answer(false, 1, &[failed]).unwrap_err().message().contains("no space"));
        // files that never ended: the job was cancelled by the person
        assert_eq!(job_answer(false, 2, &[done("C:/d/a.txt", "/w/a.txt", 5)]).unwrap_err().exit_code(), 4);
        // a running file cancelled by the person: stopped as well, not failed
        let cancelled = Outcome { state: ItemState::Failed("cancelled".into()), cancelled: true, ..done("C:/d/c.txt", "/w/c.txt", 0) };
        assert_eq!(job_answer(false, 2, &[done("C:/d/a.txt", "/w/a.txt", 5), cancelled]).unwrap_err().exit_code(), 4);
    }
}

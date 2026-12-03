//! `osulzer-connect ftp <command>`: the saved servers on the command line, with an access key.
//! Without `--ui` everything runs in this process (silent); with `--ui` the request goes to the running app.

use super::grant::{AgentKey, Agents, Denied};
use super::ops::{OpError, Request, Runner};
use super::secrets;
use crate::i18n::{t, tf};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const HELP: &str = "osulzer-connect ftp [--key <token>] [--json] [--overwrite] [--ui] <command> ...

Files on the saved FTP/FTPS/SFTP servers (and SSH sessions) an access key allows.
The access key is given with --key or the environment variable OSULZER_CONNECT_KEY.

Commands:
  servers                          servers this key may use
  ls <server> [path]               list a folder
  stat <server> <path>             details of a file or folder
  get <server> <remote> [local]    download a file (default: into the current folder)
  put <server> <local...> <dir>    upload files or folders into a remote folder
  mkdir <server> <path>            create a folder (with missing parents)
  mv <server> <from> <to>          rename or move
  rm <server> <path> [-r]          delete (folders only with -r)
  chmod <server> <mode> <path>     change permissions, mode in octal (e.g. 644)
  cat <server> <path>              print a text file (UTF-8, up to 1 MB)

Options:
  --key <token>   access key (instead of OSULZER_CONNECT_KEY)
  --json          output as JSON
  --overwrite     replace existing targets (the key needs the right \"overwrite\")
  --ui            let the running app carry the request out (it may ask the person first)

Exit codes: 0 ok, 1 failed, 2 wrong call, 3 denied, 4 stopped or refused by the person,
5 app locked or not reachable (only with --ui)."; // i18n-ok

/// What the command line asked for.
#[derive(Debug)]
pub struct Parsed {
    pub key: Option<String>,
    pub json: bool,
    pub ui: bool,
    /// None = print the help.
    pub request: Option<Request>,
}

fn usage(detail: &str) -> OpError {
    OpError::Usage(tf("agents.cli.usage", &[("detail", &detail)]))
}

fn absolute(p: &str) -> Result<PathBuf, OpError> {
    let p = PathBuf::from(p);
    if p == PathBuf::from(".") {
        return std::env::current_dir().map_err(|e| OpError::Failed(e.to_string()));
    }
    if p.is_absolute() {
        return Ok(p);
    }
    std::env::current_dir().map(|c| c.join(p)).map_err(|e| OpError::Failed(e.to_string()))
}

/// Parses the words after `ftp`. Flags may stand anywhere; `--` ends them.
pub fn parse(args: &[String]) -> Result<Parsed, OpError> {
    let (mut key, mut json, mut ui, mut overwrite, mut recursive, mut help) = (None, false, false, false, false, false);
    let mut words: Vec<&str> = Vec::new();
    let mut i = 0;
    let mut flags = true;
    while i < args.len() {
        let a = args[i].as_str();
        if !flags || !a.starts_with('-') || a == "-" {
            words.push(a);
        } else if a == "--" {
            flags = false;
        } else if a == "--key" {
            i += 1;
            key = Some(args.get(i).ok_or_else(|| usage("--key needs a value"))?.clone()); // i18n-ok
        } else if let Some(v) = a.strip_prefix("--key=") {
            key = Some(v.to_string());
        } else {
            match a {
                "--json" => json = true,
                "--ui" => ui = true,
                "--overwrite" => overwrite = true,
                "-r" | "--recursive" => recursive = true,
                "--help" | "-h" => help = true,
                _ => return Err(usage(&format!("unknown option {a}"))), // i18n-ok
            }
        }
        i += 1;
    }
    let mut parsed = Parsed { key, json, ui, request: None };
    if help || words.first() == Some(&"help") {
        return Ok(parsed);
    }
    let Some((&cmd, rest)) = words.split_first() else { return Err(usage("a command is needed")) }; // i18n-ok
    if recursive && cmd != "rm" {
        return Err(usage("-r only belongs to rm")); // i18n-ok
    }
    let need = |n: usize, what: &str| if rest.len() == n { Ok(()) } else { Err(usage(&format!("{cmd} {what}"))) };
    let s = |i: usize| rest[i].to_string();
    parsed.request = Some(match cmd {
        "servers" => {
            need(0, "takes no arguments")?; // i18n-ok
            Request::Servers
        }
        "ls" => {
            if !(1..=2).contains(&rest.len()) {
                return Err(usage("ls <server> [path]"));
            }
            Request::List { server: s(0), path: rest.get(1).map(|p| p.to_string()).unwrap_or_default() }
        }
        "stat" => {
            need(2, "<server> <path>")?;
            Request::Stat { server: s(0), path: s(1) }
        }
        "get" => {
            if !(2..=3).contains(&rest.len()) {
                return Err(usage("get <server> <remote> [local]"));
            }
            let local = match rest.get(2) {
                Some(l) => absolute(l)?,
                None => absolute(".")?,
            };
            Request::Get { server: s(0), remote: s(1), local, overwrite }
        }
        "put" => {
            if rest.len() < 3 {
                return Err(usage("put <server> <local...> <remote folder>"));
            }
            let locals = rest[1..rest.len() - 1].iter().map(|p| absolute(p)).collect::<Result<Vec<_>, _>>()?;
            Request::Put { server: s(0), locals, remote_dir: s(rest.len() - 1), overwrite }
        }
        "mkdir" => {
            need(2, "<server> <path>")?;
            Request::Mkdir { server: s(0), path: s(1) }
        }
        "mv" => {
            need(3, "<server> <from> <to>")?;
            Request::Rename { server: s(0), from: s(1), to: s(2), overwrite }
        }
        "rm" => {
            need(2, "<server> <path> [-r]")?;
            Request::Delete { server: s(0), path: s(1), recursive }
        }
        "chmod" => {
            need(3, "<server> <mode> <path>")?;
            let mode = crate::ftp::dialogs::chmod_bits(&rest[1]).ok_or_else(|| OpError::Usage(t("agents.cli.bad_mode").to_string()))?;
            Request::Chmod { server: s(0), path: s(2), mode }
        }
        "cat" => {
            need(2, "<server> <path>")?;
            Request::ReadText { server: s(0), path: s(1) }
        }
        other => return Err(usage(&format!("unknown command {other}"))), // i18n-ok
    });
    Ok(parsed)
}

/// The access key from `--key` or `OSULZER_CONNECT_KEY`.
pub fn token(arg: Option<String>) -> Result<String, Denied> {
    arg.or_else(|| std::env::var("OSULZER_CONNECT_KEY").ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or(Denied::NoKey)
}

/// The enabled key for a token.
pub fn key_for(token: &str) -> Result<AgentKey, Denied> {
    Agents::load().find(token).cloned().ok_or(Denied::BadKey)
}

/// A runner for a key: the sessions of the app, the key's sealed logins (none sealed = none), the default login.
pub fn runner_for(key: &AgentKey, token: &str) -> Result<Runner, OpError> {
    let store = crate::store::Store::load();
    let logins = match secrets::logins_for(key, token) {
        Ok(l) => l,
        Err(e) if e == secrets::NO_ENTRY => vec![],
        Err(e) => return Err(OpError::Failed(e)),
    };
    Ok(Runner::new(store.sessions, logins, &store.settings.default_login))
}

/// The answer of the app to a `--ui` request: the result, or exit code and message.
pub fn answer(v: Value) -> Result<Value, (i32, String)> {
    if v["ok"].as_bool() == Some(true) {
        return Ok(match v.get("result") {
            Some(r) => r.clone(),
            None => {
                let mut o = v.clone();
                if let Some(m) = o.as_object_mut() {
                    m.remove("ok");
                }
                o
            }
        });
    }
    let code = v["code"].as_i64().filter(|c| (1..=5).contains(c)).unwrap_or(1) as i32;
    Err((code, v["error"].as_str().unwrap_or("failed").to_string())) // i18n-ok
}

/// Sends a request to the running app. Unreachable = exit code 5, never a fallback to silent.
pub fn via_ui(client: &str, token: &str, req: &Request) -> Result<Value, (i32, String)> {
    match crate::control::call(client, "ftp", json!({"key": token, "request": req})) {
        Ok(v) => answer(v),
        Err(e) => Err((5, tf("agents.cli.no_app", &[("detail", &e)]))),
    }
}

fn fail(code: i32, msg: &str) -> i32 {
    eprintln!("{msg}");
    code
}

/// `osulzer-connect ftp ...`: the exit code.
pub fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(p) => p,
        Err(e) => {
            let code = fail(e.exit_code(), &e.message());
            eprintln!("{}", t("agents.cli.see_help"));
            return code;
        }
    };
    let Some(req) = parsed.request else {
        println!("{HELP}");
        return 0;
    };
    let token = match token(parsed.key) {
        Ok(t) => t,
        Err(d) => return fail(3, &d.message()),
    };
    let is_cat = matches!(req, Request::ReadText { .. });
    let result = if parsed.ui { via_ui("cli", &token, &req) } else { silent(&token, req).map_err(|e| (e.exit_code(), e.message())) };
    match result {
        Ok(v) => {
            print!("{}", render(&v, parsed.json, is_cat));
            0
        }
        Err((code, msg)) => fail(code, &msg),
    }
}

fn silent(token: &str, req: Request) -> Result<Value, OpError> {
    let key = match key_for(token) {
        Ok(k) => k,
        Err(d) => {
            super::audit::unknown_key(&req, &d.message());
            return Err(d.into());
        }
    };
    let mut runner = runner_for(&key, token)?;
    let res = runner.run(&key, req);
    runner.close_idle(std::time::Duration::ZERO);
    res
}

/// The text printed for a result.
pub fn render(v: &Value, as_json: bool, is_cat: bool) -> String {
    if as_json {
        return format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default());
    }
    if is_cat {
        return v["text"].as_str().unwrap_or_default().to_string();
    }
    let mut out = String::new();
    match v {
        Value::Array(items) => {
            for it in items {
                if it.get("is_dir").is_some() {
                    let kind = if it["is_dir"].as_bool().unwrap_or(false) { "d" } else { "-" };
                    out += &format!("{kind} {:>12}  {}\n", it["size"], it["name"].as_str().unwrap_or_default());
                } else if it.get("target").is_some() {
                    out += &format!("{} -> {} ({} B)\n", it["source"].as_str().unwrap_or_default(), it["target"].as_str().unwrap_or_default(), it["bytes"]);
                } else if it.get("host").is_some() {
                    out += &format!(
                        "{}\t{}\t{}:{}\t{}\n",
                        it["server"].as_str().unwrap_or_default(),
                        it["protocol"].as_str().unwrap_or_default(),
                        it["host"].as_str().unwrap_or_default(),
                        it["port"],
                        it["start_path"].as_str().unwrap_or_default()
                    );
                } else {
                    out += &format!("{it}\n");
                }
            }
        }
        Value::Object(o) if o.get("name").is_some() => out += &format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default()),
        _ => out += "ok\n",
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(words: &str) -> Result<Parsed, OpError> {
        let v: Vec<String> = words.split_whitespace().map(str::to_string).collect();
        parse(&v)
    }
    fn req(words: &str) -> Request {
        p(words).unwrap().request.expect("a request")
    }
    fn cwd() -> PathBuf {
        std::env::current_dir().unwrap()
    }

    #[test]
    fn an_attempt_with_an_unknown_key_is_in_the_log() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = format!("/cli-tried-{nanos}");
        let res = silent("oconn_not-a-real-key", Request::Stat { server: "web".into(), path: path.clone() });
        assert_eq!(res.unwrap_err().exit_code(), 3);
        let log = std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains(&path)).collect();
        assert_eq!(mine.len(), 1, "{mine:?}");
        let f: Vec<&str> = mine[0].split('\t').collect();
        assert_eq!((f[1], f[2], f[3]), ("?", "web", "stat"));
        assert!(!mine[0].contains("not-a-real-key"));
    }

    #[test]
    fn cli_parses_all_commands() {
        assert!(matches!(req("servers"), Request::Servers));
        assert!(matches!(req("ls web /www"), Request::List { server, path } if server == "web" && path == "/www"));
        assert!(matches!(req("ls web"), Request::List { path, .. } if path.is_empty()));
        assert!(matches!(req("stat web /a.txt"), Request::Stat { path, .. } if path == "/a.txt"));
        match req("get web /a.txt") {
            Request::Get { local, overwrite, .. } => assert_eq!((local, overwrite), (cwd(), false)),
            r => panic!("{r:?}"),
        }
        match req("get web /a.txt out.txt --overwrite") {
            Request::Get { local, overwrite, .. } => assert_eq!((local, overwrite), (cwd().join("out.txt"), true)),
            r => panic!("{r:?}"),
        }
        match req("put web a.txt b.txt /up") {
            Request::Put { locals, remote_dir, overwrite, .. } => assert_eq!((locals, remote_dir.as_str(), overwrite), (vec![cwd().join("a.txt"), cwd().join("b.txt")], "/up", false)),
            r => panic!("{r:?}"),
        }
        assert!(matches!(req("mkdir web /x/y"), Request::Mkdir { path, .. } if path == "/x/y"));
        assert!(matches!(req("mv web /a /b --overwrite"), Request::Rename { from, to, overwrite, .. } if (from.as_str(), to.as_str(), overwrite) == ("/a", "/b", true)));
        assert!(matches!(req("rm web /d -r"), Request::Delete { recursive: true, .. }));
        assert!(matches!(req("rm web /f"), Request::Delete { recursive: false, .. }));
        assert!(matches!(req("chmod web 755 /f"), Request::Chmod { mode: 0o755, .. }));
        // more than the rights bits is a usage error, not a request
        assert!(p("chmod web 177777 /f").is_err());
        assert!(matches!(req("cat web /f"), Request::ReadText { path, .. } if path == "/f"));
    }

    #[test]
    fn cli_global_flags_and_usage_errors() {
        let x = p("--key tok --json --ui ls web").unwrap();
        assert_eq!((x.key.as_deref(), x.json, x.ui), (Some("tok"), true, true));
        let y = p("ls web --key=abc").unwrap();
        assert_eq!(y.key.as_deref(), Some("abc"));
        assert!(p("--help").unwrap().request.is_none());
        assert!(p("help").unwrap().request.is_none());
        for bad in ["", "frobnicate", "ls", "put web a.txt", "chmod web zz /f", "get", "--key", "ls web --nope"] {
            assert!(matches!(p(bad), Err(OpError::Usage(_))), "{bad}");
        }
    }

    #[test]
    fn ui_answers_map_to_exit_codes() {
        assert_eq!(answer(json!({"ok": false, "code": 4, "error": "no"})).unwrap_err(), (4, "no".to_string()));
        assert_eq!(answer(json!({"ok": false, "error": "unknown command"})).unwrap_err().0, 1);
        assert_eq!(answer(json!({"ok": true, "result": [1]})).unwrap(), json!([1]));
    }
}

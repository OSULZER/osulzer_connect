//! The FTP tools of the MCP server (`osulzer-connect mcp`): the tools an access key allows, nothing else.
//! Tool descriptions are English on purpose (they are read by agents, not shown to people).

use super::cli::{render, runner_for, via_ui};
use super::grant::{AgentKey, Right};
use super::ops::{OpError, Request, Runner};
use crate::i18n::{t, tf};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Connections unused for this long are closed.
pub const IDLE: Duration = Duration::from_secs(120);

/// Added to the instructions of the MCP server when FTP tools are offered.
pub const INSTRUCTIONS: &str = "File access to FTP/FTPS/SFTP servers saved in OSULZER Connect (list_servers, list_dir, download, upload, ...). You only see servers and tools your access key allows. Local paths must be absolute and inside the folders allowed for this key. Nothing is overwritten unless you pass overwrite: true and the key allows it. Set ui: true to let the running app carry out a call (the person may be asked first)."; // i18n-ok

struct Tool {
    name: &'static str,
    right: Right,
    description: &'static str,
    /// (name, JSON type, description, required)
    params: &'static [(&'static str, &'static str, &'static str, bool)],
    /// takes `overwrite` (only offered with the right)
    overwrite: bool,
}

const SERVER: (&str, &str, &str, bool) = ("server", "string", "Server ID or exact name, as given by list_servers.", true);

// i18n-ok: tool descriptions for agents stay English
const TOOLS: &[Tool] = &[
    Tool { name: "list_servers", right: Right::Read, description: "List the saved servers this key may use (ID, name, protocol, host, allowed start path). No credentials.", params: &[], overwrite: false },
    Tool { name: "list_dir", right: Right::Read, description: "List a folder on a server. Relative paths start at the allowed start path.", params: &[SERVER, ("path", "string", "Folder path on the server (default: the start path).", false)], overwrite: false },
    Tool { name: "stat", right: Right::Read, description: "Details of one file or folder on a server (size, modified time, folder or not).", params: &[SERVER, ("path", "string", "Path on the server.", true)], overwrite: false },
    Tool { name: "download", right: Right::Read, description: "Download one file from a server to a local path (absolute, inside the allowed local folders). An existing local file is not replaced unless overwrite is true.", params: &[SERVER, ("remote_path", "string", "File on the server.", true), ("local_path", "string", "Absolute local file or folder path.", true)], overwrite: true },
    Tool { name: "read_text_file", right: Right::Read, description: "Return the content of a UTF-8 text file on a server, up to 1 MB. Nothing is written locally.", params: &[SERVER, ("path", "string", "File on the server.", true)], overwrite: false },
    Tool { name: "upload", right: Right::Upload, description: "Upload local files or folders (absolute paths inside the allowed local folders) into a folder on a server. Folders are sent with everything in them, missing remote folders are created. Existing remote files are not replaced unless overwrite is true.", params: &[SERVER, ("local_paths", "array", "Absolute local paths of files or folders.", true), ("remote_dir", "string", "Target folder on the server.", true)], overwrite: true },
    Tool { name: "make_dir", right: Right::Upload, description: "Create a folder on a server, with missing parent folders.", params: &[SERVER, ("path", "string", "Folder path on the server.", true)], overwrite: false },
    Tool { name: "rename", right: Right::Rename, description: "Rename or move a file or folder on a server. An existing target is not replaced unless overwrite is true.", params: &[SERVER, ("from", "string", "Current path.", true), ("to", "string", "New path.", true)], overwrite: true },
    Tool { name: "delete", right: Right::Delete, description: "Delete a file on a server, or a folder with everything in it when recursive is true. The allowed start path itself cannot be deleted.", params: &[SERVER, ("path", "string", "Path on the server.", true), ("recursive", "boolean", "Delete a folder with all its content.", false)], overwrite: false },
    Tool { name: "chmod", right: Right::Chmod, description: "Change the permissions of a file or folder on a server.", params: &[SERVER, ("path", "string", "Path on the server.", true), ("mode", "string", "Octal mode such as \"644\" or \"755\".", true)], overwrite: false },
];

/// True for the name of an FTP tool (whatever the key allows).
pub fn is_tool(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn allowed(key: &AgentKey, name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name && key.rights.contains(&t.right))
}

fn tool_json(t: &Tool, key: &AgentKey) -> Value {
    let mut props = serde_json::Map::new();
    let mut required = vec![];
    for (name, ty, desc, req) in t.params {
        let schema = if *ty == "array" { json!({"type":"array","items":{"type":"string"},"description":desc}) } else { json!({"type":ty,"description":desc}) };
        props.insert(name.to_string(), schema);
        if *req {
            required.push(*name);
        }
    }
    if t.overwrite && key.rights.contains(&Right::Overwrite) {
        props.insert("overwrite".into(), json!({"type":"boolean","description":"Replace an existing target. Default false."})); // i18n-ok
    }
    props.insert("ui".into(), json!({"type":"boolean","description":"Let the running OSULZER Connect carry out this call; the person may be asked first. Default false (silent)."})); // i18n-ok
    json!({ "name": t.name, "description": t.description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}

/// The FTP tools a key allows (none without a key).
pub fn tools(key: Option<&AgentKey>) -> Vec<Value> {
    let Some(key) = key else { return vec![] };
    TOOLS.iter().filter(|t| key.rights.contains(&t.right)).map(|t| tool_json(t, key)).collect()
}

fn arg_str(a: &Value, name: &str) -> Result<String, OpError> {
    match &a[name] {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(OpError::Usage(format!("missing argument: {name}"))), // i18n-ok
    }
}

fn request(tool: &str, a: &Value) -> Result<Request, OpError> {
    let server = || arg_str(a, "server");
    let opt = |name: &str| a[name].as_str().map(str::to_string).unwrap_or_default();
    // without the right "overwrite" the request is refused (the parameter is not even offered then)
    let overwrite = a["overwrite"].as_bool().unwrap_or(false);
    Ok(match tool {
        "list_servers" => Request::Servers,
        "list_dir" => Request::List { server: server()?, path: opt("path") },
        "stat" => Request::Stat { server: server()?, path: arg_str(a, "path")? },
        "download" => Request::Get { server: server()?, remote: arg_str(a, "remote_path")?, local: PathBuf::from(arg_str(a, "local_path")?), overwrite },
        "read_text_file" => Request::ReadText { server: server()?, path: arg_str(a, "path")? },
        "upload" => {
            let locals = a["local_paths"].as_array().ok_or_else(|| OpError::Usage("missing argument: local_paths".into()))?.iter().filter_map(|v| v.as_str()).map(PathBuf::from).collect(); // i18n-ok
            Request::Put { server: server()?, locals, remote_dir: arg_str(a, "remote_dir")?, overwrite }
        }
        "make_dir" => Request::Mkdir { server: server()?, path: arg_str(a, "path")? },
        "rename" => Request::Rename { server: server()?, from: arg_str(a, "from")?, to: arg_str(a, "to")?, overwrite },
        "delete" => Request::Delete { server: server()?, path: arg_str(a, "path")?, recursive: a["recursive"].as_bool().unwrap_or(false) },
        "chmod" => {
            let mode = crate::ftp::dialogs::chmod_bits(&arg_str(a, "mode")?).ok_or_else(|| OpError::Usage("mode must be octal, e.g. \"644\"".into()))?; // i18n-ok
            Request::Chmod { server: server()?, path: arg_str(a, "path")?, mode }
        }
        other => return Err(OpError::Usage(format!("unknown tool: {other}"))), // i18n-ok
    })
}

/// The request for a tool call, after the key's rights allowed the tool.
fn prepare(key: &AgentKey, name: &str, args: &Value) -> Result<Request, String> {
    if !allowed(key, name) {
        return Err(tf("agents.mcp.not_available", &[("name", &name)]));
    }
    request(name, args).map_err(|e| e.message())
}

fn shown(v: &Value) -> String {
    render(v, true, false).trim_end().to_string()
}

/// The answer to a call that ends before a runner or the app took it (a tool outside the key's rights,
/// arguments that make no request): logged like any other, with what the call named.
fn refused(key: &AgentKey, name: &str, args: &Value, why: String) -> (String, bool) {
    let arg = |k: &str| args[k].as_str().unwrap_or_default();
    let path = ["path", "remote_path", "remote_dir", "from"].into_iter().map(arg).find(|v| !v.is_empty()).unwrap_or_default();
    super::audit::write(&key.name, arg("server"), name, path, &why);
    (why, true)
}

/// Carries out one tool call on a runner: (text, is_error).
pub fn call_with(runner: &mut Runner, key: &AgentKey, name: &str, args: &Value) -> (String, bool) {
    let req = match prepare(key, name, args) {
        Ok(r) => r,
        Err(m) => return refused(key, name, args, m),
    };
    runner.close_idle(IDLE);
    match runner.run(key, req) {
        Ok(v) => (shown(&v), false),
        Err(e) => (e.message(), true),
    }
}

/// What the runner of this process was built from: changes in the app's data make a new one.
struct State {
    runner: Runner,
    token: String,
    key_id: u64,
    stamp: [Option<SystemTime>; 2],
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn stamp() -> [Option<SystemTime>; 2] {
    let m = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    [m(crate::store::config_dir().join("state.json")), m(super::secrets::path())]
}

/// Closes the connections kept open (end of the MCP process).
pub fn shutdown() {
    STATE.with(|s| {
        if let Some(mut st) = s.borrow_mut().take() {
            st.runner.close_idle(Duration::ZERO);
        }
    });
}

/// One tool call of the MCP server: silent in this process, or through the running app with `ui: true`.
/// Returns (text, is_error); neither contains passwords or the token.
pub fn call(key: &AgentKey, token: &str, name: &str, args: &Value) -> (String, bool) {
    if args["ui"].as_bool() == Some(true) {
        return match prepare(key, name, args) {
            Ok(req) => match via_ui("mcp", token, &req) {
                Ok(v) => (shown(&v), false),
                Err((_, m)) => (m, true),
            },
            Err(m) => refused(key, name, args, m),
        };
    }
    STATE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let now = stamp();
        let stale = slot.as_ref().is_none_or(|s| s.token != token || s.key_id != key.id || s.stamp != now);
        if stale {
            if let Some(mut old) = slot.take() {
                old.runner.close_idle(Duration::ZERO);
            }
            match runner_for(key, token) {
                Ok(runner) => *slot = Some(State { runner, token: token.to_string(), key_id: key.id, stamp: now }),
                Err(e) => return refused(key, name, args, e.message()),
            }
        }
        let st = slot.as_mut().expect("just set");
        call_with(&mut st.runner, key, name, args)
    })
}

/// Message for a call whose key is gone.
pub fn key_gone() -> String {
    t("agents.mcp.key_off").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::grant::Servers;

    fn key(rights: &[Right]) -> AgentKey {
        let mut k = AgentKey::new(1, "t", "oconn_xsecretx");
        k.rights = rights.iter().copied().collect();
        k.servers = Servers::All;
        k
    }
    fn names(v: &[Value]) -> Vec<String> {
        v.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn tools_follow_rights() {
        let ro = tools(Some(&key(&[Right::Read])));
        let n = names(&ro);
        assert!(n.contains(&"list_dir".to_string()) && n.contains(&"download".to_string()));
        assert!(!n.contains(&"upload".to_string()) && !n.contains(&"delete".to_string()));
        // no overwrite parameter without the right
        assert!(ro.iter().all(|t| t["inputSchema"]["properties"].get("overwrite").is_none()));
        let ow = tools(Some(&key(&[Right::Read, Right::Upload, Right::Overwrite])));
        let up = ow.iter().find(|t| t["name"] == "upload").unwrap();
        assert!(up["inputSchema"]["properties"].get("overwrite").is_some());
        let dir = ow.iter().find(|t| t["name"] == "list_dir").unwrap();
        assert!(dir["inputSchema"]["properties"].get("overwrite").is_none());
    }

    #[test]
    fn no_token_no_ftp_tools() {
        assert!(tools(None).is_empty());
        let all = crate::control::tool_list(None);
        let n = names(&all);
        assert!(n.contains(&"list_tabs".to_string()) && n.contains(&"run_command".to_string()));
        assert!(!n.contains(&"list_dir".to_string()));
        let with = names(&crate::control::tool_list(Some(&key(&[Right::Read]))));
        assert!(with.contains(&"list_tabs".to_string()) && with.contains(&"list_dir".to_string()));
    }

    #[test]
    fn every_ftp_tool_has_ui_flag() {
        let all = tools(Some(&key(&Right::ALL)));
        assert_eq!(all.len(), 10);
        for t in &all {
            assert_eq!(t["inputSchema"]["properties"]["ui"]["type"], "boolean", "{}", t["name"]);
        }
    }

    #[test]
    fn mcp_output_never_contains_password() {
        use crate::agent::grant::ServerRef;
        use crate::agent::secrets::Login;
        use crate::session::{Kind, Session};
        // a server that refuses at once (local port 1), with a known password
        let s = Session { name: "web".into(), kind: Kind::Ftp, host: "127.0.0.1".into(), port: 1, user: "bob".into(), ..Default::default() };
        let login = Login { server: ServerRef::of(&s, ""), password: "hunter2-secret".into() };
        let mut runner = Runner::new(vec![s], vec![login], "");
        let k = key(&Right::ALL);
        let mut results = vec![];
        for (name, args) in [
            ("list_servers", json!({})),
            ("list_dir", json!({"server": "web"})),
            ("read_text_file", json!({"server": "web", "path": "/a"})),
            ("delete", json!({"server": "nope", "path": "/a"})),
            ("chmod", json!({"server": "web", "path": "/a", "mode": "9x"})),
            ("bogus", json!({})),
        ] {
            let (text, _) = call_with(&mut runner, &k, name, &args);
            assert!(!text.contains("hunter2") && !text.contains("oconn_xsecretx"), "{name}: {text}");
            results.push(text);
        }
        // the server list really was produced (not an empty stub answer)
        assert!(results[0].contains("web"));
        // a tool outside the key's rights is refused
        let ro = key(&[Right::Read]);
        let (text, err) = call_with(&mut runner, &ro, "delete", &json!({"server": "web", "path": "/a"}));
        assert!(err && !text.contains("hunter2") && !text.is_empty());
    }

    /// A call that never reaches the runner (a tool the key may not use, arguments that make no request)
    /// is in the log all the same: the log is where the person sees what an agent tried.
    #[test]
    fn a_call_refused_before_it_runs_is_in_the_log() {
        let mut runner = Runner::new(vec![], vec![], "");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let mut ro = key(&[Right::Read]);
        ro.name = format!("refused-{nanos}");
        let (_, err) = call_with(&mut runner, &ro, "delete", &json!({"server": "web", "path": "/secret-plans"}));
        assert!(err);
        let (_, err) = call_with(&mut runner, &ro, "read_text_file", &json!({"server": "web"}));
        assert!(err);
        let log = std::fs::read_to_string(crate::agent::audit::path()).unwrap_or_default();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains(&ro.name)).collect();
        assert_eq!(mine.len(), 2, "{mine:?}");
        let fields: Vec<&str> = mine[0].split('\t').collect();
        assert_eq!((fields[2], fields[3], fields[4]), ("web", "delete", "/secret-plans"));
        assert_eq!(fields[5], tf("agents.mcp.not_available", &[("name", &"delete")]));
        assert!(mine[1].split('\t').nth(3) == Some("read_text_file") && !mine[1].ends_with("\tok"));
    }
}

//! Remote control: a local control port of the running app (127.0.0.1 only, with a secret
//! token, off unless the person allows it), a command line client (`osulzer-connect ctl ...`) and an
//! MCP server (`osulzer-connect mcp`) so agents such as Claude Code can operate the app. Everything a
//! client does happens visibly in the window: the tab it works on comes to the front, commands
//! are typed into the terminal, and a banner shows who is in control with a Stop button.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

/// One request from a client, with the way back.
pub struct Request {
    pub client: String,
    pub cmd: String,
    pub args: Value,
    pub reply: Sender<Value>,
}

pub struct Server {
    pub rx: Receiver<Request>,
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so it can end.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let _ = std::fs::remove_file(info_path());
    }
}

pub fn info_path() -> std::path::PathBuf {
    crate::store::config_dir().join("control.json")
}

/// A random token. Without random bytes there is no token (never one of zeros).
fn token() -> Result<String, String> {
    let mut b = [0u8; 24];
    getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
    Ok(crate::vault::hex(&b))
}

/// Start listening; the port and token are written to control.json for the local clients.
pub fn start(ctx: egui::Context) -> Result<Server, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let secret = token()?;
    let info = json!({"port": port, "token": secret, "pid": std::process::id()});
    let p = info_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&p, serde_json::to_string_pretty(&info).unwrap()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    let (tx, rx) = channel::<Request>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            if stop2.load(Ordering::Relaxed) {
                break;
            }
            let Ok(conn) = conn else {
                // out of handles or the like: wait instead of spinning
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let tx = tx.clone();
            let ctx = ctx.clone();
            let secret = secret.clone();
            std::thread::spawn(move || serve(conn, tx, ctx, secret));
        }
    });
    crate::dlog!("control", "remote control listening on 127.0.0.1:{port}");
    Ok(Server { rx, port, stop })
}

/// The longest request line read (typed text and file lists fit many times over).
const MAX_REQUEST: usize = 4 * 1024 * 1024;

/// The next line of a connection, `None` at its end, on an error or when the line is over `max`.
fn read_request(reader: &mut impl BufRead, max: usize) -> Option<String> {
    let mut buf = Vec::new();
    let n = std::io::Read::take(&mut *reader, max as u64 + 1).read_until(b'\n', &mut buf).ok()?;
    if n == 0 || (buf.len() > max && !buf.ends_with(b"\n")) {
        return None;
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    String::from_utf8(buf).ok()
}

/// The words after the command: leading `key=value` pairs, then the free text.
fn split_args(args: &[String]) -> (serde_json::Map<String, Value>, Vec<String>) {
    let mut map = serde_json::Map::new();
    let mut rest: Vec<String> = Vec::new();
    // a pair is an option of this program only before the free text and with a lower-case name:
    // "A=1 make" and "--jobs=4" are the command's own
    let is_key = |k: &str| !k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    for a in args {
        match a.split_once('=') {
            Some((k, v)) if rest.is_empty() && is_key(k) => {
                map.insert(k.to_string(), Value::String(v.to_string()));
            }
            _ => rest.push(a.clone()),
        }
    }
    (map, rest)
}

fn serve(conn: TcpStream, tx: Sender<Request>, ctx: egui::Context, secret: String) {
    let mut writer = match conn.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut reader = BufReader::new(conn);
    // a line longer than the limit ends the connection: nothing is kept for a sender without the token
    while let Some(line) = read_request(&mut reader, MAX_REQUEST) {
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(v) if v["token"].as_str() == Some(secret.as_str()) => {
                let (rtx, rrx) = channel();
                let cmd = v["cmd"].as_str().unwrap_or("").to_string();
                let req = Request {
                    client: v["client"].as_str().unwrap_or("client").to_string(),
                    cmd: cmd.clone(),
                    args: v.get("args").cloned().unwrap_or(json!({})),
                    reply: rtx,
                };
                if tx.send(req).is_err() {
                    json!({"ok": false, "error": "the app is closing"})
                } else {
                    ctx.request_repaint();
                    let answer = match reply_timeout(&cmd) {
                        Some(limit) => rrx.recv_timeout(limit).map_err(|_| "no answer from the app (timeout)"),
                        // dropped by the app (closing): the wait ends with the closing error
                        None => rrx.recv().map_err(|_| "the app is closing"),
                    };
                    answer.unwrap_or_else(|e| json!({"ok": false, "error": e}))
                }
            }
            Ok(_) => json!({"ok": false, "error": "wrong token"}),
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
        };
        if writeln!(writer, "{answer}").is_err() {
            break;
        }
    }
}

/// How long the port waits for the app's answer. FTP requests of agents wait until the transfer is done.
pub fn reply_timeout(cmd: &str) -> Option<Duration> {
    if cmd == "ftp" { None } else { Some(Duration::from_secs(900)) }
}

// ----------------------------------------------------------------------------- clients

/// Send one command to the running app and wait for its answer.
pub fn call(client: &str, cmd: &str, args: Value) -> Result<Value, String> {
    let text = std::fs::read_to_string(info_path()).map_err(|_| "OSULZER Connect is not running with remote control on. Start the app and set Settings > Remote control to \"Ask\" or \"Allow\".".to_string())?;
    let info: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let port = info["port"].as_u64().ok_or("damaged control.json")? as u16;
    let token = info["token"].as_str().ok_or("damaged control.json")?;
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|_| "OSULZER Connect does not answer (is it still running with remote control on?)".to_string())?;
    let req = json!({"token": token, "client": client, "cmd": cmd, "args": args});
    writeln!(s, "{req}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("bad answer: {e}"))
}

pub const HELP: &str = "osulzer-connect ctl <command> [key=value ...]

Commands (the app must be running with Settings > Remote control on):
  status                         app state and remote control mode
  tabs                           open tabs (id, title, kind, target)
  sessions                       saved sessions
  open session=<name>            start a saved session
  open ssh=user@host[:port]      start an SSH session
  open local=1                   open a local terminal
  focus tab=<id|active>          bring a tab to the front
  run tab=<id|active> command=\"df -h\" [timeout=60]
                                 type a command, wait for its output, print it
  type tab=<id|active> text=\"...\" [enter=1]
                                 type text into the terminal
  read tab=<id|active> [lines=80]  the last lines of the terminal
  stats tab=<id|active>          server figures of an SSH tab (remote monitoring)
  say text=\"...\"                 show a message to the person in the app
  close tab=<id>                 close a tab

Examples:
  osulzer-connect ctl open session=web01
  osulzer-connect ctl run tab=active command=\"systemctl --failed\"";

/// `osulzer-connect ctl ...`
pub fn cli(args: &[String]) -> i32 {
    if args.is_empty() || args[0] == "help" || args[0] == "--help" {
        println!("{HELP}");
        return 0;
    }
    let cmd = args[0].clone();
    let (mut map, rest) = split_args(&args[1..]);
    if !rest.is_empty() {
        let key = if cmd == "type" || cmd == "say" { "text" } else { "command" };
        map.entry(key.to_string()).or_insert(Value::String(rest.join(" ")));
    }
    match call("cli", &cmd, Value::Object(map)) {
        Ok(v) => {
            if v["ok"].as_bool() == Some(false) {
                eprintln!("error: {}", v["error"].as_str().unwrap_or("failed"));
                return 1;
            }
            match v.get("output").and_then(|o| o.as_str()) {
                Some(out) => println!("{out}"),
                None => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

/// The terminal tools, plus the FTP tools the access key allows (none without a key).
pub fn tool_list(key: Option<&crate::agent::grant::AgentKey>) -> Vec<Value> {
    let mut all = tools().as_array().cloned().unwrap_or_default();
    all.extend(crate::agent::mcp::tools(key));
    all
}

fn tools() -> Value {
    let tab = json!({"type": "string", "description": "Tab id from list_tabs, or \"active\" (default)"});
    json!([
        {"name": "list_tabs", "description": "List the open tabs of OSULZER Connect (terminals, file browsers, editors) with id, title and connection.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "list_sessions", "description": "List the saved sessions (SSH, SFTP, FTP, RDP, ...) by name.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "open_session", "description": "Open a saved session by name, an SSH connection (user@host[:port]) or a local terminal, in a new visible tab. Returns the new tab's id.", "inputSchema": {"type": "object", "properties": {"session": {"type": "string"}, "ssh": {"type": "string"}, "local": {"type": "boolean"}}}},
        {"name": "run_command", "description": "Type a shell command into a terminal tab (the person sees it), press Enter, wait until the output settles and return the new output. Depending on the person's setting, they may have to approve it first.", "inputSchema": {"type": "object", "properties": {"tab": tab, "command": {"type": "string"}, "timeout": {"type": "number", "description": "Seconds to wait at most (default 60)"}}, "required": ["command"]}},
        {"name": "type_text", "description": "Type text into a terminal tab, for answering prompts or full-screen programs. Set enter to press Enter afterwards.", "inputSchema": {"type": "object", "properties": {"tab": tab, "text": {"type": "string"}, "enter": {"type": "boolean"}}, "required": ["text"]}},
        {"name": "read_terminal", "description": "Read the last lines of a terminal tab.", "inputSchema": {"type": "object", "properties": {"tab": tab, "lines": {"type": "number"}}}},
        {"name": "server_stats", "description": "CPU, RAM, disks, load and warnings of the server of an SSH tab (from OSULZER Connect's remote monitoring).", "inputSchema": {"type": "object", "properties": {"tab": tab}}},
        {"name": "focus_tab", "description": "Bring a tab to the front.", "inputSchema": {"type": "object", "properties": {"tab": tab}, "required": ["tab"]}},
        {"name": "say", "description": "Show a short message to the person in OSULZER Connect's remote control banner, to explain what you are doing.", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
        {"name": "close_tab", "description": "Close a tab.", "inputSchema": {"type": "object", "properties": {"tab": tab}, "required": ["tab"]}}
    ])
}

fn tool_cmd(name: &str) -> &str {
    match name {
        "list_tabs" => "tabs",
        "list_sessions" => "sessions",
        "open_session" => "open",
        "run_command" => "run",
        "type_text" => "type",
        "read_terminal" => "read",
        "server_stats" => "stats",
        "focus_tab" => "focus",
        "close_tab" => "close",
        other => other,
    }
}

/// `osulzer-connect mcp`: an MCP server on stdin/stdout that forwards to the running app.
pub fn mcp() -> i32 {
    // FTP tools only with a valid access key in OSULZER_CONNECT_KEY; looked up again at every call, so a
    // key switched off in the app ends access at once.
    let token = crate::agent::cli::token(None).ok();
    let current_key = || token.as_deref().and_then(|t| crate::agent::cli::key_for(t).ok());
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let result: Option<Value> = match method {
            "initialize" => {
                let version = msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18").to_string();
                Some(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "osulzer-connect", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": instructions(current_key().is_some())
                }))
            }
            "ping" => Some(json!({})),
            "tools/list" => Some(json!({"tools": tool_list(current_key().as_ref())})),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
                let (text, is_error) = if crate::agent::mcp::is_tool(name) {
                    match (current_key(), token.as_deref()) {
                        (Some(k), Some(t)) => crate::agent::mcp::call(&k, t, name, &args),
                        _ => (crate::agent::mcp::key_gone(), true),
                    }
                } else {
                    match call("mcp", tool_cmd(name), args) {
                        Ok(v) if v["ok"].as_bool() == Some(false) => (v["error"].as_str().unwrap_or("failed").to_string(), true),
                        Ok(v) => (v.get("output").and_then(|o| o.as_str()).map(|s| s.to_string()).unwrap_or_else(|| serde_json::to_string_pretty(&v).unwrap_or_default()), false),
                        Err(e) => (e, true),
                    }
                };
                Some(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
            }
            _ => None,
        };
        let Some(id) = id else { continue }; // notifications get no answer
        let reply = match result {
            Some(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            None => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("unknown method {method}")}}),
        };
        if writeln!(out, "{reply}").is_err() || out.flush().is_err() {
            break;
        }
    }
    crate::agent::mcp::shutdown();
    0
}

/// What the MCP server tells clients about itself.
fn instructions(with_ftp: bool) -> String {
    let base = "Operates the OSULZER Connect terminal app the person is watching. Everything you do is visible to them; use `say` to explain your steps.";
    if with_ftp { format!("{base} {}", crate::agent::mcp::INSTRUCTIONS) } else { base.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_line_has_a_limit() {
        let mut r = std::io::Cursor::new(b"one\n\nthree".to_vec());
        assert_eq!(read_request(&mut r, 16).as_deref(), Some("one"));
        assert_eq!(read_request(&mut r, 16).as_deref(), Some(""));
        assert_eq!(read_request(&mut r, 16).as_deref(), Some("three"));
        assert_eq!(read_request(&mut r, 16), None);
        // too long: the connection ends there, the rest is not read
        let mut r = std::io::Cursor::new([vec![b'x'; 100], b"\nnext\n".to_vec()].concat());
        assert_eq!(read_request(&mut r, 16), None);
        assert!(r.position() <= 32);
    }

    #[test]
    fn free_text_keeps_its_own_equal_signs() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (map, rest) = split_args(&v(&["tab=3", "timeout=5", "ls", "-la"]));
        assert_eq!((map["tab"].as_str(), map["timeout"].as_str(), rest), (Some("3"), Some("5"), v(&["ls", "-la"])));
        // a variable set for the command, and an option of it: both belong to the command
        let (map, rest) = split_args(&v(&["A=1", "make", "--jobs=4"]));
        assert!(map.is_empty());
        assert_eq!(rest, v(&["A=1", "make", "--jobs=4"]));
        let (map, rest) = split_args(&v(&["tab=2", "grep", "x=1", "f"]));
        assert_eq!((map.len(), rest), (1, v(&["grep", "x=1", "f"])));
    }

    #[test]
    fn ftp_requests_have_no_reply_timeout() {
        assert_eq!(reply_timeout("ftp"), None);
        assert_eq!(reply_timeout("run"), Some(Duration::from_secs(900)));
        assert_eq!(reply_timeout("status"), Some(Duration::from_secs(900)));
    }
}

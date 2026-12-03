//! The app's side of remote control: requests from `osulzer-connect ctl` / `osulzer-connect mcp` are carried
//! out on the screen the person is watching, after their OK when the mode is "ask".

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui::{Color32, RichText};
use serde_json::{Value, json};

use crate::agent::grant::AgentKey;
use crate::agent::ops::{OpError, Request as AgentRequest};
use crate::agent::uimode;
use crate::app::{Action, App, TabKind};
use crate::control::Request;
use crate::session::{Kind, Session};
use crate::i18n::{Lang, t, tf, tf_in};
use crate::theme;

/// A command typed by a client, waiting for its output to settle.
pub struct Wait {
    tab_id: u64,
    command: String,
    before: Vec<String>,
    started: Instant,
    last_change: Instant,
    last_text: String,
    timeout: Duration,
    reply: std::sync::mpsc::Sender<Value>,
}

#[derive(Default)]
pub struct Remote {
    pub server: Option<crate::control::Server>,
    pub approvals: VecDeque<Request>,
    pub waits: Vec<Wait>,
    /// When, who and what was last done.
    pub last: Option<(Instant, String, String)>,
    /// A message from the client for the person ("say").
    pub message: Option<(String, String)>,
    pub error: String,
    /// FTP requests of access keys being checked in the background (visible mode).
    pub checking: Vec<Checking>,
    /// FTP requests of access keys under way (visible mode).
    pub agent: Vec<AgentWork>,
    /// A made-up banner for screenshots (no control port).
    pub demo: bool,
}

/// An FTP request of an access key while its paths are checked (off the window's thread).
pub struct Checking {
    rx: std::sync::mpsc::Receiver<Result<uimode::Prepared, uimode::Refused>>,
    r: Request,
    approved: bool,
}

/// An FTP request of an access key under way: answered when its work is done.
pub struct AgentWork {
    key: AgentKey,
    req: AgentRequest,
    /// The server as the log names it.
    server: String,
    tab_id: Option<u64>,
    /// The folder the tab shows afterwards (checked path).
    show: Option<String>,
    kind: WorkKind,
    reply: std::sync::mpsc::Sender<Value>,
}

enum WorkKind {
    /// Carried out by a runner in a background thread (it writes the log line itself); `stop` ends it at its next step.
    Runner { rx: std::sync::mpsc::Receiver<Result<Value, OpError>>, stop: Arc<AtomicBool> },
    /// Files in the agent tab's queue, as one job; `result` once it is over.
    Job { job: u64, wait: uimode::JobWait, download: bool, result: Option<Result<Value, OpError>> },
}

/// The answer to an agent request: `{"ok":true,"result":..}` or `{"ok":false,"code":N,"error":..}`.
fn agent_answer(res: &Result<Value, OpError>) -> Value {
    match res {
        Ok(v) => uimode::ok(v.clone()),
        Err(e) => uimode::fail(e),
    }
}

/// One line in agents.log (and "last used" on the key) for a request the runner did not carry out itself.
fn agent_audit(key: &AgentKey, server: &str, req: &AgentRequest, res: &Result<Value, OpError>) {
    audit_line(&key.name, key.id, server, req, res);
}

fn audit_line(key_name: &str, key_id: u64, server: &str, req: &AgentRequest, res: &Result<Value, OpError>) {
    let result = match res {
        Ok(_) => "ok".to_string(),
        Err(e) => e.message(),
    };
    crate::agent::audit::write(key_name, server, req.action(), &req.path_for_log(), &result);
    crate::agent::grant::touch(key_id);
}

/// Ends an FTP request that waited for the person's OK (refused, Stop, remote control off): log line and answer.
fn answer_waiting(r: &Request, res: Result<Value, OpError>) {
    let a = &r.args["audit"];
    if let (Some(name), Some(id), Ok(req)) = (a["key"].as_str(), a["key_id"].as_u64(), serde_json::from_value::<AgentRequest>(r.args["request"].clone())) {
        audit_line(name, id, a["server"].as_str().unwrap_or_default(), &req, &res);
    }
    let _ = r.reply.send(agent_answer(&res));
}

/// Ends an FTP request that was still being checked (Stop, or its check died): log line when its key is
/// known, and the answer.
fn end_unchecked(r: &Request, res: Result<Value, OpError>) {
    if let Ok((key, _, req)) = uimode::accept(&crate::agent::grant::Agents::load(), &r.args) {
        agent_audit(&key, req.server().unwrap_or_default(), &req, &res);
    }
    let _ = r.reply.send(agent_answer(&res));
}

/// Ends agent work (Stop, remote control off): a runner is told to stop (it logs "stopped" itself, or what it
/// finished before), the caller gets "stopped". Gives back the queue job to cancel, with its tab.
fn end_work(w: AgentWork) -> Option<(u64, u64)> {
    let stopped = || Err(OpError::Stopped(uimode::STOPPED.into()));
    let job = match &w.kind {
        WorkKind::Runner { stop, .. } => {
            stop.store(true, Ordering::SeqCst);
            None
        }
        WorkKind::Job { job, .. } => {
            agent_audit(&w.key, &w.server, &w.req, &stopped());
            w.tab_id.map(|t| (*job, t))
        }
    };
    let _ = w.reply.send(agent_answer(&stopped()));
    job
}

/// The lock screen came on: FTP requests waiting for the person's OK are answered "app locked" (code 5) and logged;
/// other requests wait on.
fn answer_locked(approvals: &mut VecDeque<Request>) {
    let (ftp, rest): (VecDeque<Request>, VecDeque<Request>) = std::mem::take(approvals).into_iter().partition(|r| r.cmd == "ftp");
    *approvals = rest;
    for r in ftp {
        answer_waiting(&r, Err(OpError::Unavailable(uimode::LOCKED.into())));
    }
}

fn err(text: impl Into<String>) -> Value {
    json!({"ok": false, "error": text.into()})
}

impl App {
    fn needs_approval(cmd: &str) -> bool {
        matches!(cmd, "run" | "type" | "open" | "close")
    }

    /// Start or stop the control port to match the setting, take new requests, finish waits.
    pub fn remote_poll(&mut self, ctx: &egui::Context) {
        let mode = self.remote_override.clone().unwrap_or_else(|| self.store.settings.remote_mode.clone());
        if mode == "off" || (self.screenshot.is_some() && self.remote_override.is_none()) {
            if self.remote.server.is_some() {
                self.remote.server = None;
                // agent requests under way, being checked or waiting end as with Stop
                self.agent_stop();
                for r in self.remote.approvals.drain(..) {
                    let _ = r.reply.send(err("remote control was switched off"));
                }
                self.log(crate::i18n::t("log.remote_off").into());
            }
        } else if self.remote.server.is_none() {
            match crate::control::start(ctx.clone()) {
                Ok(s) => {
                    self.log(crate::i18n::tf("log.remote_on", &[("port", &s.port)]));
                    self.remote.server = Some(s);
                    self.remote.error.clear();
                }
                Err(e) => self.remote.error = e,
            }
        }
        let mut incoming = Vec::new();
        if let Some(s) = &self.remote.server {
            while let Ok(r) = s.rx.try_recv() {
                incoming.push(r);
            }
        }
        for r in incoming {
            if r.cmd == "ftp" {
                // the arguments hold the access key: never logged
                crate::dlog!("control", "{} -> ftp", r.client);
                self.agent_check(r, false);
                continue;
            }
            crate::dlog!("control", "{} -> {} {}", r.client, r.cmd, r.args);
            if mode == "ask" && Self::needs_approval(&r.cmd) {
                self.remote.approvals.push_back(r);
            } else {
                self.remote_execute(ctx, r);
            }
        }
        if self.lock_screen && self.remote.approvals.iter().any(|r| r.cmd == "ftp") {
            answer_locked(&mut self.remote.approvals);
        }
        self.remote_waits();
        self.agent_poll(&mode);
        if !self.remote.waits.is_empty() || !self.remote.approvals.is_empty() || !self.remote.agent.is_empty() || !self.remote.checking.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn resolve_tab(&self, args: &Value) -> Option<usize> {
        match &args["tab"] {
            Value::Null => Some(self.active),
            Value::String(s) if s == "active" || s.is_empty() => Some(self.active),
            Value::String(s) => s.parse::<u64>().ok().and_then(|id| self.tabs.iter().position(|t| t.id == id)),
            Value::Number(n) => n.as_u64().and_then(|id| self.tabs.iter().position(|t| t.id == id)),
            _ => None,
        }
    }

    /// `what` is (English, the person's language); the log panel and the banner show the person's language.
    fn remote_did(&mut self, client: &str, what: (String, String)) {
        self.log(crate::i18n::tf("log.remote_did", &[("client", &client), ("what", &what.1)]));
        self.remote.last = Some((Instant::now(), client.to_string(), what.1));
    }

    /// What a request does: (English for the log, the person's language for the banner).
    fn describe(&self, r: &Request) -> (String, String) {
        (self.describe_in(Lang::En, r), self.describe_in(crate::i18n::lang(), r))
    }

    fn describe_in(&self, l: Lang, r: &Request) -> String {
        if r.cmd == "ftp" {
            return serde_json::from_value::<AgentRequest>(r.args["request"].clone()).map(|q| uimode::describe(l, &q)).unwrap_or_default();
        }
        let tab = self.resolve_tab(&r.args).map(|i| self.tabs[i].label()).unwrap_or_else(|| "?".into());
        match r.cmd.as_str() {
            "run" => tf_in(l, "remote.do.run", &[("command", &r.args["command"].as_str().unwrap_or("")), ("tab", &tab)]),
            "type" => tf_in(l, "remote.do.type", &[("text", &crate::debuglog::visible(r.args["text"].as_str().unwrap_or(""), 120)), ("tab", &tab)]),
            "open" => match r.args["session"].as_str().or(r.args["ssh"].as_str()) {
                Some(target) => tf_in(l, "remote.do.open", &[("target", &target)]),
                None => crate::i18n::t_in(l, "remote.do.open_local").to_string(),
            },
            "close" => tf_in(l, "remote.do.close", &[("tab", &tab)]),
            other => other.to_string(),
        }
    }

    fn remote_execute(&mut self, ctx: &egui::Context, r: Request) {
        if r.cmd == "ftp" {
            // approved: checked again with the key as it is now, then carried out
            self.agent_check(r, true);
            return;
        }
        let a = &r.args;
        if self.lock_screen && r.cmd != "status" {
            let _ = r.reply.send(err("OSULZER Connect is locked: the person has to unlock it (master password) first."));
            return;
        }
        let answer: Option<Value> = match r.cmd.as_str() {
            "status" => Some(json!({"ok": true, "app": "OSULZER Connect", "version": env!("CARGO_PKG_VERSION"), "mode": self.remote_override.clone().unwrap_or_else(|| self.store.settings.remote_mode.clone()), "locked": self.lock_screen, "tabs": self.tabs.len() - 1, "active_tab": self.tabs[self.active].id})),
            "tabs" => {
                let list: Vec<Value> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, t)| {
                        let kind = match &t.kind {
                            TabKind::Term(_) => "terminal",
                            TabKind::Files(_) => "files",
                            TabKind::Editor(_) => "editor",
                            TabKind::Rdp(_) => "rdp",
                            TabKind::Home => "home",
                        };
                        let exited = matches!(&t.kind, TabKind::Term(term) if term.exited.is_some());
                        json!({"id": t.id, "title": t.label(), "kind": kind, "active": i == self.active, "session": t.session.as_ref().map(|s| format!("{} {}", s.kind.label(), s.target())), "ended": exited})
                    })
                    .collect();
                Some(json!({"ok": true, "tabs": list}))
            }
            "sessions" => {
                let list: Vec<Value> = self.store.sessions.iter().map(|s| json!({"name": s.display_name(), "kind": s.kind.label(), "host": s.host, "user": s.user, "port": s.port, "folder": s.folder})).collect();
                Some(json!({"ok": true, "sessions": list}))
            }
            "open" => {
                let before = self.tabs.len();
                let what = self.describe(&r);
                if let Some(name) = a["session"].as_str() {
                    match self.store.sessions.iter().find(|s| s.display_name().eq_ignore_ascii_case(name)).cloned() {
                        Some(s) => {
                            let s = self.apply_credential(s);
                            self.open_session(ctx, s);
                        }
                        None => return { let _ = r.reply.send(err(format!("no saved session named \"{name}\""))); },
                    }
                } else if let Some(t) = a["ssh"].as_str() {
                    let (user, host, port) = crate::session::quick_target(t);
                    self.open_session(ctx, Session { kind: Kind::Ssh, host, user, port, ..Default::default() });
                } else {
                    self.open_local(ctx);
                }
                if self.tabs.len() > before {
                    let t = &self.tabs[self.active];
                    let v = json!({"ok": true, "tab": t.id, "title": t.label(), "output": format!("opened tab {} ({})", t.id, t.label())});
                    self.remote_did(&r.client, what);
                    Some(v)
                } else {
                    Some(err(self.win.error.clone().unwrap_or_else(|| "could not open it".into())))
                }
            }
            "focus" => match self.resolve_tab(a) {
                Some(i) => {
                    self.active = i;
                    let label = self.tabs[i].label();
                    let what = (tf_in(Lang::En, "remote.do.show", &[("tab", &label)]), tf("remote.do.show", &[("tab", &label)]));
                    self.remote_did(&r.client, what);
                    Some(json!({"ok": true}))
                }
                None => Some(err("no such tab")),
            },
            "close" => match self.resolve_tab(a) {
                Some(i) if i > 0 => {
                    let what = self.describe(&r);
                    self.actions.push(Action::Close(self.tabs[i].id));
                    self.remote_did(&r.client, what);
                    Some(json!({"ok": true}))
                }
                _ => Some(err("no such tab")),
            },
            "read" => match self.resolve_tab(a) {
                Some(i) => match &self.tabs[i].kind {
                    TabKind::Term(t) => {
                        let n = a["lines"].as_u64().or_else(|| a["lines"].as_str().and_then(|s| s.parse().ok())).unwrap_or(80) as usize;
                        Some(json!({"ok": true, "output": t.tail_text(n).join("\n").trim_end().to_string()}))
                    }
                    _ => Some(err("that tab is not a terminal")),
                },
                None => Some(err("no such tab")),
            },
            "stats" => match self.resolve_tab(a) {
                Some(i) => match self.tabs[i].monitor.as_ref().and_then(|m| m.stats()) {
                    Some(s) => Some(json!({
                        "ok": true, "host": s.host, "os": s.os, "cpu_percent": s.cpu, "ram_used_gb": s.ram_used_gb, "ram_total_gb": s.ram_total_gb,
                        "load": s.load, "cpus": s.cpus, "uptime": s.uptime, "users": s.users, "processes": s.procs_total, "connections": s.conns,
                        "disks": s.disks.iter().map(|(m, p, u, t)| json!({"mount": m, "percent": p, "used_gb": u, "size_gb": t})).collect::<Vec<_>>(),
                        "warnings": crate::monitor::warnings(&s).into_iter().map(|(_, w)| w).collect::<Vec<_>>()
                    })),
                    None => Some(err("no server figures for this tab (not an SSH tab, monitoring off, or not logged in yet)")),
                },
                None => Some(err("no such tab")),
            },
            "say" => {
                let text = a["text"].as_str().unwrap_or("").to_string();
                self.remote.message = Some((r.client.clone(), text.clone()));
                self.remote.last = Some((Instant::now(), r.client.clone(), tf("remote.says", &[("text", &text)])));
                Some(json!({"ok": true}))
            }
            "type" | "run" => match self.resolve_tab(a) {
                Some(i) if matches!(self.tabs[i].kind, TabKind::Term(_)) => {
                    // Show the tab the client works in.
                    self.active = i;
                    let what = self.describe(&r);
                    if r.cmd == "type" {
                        let mut text = a["text"].as_str().unwrap_or("").replace('\n', "\r");
                        if a["enter"].as_bool().unwrap_or(false) || a["enter"].as_str() == Some("1") {
                            text.push('\r');
                        }
                        self.send_typed(i, text.as_bytes());
                        self.remote_did(&r.client, what);
                        Some(json!({"ok": true}))
                    } else {
                        let command = a["command"].as_str().unwrap_or("").trim().to_string();
                        if command.is_empty() {
                            Some(err("no command"))
                        } else {
                            let before = match &self.tabs[i].kind {
                                TabKind::Term(t) => t.all_text(),
                                _ => Vec::new(),
                            };
                            let secs = a["timeout"].as_f64().or_else(|| a["timeout"].as_str().and_then(|s| s.parse().ok())).unwrap_or(60.0).clamp(1.0, 900.0);
                            self.send_typed(i, format!("{}\r", command.replace('\n', "\r")).as_bytes());
                            self.remote_did(&r.client, what);
                            let now = Instant::now();
                            self.remote.waits.push(Wait { tab_id: self.tabs[i].id, command, last_text: before.join("\n"), before, started: now, last_change: now, timeout: Duration::from_secs_f64(secs), reply: r.reply.clone() });
                            None
                        }
                    }
                }
                Some(_) => Some(err("that tab is not a terminal")),
                None => Some(err("no such tab")),
            },
            other => Some(err(format!("unknown command \"{other}\" (see `osulzer-connect ctl help`)"))),
        };
        if let Some(v) = answer {
            let _ = r.reply.send(v);
        }
    }

    /// Answer `run` requests once the terminal has been quiet for 1.5 s (or the time is up).
    fn remote_waits(&mut self) {
        let mut done = Vec::new();
        for (n, w) in self.remote.waits.iter_mut().enumerate() {
            let Some(t) = self.tabs.iter().find(|t| t.id == w.tab_id) else {
                done.push((n, err("the tab was closed")));
                continue;
            };
            let TabKind::Term(term) = &t.kind else { continue };
            let lines = term.all_text();
            let joined = lines.join("\n");
            let now = Instant::now();
            if joined != w.last_text {
                w.last_text = joined;
                w.last_change = now;
            }
            let quiet = now.duration_since(w.last_change) > Duration::from_millis(1500) && now.duration_since(w.started) > Duration::from_millis(800);
            let timed_out = now.duration_since(w.started) > w.timeout;
            if quiet || timed_out || term.exited.is_some() {
                let out = crate::term::lines_after(&w.before, &lines).join("\n").trim().to_string();
                done.push((n, json!({"ok": true, "command": w.command, "timed_out": timed_out && !quiet, "output": out})));
            }
        }
        for (n, v) in done.into_iter().rev() {
            let w = self.remote.waits.remove(n);
            let _ = w.reply.send(v);
        }
    }

    /// The banner that shows the person who is in control, what was done, and lets them stop it.
    pub fn remote_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let recent = self.remote.last.as_ref().map(|(t, _, _)| t.elapsed() < Duration::from_secs(120)).unwrap_or(false);
        let busy = !self.remote.waits.is_empty() || !self.remote.agent.is_empty() || !self.remote.checking.is_empty();
        if !(recent || !self.remote.approvals.is_empty() || busy) || (self.remote.server.is_none() && !self.remote.demo) {
            return;
        }
        let p = theme::pal();
        let c = Color32::from_rgb(150, 110, 255);
        let mut stop = false;
        let mut decide: Option<u8> = None;
        egui::Panel::top("remote_banner")
            // opaque: a see-through fill shows the dark window background in the light theme
            .frame(egui::Frame::new().fill(p.panel.lerp_to_gamma(c, if theme::is_dark() { 0.22 } else { 0.12 })).inner_margin(egui::Margin::symmetric(12, 6)).stroke(egui::Stroke::new(1.0, c.gamma_multiply(0.6))))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let who = self.remote.last.as_ref().map(|(_, w, _)| w.clone()).or_else(|| self.remote.approvals.front().map(|r| r.client.clone())).unwrap_or_default();
                    ui.label(RichText::new(format!("📡 {}", tf("remote.banner", &[("who", &who)]))).strong().color(c));
                    if let Some((_, _, what)) = &self.remote.last {
                        ui.label(RichText::new(what).color(p.text));
                    }
                    if busy {
                        ui.spinner();
                        ui.label(RichText::new(t("remote.waiting")).small().color(p.weak));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(format!("⏹ {}", t("remote.stop"))).on_hover_text(t("remote.stop_tip")).clicked() {
                            stop = true;
                        }
                    });
                });
                if let Some((who, msg)) = &self.remote.message {
                    ui.label(RichText::new(format!("💬 {who}: {msg}")).color(p.text));
                }
                if let Some(r) = self.remote.approvals.front() {
                    let what = self.describe_in(crate::i18n::lang(), r);
                    egui::Frame::new().fill(p.warn.gamma_multiply(0.15)).stroke(egui::Stroke::new(1.0, p.warn)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("✋ {}", tf("remote.wants", &[("client", &r.client), ("what", &what)]))).strong().color(p.warn));
                            if theme::primary(ui, t("remote.allow")).clicked() {
                                decide = Some(1);
                            }
                            if ui.button(t("remote.allow_all")).on_hover_text(t("remote.allow_all_tip")).clicked() {
                                decide = Some(2);
                            }
                            if ui.button(t("remote.deny")).clicked() {
                                decide = Some(0);
                            }
                        });
                    });
                }
            });
        if let Some(d) = decide {
            if let Some(r) = self.remote.approvals.pop_front() {
                if d == 0 && r.cmd == "ftp" {
                    answer_waiting(&r, Err(OpError::Stopped(uimode::REFUSED.into())));
                    self.remote.last = Some((Instant::now(), r.client.clone(), t("remote.denied").into()));
                } else if d == 0 {
                    let _ = r.reply.send(err("the person denied it"));
                    self.remote.last = Some((Instant::now(), r.client.clone(), t("remote.denied").into()
));
                } else {
                    if d == 2 {
                        self.store.settings.remote_mode = "allow".into();
                        self.dirty = true;
                    }
                    self.remote_execute(ctx, r);
                }
            }
        }
        if stop {
            self.agent_stop();
            self.store.settings.remote_mode = "off".into();
            self.dirty = true;
            // commands still waiting for their output get an answer, not a broken connection
            for w in self.remote.waits.drain(..) {
                let _ = w.reply.send(err("stopped at the computer: remote control was switched off"));
            }
            self.remote_override = None;
        }
    }

    /// Checks an FTP request of an access key in a background thread (key, rights, server, every path, password):
    /// the window never waits for a local path. `approved` = the person already said yes; it is checked again anyway,
    /// with the key as it is now.
    fn agent_check(&mut self, r: Request, approved: bool) {
        // the lock screen first: nothing else runs (no logins, no paths); logged when the key is known
        let locked = if self.lock_screen { uimode::refuse_locked_request(true, &crate::agent::grant::Agents::load(), &r.args) } else { None };
        if let Some((answer, known)) = locked {
            if let Some((key, req)) = known {
                agent_audit(&key, req.server().unwrap_or_default(), &req, &Err(OpError::Unavailable(uimode::LOCKED.into())));
            }
            let _ = r.reply.send(answer);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let args = r.args.clone();
        let sessions = self.store.sessions.clone();
        let default_login = self.store.settings.default_login.clone();
        let ctx = self.ftp.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(uimode::prepare_request(&crate::agent::grant::Agents::load(), &args, &sessions, &default_login));
            ctx.request_repaint();
        });
        self.remote.checking.push(Checking { rx, r, approved });
    }

    /// A checked request: refused (lock screen, refusal), put before the person ("ask"), or carried out.
    fn agent_checked(&mut self, res: Result<uimode::Prepared, uimode::Refused>, mut r: Request, approved: bool, mode: &str) {
        let p = match res {
            Ok(p) => p,
            Err(no) => {
                let res = Err(no.error);
                if let (Some(key), Some(req)) = (&no.key, &no.req) {
                    agent_audit(key, &no.server, req, &res);
                }
                let _ = r.reply.send(agent_answer(&res));
                return;
            }
        };
        if let Some(v) = uimode::refuse_locked(self.lock_screen) {
            agent_audit(&p.key, &p.server, &p.req, &Err(OpError::Unavailable(uimode::LOCKED.into())));
            let _ = r.reply.send(v);
            return;
        }
        // the banner names the key, not the program that sent it
        r.client = tf("agents.ui.who", &[("key", &p.key.name)]);
        if mode == "off" {
            // switched off while it was checked
            let res = Err(OpError::Stopped(uimode::STOPPED.into()));
            agent_audit(&p.key, &p.server, &p.req, &res);
            let _ = r.reply.send(agent_answer(&res));
        } else if !approved && mode == "ask" && p.needs_approval {
            if let Some(o) = r.args.as_object_mut() {
                o.insert("audit".into(), json!({ "key": p.key.name, "key_id": p.key.id, "server": p.server }));
            }
            self.remote.approvals.push_back(r);
        } else {
            self.agent_run(p, r);
        }
    }

    /// Carries out a checked request: in the key's agent tab (transfers as a job in its queue), the rest by a runner
    /// in a background thread.
    fn agent_run(&mut self, p: uimode::Prepared, r: Request) {
        let what = (uimode::describe(Lang::En, &p.req), uimode::describe(crate::i18n::lang(), &p.req));
        let uimode::Prepared { key, req, logins, found, server, show, transfer, .. } = p;
        let sessions = self.store.sessions.clone();
        let default_login = self.store.settings.default_login.clone();
        let ctx = self.ftp.ctx.clone();
        let spawn_runner = move |key: AgentKey, req: AgentRequest, logins: Vec<crate::agent::secrets::Login>| {
            let (tx, rx) = std::sync::mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            std::thread::spawn(move || {
                let mut runner = crate::agent::ops::Runner::new(sessions, logins, &default_login);
                runner.set_stop(flag);
                let res = runner.run(&key, req);
                runner.close_idle(Duration::ZERO);
                let _ = tx.send(res);
                ctx.request_repaint();
            });
            WorkKind::Runner { rx, stop }
        };
        let Some(found) = found else {
            // the list of servers: no tab
            let kind = spawn_runner(key.clone(), req.clone(), logins);
            self.remote_did(&r.client, what);
            self.remote.agent.push(AgentWork { key, req, server, tab_id: None, show: None, kind, reply: r.reply });
            return;
        };
        let idx = self.agent_tab(&key, &found.server, found.site.clone(), &found.start);
        let tab_id = self.tabs[idx].id;
        self.remote_did(&r.client, what.clone());
        let kind = match transfer {
            Some(t) => {
                let Some(ft) = self.tabs[idx].file_tab_mut() else {
                    let res = Err(OpError::Failed("the agent tab has no file view".into()));
                    agent_audit(&key, &server, &req, &res);
                    let _ = r.reply.send(agent_answer(&res));
                    return;
                };
                use crate::ftp::session::{Direction, JobKind};
                let shared_key = std::sync::Arc::new(key.clone());
                let dir = if t.download { Direction::Download } else { Direction::Upload };
                let mut items: Vec<crate::ftp::session::QueueItem> = t
                    .files
                    .into_iter()
                    .map(|(local, remote, size)| {
                        let mut it = ft.tab.new_item(dir, local, remote, size);
                        it.force_overwrite = t.overwrite;
                        it.agent = Some(shared_key.clone());
                        it.agent_start = found.start.clone();
                        it
                    })
                    .collect();
                let wait = uimode::JobWait::new(items.iter().map(|i| i.id).collect());
                let job = {
                    let mut s = crate::ftp::session::lock(&ft.tab.shared);
                    let job = s.new_job(if t.download { JobKind::Download } else { JobKind::Upload }, format!("{}: {}", key.name, what.1));
                    s.add_to_job(job, &mut items);
                    job
                };
                ft.tab.schedule();
                WorkKind::Job { job, wait, download: t.download, result: None }
            }
            None => spawn_runner(key.clone(), req.clone(), logins),
        };
        self.remote.agent.push(AgentWork { key, req, server, tab_id: Some(tab_id), show, kind, reply: r.reply });
    }

    /// Takes checked requests, answers the ones whose work is done; the agent tab then shows the folder anew.
    fn agent_poll(&mut self, mode: &str) {
        let mut n = 0;
        while n < self.remote.checking.len() {
            match self.remote.checking[n].rx.try_recv() {
                Ok(res) => {
                    let c = self.remote.checking.remove(n);
                    self.agent_checked(res, c.r, c.approved, mode);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => n += 1,
                Err(_) => {
                    let c = self.remote.checking.remove(n);
                    end_unchecked(&c.r, Err(OpError::Failed("the request ended without an answer".into())));
                }
            }
        }
        // finished files go to the job waiting for them (under the queue's lock, so none is missed in between)
        for t in &self.tabs {
            let Some(ft) = t.file_tab().filter(|f| f.agent.is_some()) else { continue };
            let mut s = crate::ftp::session::lock(&ft.tab.shared);
            let done = std::mem::take(&mut s.agent_done);
            let gave_up = uimode::connection_gave_up(s.paused, s.gave_up.as_deref(), &s.state());
            let mut mine: Vec<&mut AgentWork> = self.remote.agent.iter_mut().filter(|w| w.tab_id == Some(t.id)).collect();
            {
                let mut waits: Vec<&mut uimode::JobWait> = mine
                    .iter_mut()
                    .filter_map(|w| match &mut w.kind {
                        WorkKind::Job { wait, .. } => Some(wait),
                        _ => None,
                    })
                    .collect();
                uimode::sort_outcomes(done, &mut waits);
            }
            for w in mine {
                if let WorkKind::Job { job, wait, download, result } = &mut w.kind {
                    if result.is_some() {
                        continue;
                    }
                    if let Some(e) = &gave_up {
                        s.cancel_job(*job);
                        *result = Some(Err(OpError::Failed(e.clone())));
                    } else if !wait.open(s.queue.iter().map(|i| i.id)) {
                        *result = Some(uimode::job_answer(*download, wait.items.len(), &wait.outcomes));
                    }
                }
            }
        }
        let mut n = 0;
        while n < self.remote.agent.len() {
            let w = &mut self.remote.agent[n];
            let tab = w.tab_id.and_then(|id| self.tabs.iter().position(|t| t.id == id));
            let res: Option<Result<Value, OpError>> = match &mut w.kind {
                WorkKind::Runner { rx, stop } => match rx.try_recv() {
                    Ok(res) => Some(res),
                    Err(std::sync::mpsc::TryRecvError::Empty) if w.tab_id.is_some() && tab.is_none() => {
                        // the person closed the agent tab: the runner stops at its next step and answers then
                        stop.store(true, Ordering::SeqCst);
                        None
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(_) => Some(Err(OpError::Failed("the request ended without an answer".into()))),
                },
                // the person closed the agent tab
                WorkKind::Job { .. } if tab.is_none() => Some(Err(OpError::Stopped(uimode::STOPPED.into()))),
                WorkKind::Job { result, .. } => result.take(),
            };
            let Some(res) = res else {
                n += 1;
                continue;
            };
            let w = self.remote.agent.remove(n);
            if matches!(w.kind, WorkKind::Job { .. }) {
                agent_audit(&w.key, &w.server, &w.req, &res);
            }
            let _ = w.reply.send(agent_answer(&res));
            if let (Some(i), Some(dir)) = (tab, &w.show) {
                if let Some(ft) = self.tabs[i].file_tab_mut() {
                    ft.show_remote(dir);
                }
            }
        }
    }

    /// Stop in the banner: running, waiting and still checked agent requests end, their queued files leave the queue.
    fn agent_stop(&mut self) {
        let stopped = || Err(OpError::Stopped(uimode::STOPPED.into()));
        for w in std::mem::take(&mut self.remote.agent) {
            if let Some((job, id)) = end_work(w) {
                if let Some(ft) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.file_tab()) {
                    crate::ftp::session::lock(&ft.tab.shared).cancel_job(job);
                }
            }
        }
        for c in std::mem::take(&mut self.remote.checking) {
            end_unchecked(&c.r, stopped());
        }
        let (ftp, rest): (VecDeque<Request>, VecDeque<Request>) = std::mem::take(&mut self.remote.approvals).into_iter().partition(|r| r.cmd == "ftp");
        self.remote.approvals = rest;
        for r in ftp {
            answer_waiting(&r, stopped());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(cmd: &str) -> (Request, std::sync::mpsc::Receiver<Value>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Request { client: "test".into(), cmd: cmd.into(), args: json!({}), reply: tx }, rx)
    }

    #[test]
    fn stop_tells_a_running_runner_to_stop() {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (_done, runner_rx) = std::sync::mpsc::channel();
        let w = AgentWork {
            key: AgentKey::new(1, "k", "x"),
            req: AgentRequest::Servers,
            server: String::new(),
            tab_id: Some(7),
            show: None,
            kind: WorkKind::Runner { rx: runner_rx, stop: stop.clone() },
            reply: tx,
        };
        assert_eq!(end_work(w), None, "a runner has no queue job");
        assert!(stop.load(Ordering::SeqCst), "the runner was told to stop");
        assert_eq!(rx.try_recv().unwrap()["code"], 4);
    }

    #[test]
    fn the_lock_screen_answers_waiting_ftp_requests() {
        let (ftp, ftp_rx) = request("ftp");
        let (run, run_rx) = request("run");
        let mut q: VecDeque<Request> = VecDeque::from([ftp, run]);
        answer_locked(&mut q);
        assert_eq!(ftp_rx.try_recv().unwrap()["code"], 5);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].cmd, "run");
        assert!(run_rx.try_recv().is_err(), "other requests wait on");
    }
}

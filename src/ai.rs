//! AI assistant beside the terminal: chat about the current session, get commands proposed in
//! code blocks, run them in the terminal with one click, or let it work as an agent (it runs a
//! command, reads the output, continues), asking before each command unless told otherwise.
//! Backends: any OpenAI-compatible API (OpenAI, llama.cpp server, Ollama, LM Studio, vLLM...),
//! the Anthropic (Claude) API, or the Claude Code command line (`claude -p`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{Color32, RichText};
use serde_json::{Value, json};

use crate::app::{App, TabKind};
use crate::i18n::{t, tf};
use crate::session::Kind;
use crate::theme;

#[derive(Clone, PartialEq)]
pub enum Role {
    User,
    Assistant,
    /// Output of a command the assistant ran (sent to the model as a user message).
    Output,
    Error,
}

#[derive(Clone)]
pub struct Msg {
    pub role: Role,
    pub text: String,
}

/// Waiting for a command's output to settle.
pub struct Running {
    pub command: String,
    before: Vec<String>,
    started: Instant,
    last_change: Instant,
    last_text: String,
    last_look: Instant,
    /// The shell waited at a prompt we recognise when the command was typed: then the command
    /// is over when that prompt is back, not merely when the output is quiet.
    prompt_before: bool,
}

/// What to do about a command the assistant typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Watch {
    Wait,
    /// It ended: its output goes to the model.
    Done,
    /// It did not end within the limit: nothing more is typed, the person takes over.
    Stuck,
}

/// `quiet`: time since the screen last changed; `age`: time since the command was typed.
pub fn watch_step(quiet: Duration, age: Duration, prompt_before: bool, at_prompt: bool) -> Watch {
    if age <= Duration::from_millis(800) {
        return Watch::Wait;
    }
    let settled = quiet > Duration::from_millis(1500);
    if settled && (at_prompt || !prompt_before) {
        Watch::Done
    } else if age > Duration::from_secs(90) {
        Watch::Stuck
    } else {
        Watch::Wait
    }
}

/// How much the assistant may do in the terminal.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum AiMode {
    /// It answers and proposes commands; the person runs them with a click.
    #[default]
    Chat,
    /// It works step by step and asks before every command.
    Approve,
    /// It runs its commands on its own; every command shows in the chat and in the terminal.
    Auto,
}

impl AiMode {
    pub fn label(self) -> &'static str {
        match self {
            AiMode::Chat => t("ai.mode.chat"),
            AiMode::Approve => t("ai.mode.approve"),
            AiMode::Auto => t("ai.mode.auto"),
        }
    }
}

/// Monospace text that wraps anywhere (long paths and command lines stay inside the panel).
fn wrapped_mono(ui: &mut egui::Ui, text: &str, color: Color32, size: f32) {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat { font_id: egui::FontId::monospace(size), color, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: ui.available_width().max(40.0), break_anywhere: true, ..Default::default() };
    ui.add(egui::Label::new(job).wrap());
}

/// Normal text that wraps inside the panel.
fn wrapped(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}

#[derive(Default)]
pub struct Chat {
    pub msgs: Vec<Msg>,
    pub input: String,
    pub mode: AiMode,
    pub include_context: bool,
    busy: Option<Receiver<Result<String, String>>>,
    busy_since: Option<Instant>,
    /// Set by Stop: ends the program that is answering the request under way.
    stop: Option<Arc<AtomicBool>>,
    /// A command the agent wants to run, waiting for the person's OK.
    pub pending: Option<String>,
    pub running: Option<Running>,
    steps: u32,
    pub scroll_down: bool,
    /// Suggested commands that were run: (message index, code block index).
    pub ran: std::collections::HashSet<(usize, usize)>,
    /// The command that ran last ("where we are").
    pub last_ran: Option<(usize, usize)>,
    /// Where the command waiting for approval sits.
    pending_at: Option<(usize, usize)>,
}

impl Chat {
    pub fn new() -> Self {
        Chat { include_context: true, ..Default::default() }
    }
    pub fn is_busy(&self) -> bool {
        self.busy.is_some() || self.running.is_some()
    }
}

#[derive(Clone)]
pub struct Config {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub claude_cmd: String,
}

/// The shell commands of a reply: the contents of its ``` code blocks.
pub fn code_blocks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            match cur.take() {
                Some(block) => {
                    let b = block.trim_end().to_string();
                    if !b.is_empty() {
                        out.push(b);
                    }
                }
                None => cur = Some(String::new()),
            }
            continue;
        }
        if let Some(c) = cur.as_mut() {
            c.push_str(line);
            c.push('\n');
        }
    }
    out
}

fn system_prompt(target: &str, os: &str, agent: bool) -> String {
    let mut s = format!(
        "You are a terminal assistant built into an SSH client. The user works in a terminal connected to {target}{}. \
         You see the recent terminal output. Help with what the user asks: explain output, find problems, and propose shell commands. \
         Put every command to run in its own ```bash code block, one command (or one short pipeline) per block. \
         Prefer safe, read-only commands first. Before anything that deletes data, restarts services or changes configuration, say clearly what it does. \
         Never use interactive programs that wait for input (use flags like -y only when the user asked for the change; use `| cat` or `--no-pager` for pagers). \
         Keep answers short and practical.",
        if os.is_empty() { String::new() } else { format!(" (system: {os})") }
    );
    if agent {
        s.push_str(
            " AGENT MODE: the commands you write are run in the terminal one at a time and you then receive their output. \
             Give exactly one code block per reply, wait for its output, and continue step by step. \
             When the task is done, answer with a short summary and no code block.",
        );
    }
    s
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(180))).http_status_as_error(false).build().new_agent()
}

fn read_reply(mut resp: ureq::http::Response<ureq::Body>) -> Result<Value, String> {
    let status = resp.status();
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("HTTP {status}: {}", text.chars().take(400).collect::<String>()))?;
    if !status.is_success() {
        let msg = v["error"]["message"].as_str().or(v["error"].as_str()).unwrap_or(&text).to_string();
        return Err(format!("HTTP {status}: {msg}"));
    }
    Ok(v)
}

/// The conversation as (role, text) pairs the APIs accept: alternating user/assistant.
fn turns(msgs: &[Msg]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for m in msgs {
        let (role, text) = match m.role {
            Role::User => ("user", m.text.clone()),
            Role::Output => ("user", m.text.clone()),
            Role::Assistant => ("assistant", m.text.clone()),
            Role::Error => continue,
        };
        match out.last_mut() {
            Some((r, t)) if *r == role => {
                t.push_str("\n\n");
                t.push_str(&text);
            }
            _ => out.push((role, text)),
        }
    }
    while out.first().map(|(r, _)| *r == "assistant").unwrap_or(false) {
        out.remove(0);
    }
    out
}

/// Runs a program to its end with `input` on its standard input. `None`: `stop` was set meanwhile
/// and the program was ended.
fn run_stoppable(mut cmd: std::process::Command, input: String, stop: &AtomicBool) -> std::io::Result<Option<std::process::Output>> {
    use std::io::Write;
    use std::process::Stdio;
    use std::io::Read;
    #[cfg(windows)]
    {
        // no console window flashes up for the helper program
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Input and both outputs on threads of their own: the program may fill one pipe while it
    // waits on another, and this thread has to stay free to watch `stop`.
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if stop.load(Ordering::Relaxed) {
            end_with_children(&mut child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok(Some(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() }))
}

/// Ends a program and what it started (on Windows the program runs under `cmd`, and ending that
/// alone would leave the real one running).
fn end_with_children(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill").args(["/PID", &child.id().to_string(), "/T", "/F"]).creation_flags(0x0800_0000).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn complete(cfg: &Config, system: &str, msgs: &[Msg], stop: &AtomicBool) -> Result<String, String> {
    let t = turns(msgs);
    match cfg.provider.as_str() {
        "anthropic" => {
            let key = if cfg.api_key.is_empty() { std::env::var("ANTHROPIC_API_KEY").unwrap_or_default() } else { cfg.api_key.clone() };
            if key.is_empty() {
                return Err(crate::i18n::t("ai.err.no_key").into());
            }
            let base = if cfg.base_url.trim().is_empty() || cfg.base_url.contains("openai.com") { "https://api.anthropic.com/v1".to_string() } else { cfg.base_url.trim().trim_end_matches('/').to_string() };
            let messages: Vec<Value> = t.iter().map(|(r, c)| json!({"role": r, "content": c})).collect();
            let body = json!({"model": cfg.model, "max_tokens": 2048, "system": system, "messages": messages});
            let resp = http_agent().post(&format!("{base}/messages")).header("x-api-key", &key).header("anthropic-version", "2023-06-01").send_json(&body).map_err(|e| e.to_string())?;
            let v = read_reply(resp)?;
            let text: String = v["content"].as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("")).unwrap_or_default();
            if text.is_empty() { Err(crate::i18n::t("ai.err.empty").into()) } else { Ok(text) }
        }
        "claude_cli" => {
            // Claude Code in print mode: the whole conversation goes in on stdin.
            let mut prompt = format!("{system}\n\n");
            for (r, c) in &t {
                prompt.push_str(&format!("### {}\n{}\n\n", if *r == "user" { "User" } else { "Assistant" }, c));
            }
            prompt.push_str("### Assistant\n");
            let mut parts = crate::session::split_args(cfg.claude_cmd.trim());
            if parts.is_empty() {
                parts.push("claude".into());
            }
            let prog = parts.remove(0);
            let mut cmd = if cfg!(windows) {
                let mut c = std::process::Command::new("cmd");
                c.arg("/C").arg(&prog);
                c
            } else {
                std::process::Command::new(&prog)
            };
            cmd.args(&parts).args(["-p", "--output-format", "text"]);
            if !cfg.model.trim().is_empty() && cfg.model.starts_with("claude") {
                cmd.args(["--model", cfg.model.trim()]);
            }
            let out = match run_stoppable(cmd, prompt, stop).map_err(|e| tf("ai.err.claude_start", &[("cmd", &prog), ("error", &e)]))? {
                Some(out) => out,
                None => return Err(crate::i18n::t("ai.stopped").into()),
            };
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !out.status.success() && text.is_empty() {
                return Err(tf("ai.err.claude_exit", &[("status", &out.status), ("error", &String::from_utf8_lossy(&out.stderr).chars().take(400).collect::<String>())]));
            }
            Ok(text)
        }
        _ => {
            // OpenAI-compatible chat completions (OpenAI, llama.cpp, Ollama, LM Studio, vLLM...).
            let key = if cfg.api_key.is_empty() { std::env::var("OPENAI_API_KEY").unwrap_or_default() } else { cfg.api_key.clone() };
            let base = cfg.base_url.trim().trim_end_matches('/');
            if base.is_empty() {
                return Err(crate::i18n::t("ai.err.no_url").into());
            }
            let mut messages = vec![json!({"role": "system", "content": system})];
            messages.extend(t.iter().map(|(r, c)| json!({"role": r, "content": c})));
            let body = json!({"model": cfg.model, "messages": messages});
            let mut req = http_agent().post(&format!("{base}/chat/completions"));
            if !key.is_empty() {
                req = req.header("Authorization", &format!("Bearer {key}"));
            }
            let resp = req.send_json(&body).map_err(|e| tf("ai.err.unreachable", &[("url", &base), ("error", &e)]))?;
            let v = read_reply(resp)?;
            let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
            if text.is_empty() { Err(crate::i18n::t("ai.err.empty").into()) } else { Ok(text) }
        }
    }
}

fn tail(lines: &[String], n: usize) -> String {
    let start = lines.len().saturating_sub(n);
    let s: Vec<&str> = lines[start..].iter().map(|s| s.as_str()).collect();
    let text = s.join("\n");
    text.trim_matches('\n').to_string()
}

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let cut = text.len() - max;
    let mut i = cut;
    while !text.is_char_boundary(i) {
        i += 1;
    }
    format!("[... {} earlier characters cut ...]\n{}", cut, &text[i..])
}

impl App {
    fn ai_config(&self) -> Config {
        let st = &self.store.settings;
        Config { provider: st.ai_provider.clone(), base_url: st.ai_base_url.clone(), model: st.ai_model.clone(), api_key: self.ai_key.clone(), claude_cmd: st.ai_claude_cmd.clone() }
    }

    /// Who the assistant is talking about: "user@host" and the OS from remote monitoring.
    fn ai_target(&self, tab: usize) -> (String, String) {
        let t = &self.tabs[tab];
        let target = match &t.session {
            Some(s) if s.kind == Kind::Ssh => format!("{} via {}", s.target(), s.kind.label()),
            _ => "this computer (local shell)".to_string(),
        };
        let os = t.monitor.as_ref().and_then(|m| m.stats()).map(|s| if s.os.is_empty() { s.host } else { format!("{} on {}", s.os, s.host) }).unwrap_or_default();
        (target, os)
    }

    /// The same target in the person's language, for the panel.
    fn ai_target_shown(&self, tab: usize) -> String {
        match &self.tabs[tab].session {
            Some(s) if s.kind == Kind::Ssh => tf("ai.target_remote", &[("target", &s.target()), ("kind", &s.kind.label())]),
            _ => t("ai.target_local").to_string(),
        }
    }

    fn ai_ask(&mut self, tab: usize) {
        let id = self.tabs[tab].id;
        let (target, os) = self.ai_target(tab);
        let cfg = self.ai_config();
        let ctx = self.ctx.clone();
        let Some(chat) = self.chats.get_mut(&id) else { return };
        let system = system_prompt(&target, &os, chat.mode != AiMode::Chat);
        let msgs = chat.msgs.clone();
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        chat.stop = Some(stop.clone());
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            crate::dlog!("ai", "request to {} model={} messages={}", cfg.provider, cfg.model, msgs.len());
            let r = complete(&cfg, &system, &msgs, &stop);
            match &r {
                Ok(t) => crate::dlog!("ai", "answer after {:.1}s, {} characters, {} command(s)", t0.elapsed().as_secs_f32(), t.len(), code_blocks(t).len()),
                Err(e) => crate::dlog!("ai", "error after {:.1}s: {e}", t0.elapsed().as_secs_f32()),
            }
            let _ = tx.send(r);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        chat.busy = Some(rx);
        chat.busy_since = Some(Instant::now());
        chat.scroll_down = true;
    }

    fn ai_send(&mut self, tab: usize) {
        let id = self.tabs[tab].id;
        let lines = match &self.tabs[tab].kind {
            TabKind::Term(t) => t.all_text(),
            _ => Vec::new(),
        };
        let n = self.store.settings.ai_context_lines;
        let Some(chat) = self.chats.get_mut(&id) else { return };
        let q = chat.input.trim().to_string();
        if q.is_empty() || chat.is_busy() {
            return;
        }
        chat.input.clear();
        chat.steps = 0;
        chat.pending = None;
        let mut text = q;
        if chat.include_context && !lines.is_empty() {
            text.push_str(&format!("\n\nTerminal (last {n} lines):\n```\n{}\n```", clip(&tail(&lines, n), 12000)));
        }
        chat.msgs.push(Msg { role: Role::User, text });
        self.ai_ask(tab);
    }

    /// Type a command into the terminal and start watching for its output.
    fn ai_run(&mut self, tab: usize, command: String) {
        let id = self.tabs[tab].id;
        let (before, prompt_before) = match &self.tabs[tab].kind {
            TabKind::Term(t) => (t.all_text(), t.idle_prompt()),
            _ => return,
        };
        let line = format!("{}\r", command.trim_end().replace('\n', "\r"));
        self.send_typed(tab, line.as_bytes());
        if let Some(chat) = self.chats.get_mut(&id) {
            let now = Instant::now();
            chat.running = Some(Running { command, last_text: before.join("\n"), before, started: now, last_change: now, last_look: now, prompt_before });
            chat.scroll_down = true;
        }
    }

    /// Answers, command output and agent steps; called every frame.
    pub fn ai_poll(&mut self) {
        let max_steps = self.store.settings.ai_max_steps;

        let ids: Vec<u64> = self.chats.keys().copied().collect();
        for id in ids {
            let Some(tab) = self.tabs.iter().position(|t| t.id == id) else {
                self.chats.remove(&id);
                continue;
            };
            // A reply arrived.
            let mut reply: Option<Result<String, String>> = None;
            if let Some(chat) = self.chats.get_mut(&id) {
                if let Some(rx) = &chat.busy {
                    if let Ok(r) = rx.try_recv() {
                        reply = Some(r);
                        chat.busy = None;
                        chat.busy_since = None;
                    }
                }
            }
            if let Some(r) = reply {
                let mut run_now: Option<String> = None;
                if let Some(chat) = self.chats.get_mut(&id) {
                    chat.scroll_down = true;
                    match r {
                        Ok(text) => {
                            let cmds = code_blocks(&text);
                            chat.msgs.push(Msg { role: Role::Assistant, text });
                            let at = (chat.msgs.len() - 1, 0);
                            if chat.mode != AiMode::Chat && chat.steps < max_steps {
                                if let Some(c) = cmds.into_iter().next() {
                                    if chat.mode == AiMode::Approve {
                                        chat.pending = Some(c);
                                        chat.pending_at = Some(at);
                                    } else {
                                        chat.ran.insert(at);
                                        chat.last_ran = Some(at);
                                        run_now = Some(c);
                                    }
                                }
                            }
                        }
                        Err(e) => chat.msgs.push(Msg { role: Role::Error, text: e }),
                    }
                }
                if let Some(c) = run_now {
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.steps += 1;
                    }
                    self.ai_run(tab, c);
                }
            }
            // Command output: looked at only while a command runs, a few times a second (the
            // whole scrollback is read for it). Done when the shell prompt is back and the
            // screen is quiet; a command that does not end within 90 s is left to the person.
            let running = self.chats.get(&id).and_then(|c| c.running.as_ref());
            let due = running.is_some_and(|r| r.last_look.elapsed() >= Duration::from_millis(150));
            if let (true, Some(ctx)) = (running.is_some(), &self.ctx) {
                // keep looking while the panel or the tab is not shown
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            let now_text = match (&self.tabs[tab].kind, due) {
                (TabKind::Term(t), true) => Some((t.all_text(), t.idle_prompt())),
                _ => None,
            };
            let mut finished: Option<(String, String, Watch)> = None;
            if let (Some(chat), Some((lines, at_prompt))) = (self.chats.get_mut(&id), now_text) {
                if let Some(run) = chat.running.as_mut() {
                    let joined = lines.join("\n");
                    let now = Instant::now();
                    run.last_look = now;
                    if joined != run.last_text {
                        run.last_text = joined;
                        run.last_change = now;
                    }
                    let step = watch_step(now.duration_since(run.last_change), now.duration_since(run.started), run.prompt_before, at_prompt);
                    if step != Watch::Wait {
                        let out = crate::term::lines_after(&run.before, &lines).join("\n");
                        finished = Some((run.command.clone(), clip(out.trim(), 8000), step));
                    }
                }
            }
            if let Some((cmd, out, step)) = finished {
                let agent = self.chats.get(&id).map(|c| c.mode != AiMode::Chat).unwrap_or(false);
                if let Some(chat) = self.chats.get_mut(&id) {
                    chat.running = None;
                    chat.msgs.push(Msg { role: Role::Output, text: format!("Output of `{cmd}`:\n```\n{out}\n```") });
                    if step == Watch::Stuck {
                        // nothing more is typed into a program that is still running
                        chat.msgs.push(Msg { role: Role::Error, text: tf("ai.err.still_running", &[("cmd", &cmd)]) });
                    }
                    chat.scroll_down = true;
                }
                if agent && step == Watch::Done {
                    self.ai_ask(tab);
                }
            }
        }
    }

    /// The assistant panel on the right of the window.
    pub fn ai_panel(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        egui::Panel::right("ai_panel")
            .default_size(400.0)
            .size_range(280.0..=900.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ui, |ui| {
                // Everything inside follows the panel's width (so it can be dragged smaller).
                let w = ui.available_width();
                ui.set_max_width(w);
                ui.set_min_width(w);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                self.ai_panel_body(ui)
            });
    }

    fn ai_panel_body(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        let a = self.active;
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("ai.title")).size(16.0).strong().color(p.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("✖").frame(false)).on_hover_text(t("common.close")).clicked() {
                    self.ai_open = false;
                }
                if ui.add(egui::Button::new("⚙").frame(false)).on_hover_text(t("ai.settings")).clicked() {
                    self.win.settings = true;
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("settings_page"), 5u8));
                }
                let id = self.tabs[a].id;
                if self.chats.contains_key(&id) && ui.add(egui::Button::new("🗑").frame(false)).on_hover_text(t("ai.clear")).clicked() {
                    self.chats.insert(id, Chat::new());
                }
            });
        });
        let st = &self.store.settings;
        let who = match st.ai_provider.as_str() {
            "anthropic" => format!("Claude API · {}", st.ai_model),
            "claude_cli" => t("ai.provider.claude_cli").to_string(),
            _ => format!("{} · {}", st.ai_base_url.trim_start_matches("https://").trim_start_matches("http://"), st.ai_model),
        };
        wrapped(ui, RichText::new(who).small().color(p.weak));
        ui.add_space(6.0);
        if !matches!(self.tabs[a].kind, TabKind::Term(_)) {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                wrapped(ui, t("ai.no_terminal"));
                wrapped(ui, RichText::new(t("ai.no_terminal_hint")).small().weak());
            });
            return;
        }
        let id = self.tabs[a].id;
        self.chats.entry(id).or_insert_with(Chat::new);
        let target = self.ai_target_shown(a);
        let dark = theme::is_dark();
        let code_bg = if dark { Color32::from_rgb(14, 16, 19) } else { Color32::from_rgb(243, 245, 248) };
        let code_fg = if dark { Color32::from_rgb(180, 225, 160) } else { Color32::from_rgb(30, 100, 40) };

        // Conversation.
        let input_h = if self.chats.get(&id).map(|c| c.mode == AiMode::Auto).unwrap_or(false) { 232.0 } else { 196.0 };
        let avail = (ui.available_height() - input_h).max(120.0);
        let mut run: Option<(String, (usize, usize))> = None;
        let mut approve: Option<bool> = None;
        let mut stop = false;
        {
            let chat = self.chats.get_mut(&id).unwrap();
            let scroll = std::mem::take(&mut chat.scroll_down);
            egui::ScrollArea::vertical().id_salt(("ai", id)).max_height(avail).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                if chat.msgs.is_empty() {
                    theme::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        wrapped(ui, RichText::new(tf("ai.ask_about", &[("target", &target)])).strong());
                        ui.add_space(4.0);
                        for ex in [t("ai.example.disk"), t("ai.example.services"), t("ai.example.log"), t("ai.example.explain")] {
                            if ui.add(egui::Label::new(RichText::new(format!("› {ex}")).color(p.accent)).sense(egui::Sense::click()).wrap()).clicked() {
                                chat.input = ex.to_string();
                            }
                        }
                        ui.add_space(4.0);
                        wrapped(ui, RichText::new(t("ai.privacy")).small().weak());
                    });
                }
                for (mi, m) in chat.msgs.iter().enumerate() {
                    match m.role {
                        Role::User => {
                            let shown = m.text.split("\n\nTerminal (last ").next().unwrap_or(&m.text).to_string();
                            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                                let max = ui.available_width() * 0.88;
                                egui::Frame::new().fill(p.accent_soft).corner_radius(10).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                                    ui.set_max_width(max);
                                    wrapped(ui, RichText::new(shown).color(p.text));
                                });
                            });
                        }
                        Role::Output => {
                            // The command that ran, always visible; its output folded.
                            let first = m.text.lines().next().unwrap_or("");
                            let cmd = first.strip_prefix("Output of `").and_then(|s| s.strip_suffix("`:")).unwrap_or("").to_string();
                            egui::Frame::new().fill(code_bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if cmd.is_empty() {
                                    // The note sent to the model when a command was skipped, shown in the person's language.
                                    let shown = first.strip_prefix("The user skipped `").and_then(|s| s.split_once("`; ")).map(|(c, _)| tf("ai.skipped", &[("cmd", &c)])).unwrap_or_else(|| first.to_string());
                                    wrapped(ui, RichText::new(shown).small().color(p.weak));
                                } else {
                                    ui.label(RichText::new(t("ai.ran")).small().strong().color(p.accent));
                                    wrapped_mono(ui, &format!("$ {cmd}"), code_fg, 12.5);
                                }
                                let body = m.text.lines().skip(1).filter(|l| !l.starts_with("```")).collect::<Vec<_>>().join("\n");
                                if !body.trim().is_empty() {
                                    egui::CollapsingHeader::new(RichText::new(tf("ai.output_lines", &[("n", &body.lines().count())])).small().color(p.weak)).id_salt(("out", id, mi)).show(ui, |ui| {
                                        wrapped_mono(ui, &body, p.weak, 11.5);
                                    });
                                }
                            });
                        }
                        Role::Error => {
                            wrapped(ui, RichText::new(format!("⚠ {}", m.text)).color(p.danger));
                        }
                        Role::Assistant => {
                            theme::card().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let mut in_code = false;
                                let mut code = String::new();
                                let mut prose = String::new();
                                let flush_prose = |ui: &mut egui::Ui, prose: &mut String| {
                                    let t = prose.trim().to_string();
                                    if !t.is_empty() {
                                        wrapped(ui, RichText::new(t.replace("**", "")).color(p.text));
                                    }
                                    prose.clear();
                                };
                                let mut bi = 0usize;
                                for line in m.text.lines() {
                                    if line.trim_start().starts_with("```") {
                                        if in_code {
                                            let c = code.trim_end().to_string();
                                            let key = (mi, bi);
                                            bi += 1;
                                            let done = chat.ran.contains(&key);
                                            let current = chat.last_ran == Some(key);
                                            // Run commands get a green tick; the last one run is "where we are".
                                            let stroke = if current { egui::Stroke::new(2.0, p.accent) } else if done { egui::Stroke::new(1.5, p.ok) } else { egui::Stroke::NONE };
                                            egui::Frame::new().fill(code_bg).stroke(stroke).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                if current {
                                                    ui.label(RichText::new(t("ai.current_step")).small().strong().color(p.accent));
                                                } else if done {
                                                    ui.label(RichText::new(t("ai.ran_done")).small().strong().color(p.ok));
                                                }
                                                wrapped_mono(ui, &c, if done { code_fg.gamma_multiply(0.8) } else { code_fg }, 12.5);
                                                ui.horizontal_wrapped(|ui| {
                                                    let label = if done { t("ai.run_again") } else { t("ai.run_in_terminal") };
                                                    if ui.small_button(label).clicked() {
                                                        run = Some((c.clone(), key));
                                                    }
                                                    if ui.small_button(t("ai.copy")).clicked() {
                                                        ui.ctx().copy_text(c.clone());
                                                    }
                                                });
                                            });
                                            code.clear();
                                            in_code = false;
                                        } else {
                                            flush_prose(ui, &mut prose);
                                            in_code = true;
                                        }
                                        continue;
                                    }
                                    if in_code {
                                        code.push_str(line);
                                        code.push('\n');
                                    } else {
                                        prose.push_str(line);
                                        prose.push('\n');
                                    }
                                }
                                if in_code && !code.trim().is_empty() {
                                    wrapped_mono(ui, code.trim_end(), code_fg, 12.5);
                                }
                                flush_prose(ui, &mut prose);
                            });
                        }
                    }
                }
                if let Some(c) = &chat.pending {
                    egui::Frame::new().fill(p.warn.gamma_multiply(0.15)).stroke(egui::Stroke::new(1.0, p.warn)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(t("ai.wants_to_run")).strong().color(p.warn));
                        wrapped_mono(ui, &format!("$ {c}"), p.text, 12.5);
                        ui.horizontal_wrapped(|ui| {
                            if theme::primary(ui, t("ai.run")).clicked() {
                                approve = Some(true);
                            }
                            if ui.button(t("ai.skip")).clicked() {
                                approve = Some(false);
                            }
                            if ui.button(t("ai.stop_agent")).clicked() {
                                stop = true;
                            }
                        });
                    });
                }
                if let Some(r) = &chat.running {
                    egui::Frame::new().fill(code_bg).stroke(egui::Stroke::new(1.0, p.accent)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(t("ai.running")).small().strong().color(p.accent));
                        });
                        wrapped_mono(ui, &format!("$ {}", r.command), code_fg, 12.5);
                    });
                }
                if chat.busy.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let secs = chat.busy_since.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        ui.label(RichText::new(tf("ai.thinking", &[("secs", &secs)])).small().color(p.weak));
                    });
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                }
                if scroll {
                    ui.scroll_to_cursor(Some(egui::Align::Max));
                }
            });
        }

        // Input.
        ui.add_space(6.0);
        let mut send = false;
        {
            let chat = self.chats.get_mut(&id).unwrap();
            egui::ComboBox::from_id_salt(("aimode", id)).selected_text(chat.mode.label()).width(ui.available_width()).show_ui(ui, |ui| {
                for m in [AiMode::Chat, AiMode::Approve, AiMode::Auto] {
                    ui.selectable_value(&mut chat.mode, m, m.label());
                }
            });
            if chat.mode == AiMode::Auto {
                wrapped(ui, RichText::new(t("ai.auto_warning")).small().color(p.warn));
            }
            ui.add_space(4.0);
            let r = ui.add(
                egui::TextEdit::multiline(&mut chat.input)
                    .hint_text(t("ai.input_hint"))
                    .desired_rows(3)
                    .margin(egui::Margin::symmetric(10, 8))
                    .desired_width(f32::INFINITY),
            );
            if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift) {
                // The Enter already added a newline: take it out again.
                while chat.input.ends_with('\n') {
                    chat.input.pop();
                }
                send = true;
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Checkbox::new(&mut chat.include_context, t("ai.include_output")));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chat.is_busy() {
                        if ui.button(t("ai.stop")).clicked() {
                            stop = true;
                        }
                    } else if theme::primary(ui, t("ai.send")).clicked() {
                        send = true;
                    }
                });
            });
        }
        if stop {
            if let Some(chat) = self.chats.get_mut(&id) {
                if let Some(s) = chat.stop.take() {
                    s.store(true, Ordering::Relaxed);
                }
                chat.pending = None;
                chat.running = None;
                chat.busy = None;
                chat.busy_since = None;
                chat.mode = AiMode::Chat;
                chat.msgs.push(Msg { role: Role::Error, text: t("ai.stopped").into() });
            }
        }
        if send {
            self.ai_send(a);
        }
        if let Some((c, key)) = run {
            if let Some(chat) = self.chats.get_mut(&id) {
                chat.ran.insert(key);
                chat.last_ran = Some(key);
            }
            self.ai_run(a, c);
        }
        if let Some(ok) = approve {
            let cmd = self.chats.get_mut(&id).and_then(|c| c.pending.take());
            if let Some(c) = cmd {
                if ok {
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.steps += 1;
                        if let Some(at) = chat.pending_at.take() {
                            chat.ran.insert(at);
                            chat.last_ran = Some(at);
                        }
                    }
                    self.ai_run(a, c);
                } else if let Some(chat) = self.chats.get_mut(&id) {
                    chat.msgs.push(Msg { role: Role::Output, text: format!("The user skipped `{c}`; do not run it. Suggest another way or finish.") });
                    self.ai_ask(a);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(line: &str) -> std::process::Command {
        let mut c = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("sh") };
        c.arg(if cfg!(windows) { "/C" } else { "-c" }).arg(line);
        c
    }

    #[test]
    fn a_program_runs_to_its_end_or_until_stop() {
        // to its end: the output comes back
        let out = run_stoppable(shell("echo hello"), String::new(), &AtomicBool::new(false)).unwrap().expect("not stopped");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
        // stopped: it does not wait for the program's own end
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            s.store(true, Ordering::Relaxed);
        });
        let t0 = Instant::now();
        let slow = if cfg!(windows) { "ping -n 8 127.0.0.1" } else { "sleep 7" };
        assert!(run_stoppable(shell(slow), String::new(), &stop).unwrap().is_none());
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
    }

    #[test]
    fn a_command_is_over_when_the_shell_prompt_is_back() {
        let ms = Duration::from_millis;
        // started from a recognised shell prompt
        assert_eq!(watch_step(ms(2000), ms(500), true, true), Watch::Wait, "too early to tell");
        assert_eq!(watch_step(ms(2000), ms(3000), true, true), Watch::Done);
        assert_eq!(watch_step(ms(200), ms(3000), true, true), Watch::Wait, "output still coming");
        // quiet, but the program has not ended (tar, a [y/N] question): never "done"
        assert_eq!(watch_step(ms(5000), ms(6000), true, false), Watch::Wait);
        assert_eq!(watch_step(ms(5000), ms(91_000), true, false), Watch::Stuck);
    }

    #[test]
    fn without_a_recognisable_prompt_quiet_output_has_to_do() {
        let ms = Duration::from_millis;
        assert_eq!(watch_step(ms(2000), ms(3000), false, false), Watch::Done);
        assert_eq!(watch_step(ms(200), ms(3000), false, false), Watch::Wait);
        assert_eq!(watch_step(ms(200), ms(91_000), false, false), Watch::Stuck, "still writing after the limit");
    }

    #[test]
    fn finds_code_blocks() {
        let t = "Check the disk:\n```bash\ndf -h\n```\nthen\n```\ndu -sh /var/* | sort -h\n```";
        assert_eq!(code_blocks(t), vec!["df -h".to_string(), "du -sh /var/* | sort -h".to_string()]);
    }
    /// A one-shot fake OpenAI-compatible server (like llama.cpp's) answering one request.
    #[test]
    fn talks_to_openai_compatible_api() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 65536];
            let mut got = Vec::new();
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len: usize = text.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if got.len() >= i + 4 + len {
                        break;
                    }
                }
            }
            let body = r#"{"choices":[{"message":{"role":"assistant","content":"Run this:\n```bash\ndf -h\n```"}}]}"#;
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            s.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&got).to_string()
        });
        let cfg = Config { provider: "openai".into(), base_url: format!("http://127.0.0.1:{port}/v1"), model: "local".into(), api_key: "k".into(), claude_cmd: String::new() };
        let out = complete(&cfg, "sys", &[Msg { role: Role::User, text: "disk?".into() }], &AtomicBool::new(false)).unwrap();
        assert_eq!(code_blocks(&out), vec!["df -h".to_string()]);
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /v1/chat/completions"));
        assert!(req.contains("Bearer k"));
    }

    #[test]
    fn alternating_turns() {
        let m = vec![
            Msg { role: Role::User, text: "a".into() },
            Msg { role: Role::Assistant, text: "b".into() },
            Msg { role: Role::Output, text: "c".into() },
            Msg { role: Role::Error, text: "x".into() },
            Msg { role: Role::User, text: "d".into() },
        ];
        let t = turns(&m);
        assert_eq!(t.len(), 3);
        assert_eq!(t[2].1, "c\n\nd");
    }
}

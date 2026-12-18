//! Saved sessions ("bookmarks") and how each kind is started on this computer.

use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Ssh,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    Shell,
    File,
    Browser,
    Wsl,
}

impl Kind {
    /// Every kind (the tests go through them).
    #[cfg(test)]
    pub const ALL: [Kind; 9] = [
        Kind::Ssh,
        Kind::Rdp,
        Kind::Vnc,
        Kind::Ftp,
        Kind::Sftp,
        Kind::Shell,
        Kind::File,
        Kind::Browser,
        Kind::Wsl,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Kind::Ssh => "SSH",
            Kind::Rdp => "RDP",
            Kind::Vnc => "VNC",
            Kind::Ftp => "FTP",
            Kind::Sftp => "SFTP",
            Kind::Shell => "Shell",
            Kind::File => "File",
            Kind::Browser => "Browser",
            Kind::Wsl => "WSL",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Ssh => "🔐",
            Kind::Rdp => "🖥",
            Kind::Vnc => "🖵",
            Kind::Ftp => "📂",
            Kind::Sftp => "🗄",
            Kind::Shell => "💻",
            Kind::File => "📄",
            Kind::Browser => "🌐",
            Kind::Wsl => "🐧",
        }
    }
    /// Short label and base color for the type badge in the session tree.
    pub fn badge(self) -> (&'static str, [u8; 3]) {
        const GREEN: [u8; 3] = [95, 210, 138];
        const ORANGE: [u8; 3] = [255, 169, 77];
        const BLUE: [u8; 3] = [111, 176, 255];
        const YELLOW: [u8; 3] = [240, 181, 74];
        const TEAL: [u8; 3] = [61, 201, 176];
        match self {
            Kind::Ssh => ("SSH", GREEN),
            Kind::Sftp => ("SFTP", GREEN),
            Kind::Wsl => ("WSL", ORANGE),
            Kind::Shell => ("SH", ORANGE),
            Kind::Rdp => ("RDP", BLUE),
            Kind::Vnc => ("VNC", BLUE),
            Kind::Ftp => ("FTP", YELLOW),
            Kind::File => ("FILE", YELLOW),
            Kind::Browser => ("WEB", TEAL),
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Kind::Ssh | Kind::Sftp => 22,
            Kind::Rdp => 3389,
            Kind::Vnc => 5900,
            Kind::Ftp => 21,
            _ => 0,
        }
    }
    pub fn needs_host(self) -> bool {
        matches!(self, Kind::Ssh | Kind::Rdp | Kind::Vnc | Kind::Ftp | Kind::Sftp)
    }
    /// Files can be transferred with it (an SSH session is reached by SFTP).
    pub fn serves_files(self) -> bool {
        matches!(self, Kind::Ssh | Kind::Ftp | Kind::Sftp)
    }
    /// It logs in with a user name and a password the vault can keep.
    pub fn saves_password(self) -> bool {
        matches!(self, Kind::Ssh | Kind::Ftp | Kind::Sftp)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Session {
    pub name: String,
    /// Folder path inside the session tree, parts separated by '/'.
    pub folder: String,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub user: String,
    // SSH
    pub x11: bool,
    pub compression: bool,
    pub command: String,
    pub keep_open: bool,
    pub private_key: String,
    pub jump_host: String,
    pub sftp_browser: bool,
    /// Start bash on the server so that it tells the app its folder after every command (shown in
    /// the status bar) and prompts with a short "$ " (see `shell_setup`).
    pub show_dir: bool,
    // Shell / WSL
    pub shell: String,
    pub startup: String,
    pub workdir: String,
    // File / Browser
    pub path: String,
    // RDP / VNC
    pub resolution: String,
    pub view_only: bool,
    pub extra: String,
    /// RDP: start the outside program (mstsc / xfreerdp) instead of the tab in the app.
    pub rdp_external: bool,
    // FTP / SFTP
    pub passive: bool,
    pub remote_dir: String,
    /// FTP only: "auto" (TLS when the server offers it), "plain", "explicit" or "implicit" (FTPS).
    pub ftp_security: String,
    pub anonymous: bool,
    /// Folder shown on the local side of the file tab (empty = home folder).
    pub local_dir: String,
    /// Simultaneous transfers / connections to this server (0 = the setting).
    pub max_transfers: u32,
    pub max_connections: u32,
    /// Accept TLS certificates the system does not trust (self-signed).
    pub accept_any_cert: bool,
    /// Jobs strictly one after another instead of deleting and transferring at the same time.
    pub jobs_one_by_one: bool,
    // Terminal
    pub font_size: f32,
    pub term_type: String,
    pub cursor: String,
    // Bookmark
    pub comment: String,
    pub tab_color: Option<[u8; 3]>,
    pub start_in: String,
    pub lock_title: bool,
    /// Name of saved credentials (user + password from the vault) to log in with.
    pub credential: String,
    /// The id of the team this session was taken over from (empty: the person's own). Such a
    /// session is replaced at every sync and cannot be changed here.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub team: String,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            name: String::new(),
            folder: String::new(),
            kind: Kind::Ssh,
            host: String::new(),
            port: 22,
            user: String::new(),
            x11: true,
            compression: true,
            command: String::new(),
            keep_open: false,
            private_key: String::new(),
            jump_host: String::new(),
            sftp_browser: true,
            show_dir: true,
            shell: String::new(),
            startup: String::new(),
            workdir: String::new(),
            path: String::new(),
            resolution: "Fit to terminal".into(),
            view_only: false,
            extra: String::new(),
            rdp_external: false,
            passive: true,
            remote_dir: String::new(),
            ftp_security: "auto".into(),
            anonymous: false,
            local_dir: String::new(),
            max_transfers: 0,
            max_connections: 0,
            accept_any_cert: false,
            jobs_one_by_one: false,
            font_size: 0.0,
            term_type: "xterm-256color".into(),
            cursor: "Block".into(),
            comment: String::new(),
            tab_color: None,
            start_in: "Normal tab".into(),
            lock_title: false,
            credential: String::new(),
            team: String::new(),
        }
    }
}

/// How a session is shown once started.
pub enum Launch {
    /// A program in a terminal tab.
    Terminal { program: String, args: Vec<String> },
    /// A remote file browser tab.
    Files,
    /// The server's screen in an app tab (RDP).
    Rdp,
    /// Hand it to the desktop (files, folders, web addresses).
    Desktop(String),
}

/// Whether a program can be found on PATH.
pub fn which(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) { vec![".exe".into(), ".cmd".into(), ".bat".into(), String::new()] } else { vec![String::new()] };
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let p = dir.join(format!("{program}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn first_available(cands: &[&str]) -> String {
    cands.iter().find(|c| which(c).is_some()).unwrap_or(&cands[0]).to_string()
}

/// The local terminals offered for a new tab, each as a session to open: on Windows PowerShell,
/// cmd and every installed WSL system (`wsl`); elsewhere the login shell (`login_shell`, from
/// $SHELL) and the other shells that are installed. `has` tells whether a program is installed.
pub fn local_shells(windows: bool, has: &dyn Fn(&str) -> bool, wsl: &[String], login_shell: &str) -> Vec<Session> {
    let shell = |name: &str, command: &str| Session { kind: Kind::Shell, name: name.to_string(), shell: command.to_string(), ..Default::default() };
    let mut out = Vec::new();
    if windows {
        if has("pwsh") {
            out.push(shell("PowerShell", "pwsh.exe -NoLogo"));
            out.push(shell("Windows PowerShell", "powershell.exe -NoLogo"));
        } else {
            out.push(shell("PowerShell", "powershell.exe -NoLogo"));
        }
        out.push(shell("cmd", "cmd.exe"));
        for d in wsl {
            out.push(Session { kind: Kind::Wsl, name: format!("WSL: {d}"), shell: d.clone(), ..Default::default() });
        }
    } else {
        let name_of = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let login = if login_shell.trim().is_empty() { "/bin/sh" } else { login_shell.trim() };
        out.push(shell(&name_of(login), &format!("{login} -l")));
        for other in ["bash", "zsh", "fish"] {
            if other != name_of(login) && has(other) {
                out.push(shell(other, &format!("{other} -l")));
            }
        }
    }
    out
}

/// The names of the installed WSL systems from what `wsl.exe --list --quiet` prints (UTF-16).
pub fn wsl_names(output: &[u8]) -> Vec<String> {
    let units: Vec<u16> = output.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units).lines().map(|l| l.trim().trim_matches(char::from(0)).to_string()).filter(|l| !l.is_empty()).collect()
}

/// The installed WSL systems, asked once in the background: empty until the answer is there,
/// and on other systems than Windows.
pub fn wsl_systems() -> Vec<String> {
    static FOUND: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Vec<String>>>> = std::sync::OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        if cfg!(windows) {
            let into = found.clone();
            let _ = std::thread::Builder::new().name("wsl-list".into()).spawn(move || {
                let mut cmd = std::process::Command::new("wsl.exe");
                cmd.args(["--list", "--quiet"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000); // no console window
                }
                if let Ok(out) = cmd.output() {
                    if out.status.success() {
                        *into.lock().unwrap() = wsl_names(&out.stdout);
                    }
                }
            });
        }
        found
    });
    found.lock().unwrap().clone()
}

pub fn default_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        if which("pwsh").is_some() {
            ("pwsh.exe".into(), vec!["-NoLogo".into()])
        } else {
            ("powershell.exe".into(), vec!["-NoLogo".into()])
        }
    } else {
        let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
        (sh, vec!["-l".into()])
    }
}

pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

/// The filter chips above the session list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    All,
    Ssh,
    /// File transfer: SFTP, FTP, FTPS and SSH sessions with a file view.
    Files,
    /// FTP and FTPS.
    Ftp,
    /// SFTP sessions only.
    Sftp,
}

impl Chip {
    pub const ALL: [Chip; 5] = [Chip::All, Chip::Ssh, Chip::Files, Chip::Ftp, Chip::Sftp];
    pub fn shows(self, s: &Session) -> bool {
        match self {
            Chip::All => true,
            Chip::Ssh => s.kind == Kind::Ssh,
            Chip::Files => matches!(s.kind, Kind::Sftp | Kind::Ftp) || (s.kind == Kind::Ssh && s.sftp_browser),
            Chip::Ftp => s.kind == Kind::Ftp,
            Chip::Sftp => s.kind == Kind::Sftp,
        }
    }
    /// Stored in the settings (English).
    pub fn setting(self) -> &'static str {
        match self {
            Chip::All => "all",
            Chip::Ssh => "ssh",
            Chip::Files => "files",
            Chip::Ftp => "ftp",
            Chip::Sftp => "sftp",
        }
    }
    pub fn from_setting(v: &str) -> Chip {
        Chip::ALL.into_iter().find(|c| c.setting() == v).unwrap_or(Chip::All)
    }
}

/// What the session list shows: the search text and the chosen chip together.
#[derive(Clone, Debug)]
pub struct ListFilter {
    pub text: String,
    pub chip: Chip,
}

impl ListFilter {
    pub fn shows(&self, s: &Session) -> bool {
        self.chip.shows(s) && s.matches(&self.text)
    }
    /// Anything filtered at all (folders then open by themselves and hide when empty).
    pub fn active(&self) -> bool {
        !self.text.trim().is_empty() || self.chip != Chip::All
    }
}

impl Session {
    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        match self.kind {
            Kind::Shell => "Local terminal".into(),
            Kind::File | Kind::Browser => self.path.clone(),
            _ if !self.user.is_empty() => format!("{}@{}", self.user, self.host),
            _ => self.host.clone(),
        }
    }

    pub fn target(&self) -> String {
        if self.user.is_empty() { self.host.clone() } else { format!("{}@{}", self.user, self.host) }
    }

    /// Search text for the session filter.
    pub fn matches(&self, filter: &str) -> bool {
        // no filter is the usual case and runs for every session, every frame: no work then
        if filter.is_empty() {
            return true;
        }
        let f = filter.to_lowercase();
        self.display_name().to_lowercase().contains(&f)
            || self.host.to_lowercase().contains(&f)
            || self.user.to_lowercase().contains(&f)
            || self.comment.to_lowercase().contains(&f)
    }

    /// Badge of the session list: like the kind's, but "FTPS" for FTP with required TLS.
    pub fn badge(&self) -> (&'static str, [u8; 3]) {
        let (label, rgb) = self.kind.badge();
        if self.kind == Kind::Ftp && matches!(self.ftp_security.as_str(), "explicit" | "implicit") { ("FTPS", rgb) } else { (label, rgb) }
    }

    pub fn key_path(&self) -> String {
        let k = self.private_key.trim().trim_matches('"').trim_matches('\'').trim();
        if let Some(rest) = k.strip_prefix("~/").or_else(|| k.strip_prefix("~\\")) {
            if let Some(h) = dirs::home_dir() {
                return h.join(rest).display().to_string();
            }
        }
        k.to_string()
    }

    pub fn launch(&self, keepalive: bool, default_user: &str) -> Result<Launch, String> {
        let user = if self.user.is_empty() { default_user.to_string() } else { self.user.clone() };
        let target = if user.is_empty() { self.host.clone() } else { format!("{user}@{}", self.host) };
        if self.kind.needs_host() && self.host.trim().is_empty() {
            return Err(t("kind.err.no_host").into());
        }
        let l = match self.kind {
            Kind::Ssh => {
                let mut a: Vec<String> = Vec::new();
                if self.port != 22 && self.port != 0 {
                    a.extend(["-p".into(), self.port.to_string()]);
                }
                if self.x11 && cfg!(unix) && std::env::var_os("DISPLAY").is_some() {
                    a.push("-X".into());
                }
                if self.compression {
                    a.push("-C".into());
                }
                let key = self.key_path();
                if !key.is_empty() {
                    if !std::path::Path::new(&key).is_file() {
                        return Err(tf("kind.err.key_missing", &[("path", &key)]));
                    }
                    // PuTTY keys are converted, keys others may read get a protected copy.
                    let usable = crate::keys::prepare(&key)?;
                    a.extend(["-i".into(), usable, "-o".into(), "IdentitiesOnly=yes".into()]);
                }
                if !self.jump_host.trim().is_empty() {
                    a.extend(["-J".into(), self.jump_host.trim().into()]);
                }
                if keepalive {
                    a.extend(["-o".into(), "ServerAliveInterval=60".into()]);
                }
                a.push(target);
                if !self.command.trim().is_empty() {
                    a.push("-t".into());
                    let cmd = if self.keep_open { format!("{}; exec $SHELL -l", self.command.trim()) } else { self.command.trim().to_string() };
                    a.push(cmd);
                } else if self.show_dir {
                    a.push("-t".into());
                    a.push(shell_setup());
                }
                Launch::Terminal { program: "ssh".into(), args: a }
            }
            Kind::Rdp if !self.rdp_external => Launch::Rdp,
            Kind::Rdp => {
                let prog = first_available(&["xfreerdp3", "xfreerdp", "wlfreerdp", "mstsc"]);
                let mut a = Vec::new();
                if prog == "mstsc" {
                    a.push(format!("/v:{}:{}", self.host, self.port));
                } else {
                    a.push(format!("/v:{}:{}", self.host, self.port));
                    if !user.is_empty() {
                        a.push(format!("/u:{user}"));
                    }
                    if self.resolution == "Fit to terminal" || self.resolution.is_empty() {
                        a.push("/dynamic-resolution".into());
                    } else {
                        a.push(format!("/size:{}", self.resolution));
                    }
                    a.push("+clipboard".into());
                }
                a.extend(split_args(&self.extra));
                Launch::Terminal { program: prog, args: a }
            }
            Kind::Vnc => {
                let prog = first_available(&["vncviewer", "xtigervncviewer", "gvncviewer", "remmina"]);
                let mut a = Vec::new();
                if self.view_only && prog.contains("vncviewer") {
                    a.push("-ViewOnly".into());
                }
                a.push(format!("{}::{}", self.host, self.port));
                a.extend(split_args(&self.extra));
                Launch::Terminal { program: prog, args: a }
            }
            Kind::Shell => {
                if self.shell.trim().is_empty() {
                    let (p, a) = default_shell();
                    Launch::Terminal { program: p, args: a }
                } else {
                    let mut parts = split_args(&self.shell);
                    let p = parts.remove(0);
                    Launch::Terminal { program: p, args: parts }
                }
            }
            Kind::Wsl => {
                if !cfg!(windows) {
                    return Err(t("kind.err.wsl_windows_only").into());
                }
                let mut a = Vec::new();
                if !self.shell.trim().is_empty() {
                    a.extend(["-d".into(), self.shell.trim().into()]);
                }
                Launch::Terminal { program: "wsl.exe".into(), args: a }
            }
            Kind::Ftp | Kind::Sftp => Launch::Files,
            Kind::File | Kind::Browser => {
                if self.path.trim().is_empty() {
                    return Err(t("kind.err.no_path").into());
                }
                Launch::Desktop(self.path.trim().to_string())
            }
        };
        Ok(l)
    }
}

/// Open a file, folder or address with the desktop's default program.
pub fn open_with_desktop(target: &str) -> Result<(), String> {
    let r = if cfg!(windows) {
        crate::console::quiet(std::process::Command::new("cmd").args(["/C", "start", "", target])).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(target).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(target).spawn()
    };
    r.map(|_| ()).map_err(|e| tf("kind.err.open_failed", &[("target", &target), ("error", &e)]))

}

/// "user@host[:port]" as typed into the quick-connect field: (user, host, port).
pub fn quick_target(text: &str) -> (String, String, u16) {
    let (user, rest) = match text.split_once('@') {
        Some((u, r)) => (u.to_string(), r),
        None => (String::new(), text),
    };
    // "[v6]" or "[v6]:port"; a bare IPv6 address has several colons and no port
    if let Some((v6, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        return (user, v6.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(22));
    }
    match rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') && p.parse::<u16>().is_ok() => (user, h.to_string(), p.parse().unwrap()),
        _ => (user, rest.to_string(), 22),
    }
}

/// Hosts from an OpenSSH client configuration (~/.ssh/config).
pub fn import_ssh_config(text: &str) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    let mut cur: Option<Session> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut it = t.splitn(2, |c: char| c.is_whitespace() || c == '=');
        let key = it.next().unwrap_or("").to_lowercase();
        let val = it.next().unwrap_or("").trim().trim_matches('"').to_string();
        match key.as_str() {
            "host" => {
                if let Some(s) = cur.take() {
                    out.push(s);
                }
                if val.contains('*') || val.contains('?') {
                    continue;
                }
                let name = val.split_whitespace().next().unwrap_or("").to_string();
                cur = Some(Session { name: name.clone(), host: name, folder: "ssh config".into(), ..Default::default() });
            }
            "hostname" => {
                if let Some(s) = cur.as_mut() {
                    s.host = val
                }
            }
            "user" => {
                if let Some(s) = cur.as_mut() {
                    s.user = val
                }
            }
            "port" => {
                if let Some(s) = cur.as_mut() {
                    s.port = val.parse().unwrap_or(22)
                }
            }
            "identityfile" => {
                if let Some(s) = cur.as_mut() {
                    s.private_key = val
                }
            }
            "proxyjump" => {
                if let Some(s) = cur.as_mut() {
                    s.jump_host = val
                }
            }
            _ => {}
        }
    }
    if let Some(s) = cur.take() {
        out.push(s);
    }
    out
}

/// The window title a shell started by `shell_setup` sends after every command: the rest is its folder.
pub const DIR_TITLE: &str = "osulzer-dir:";

/// What bash reads instead of the person's start files: those first, as a login shell would, then
/// a short "$ " prompt and the folder told to the app (as a title starting with `DIR_TITLE`) before
/// every prompt. It deletes itself.
const SHELL_RC: &str = r#"[ -f /etc/profile ] && . /etc/profile
if [ -f ~/.bash_profile ]; then . ~/.bash_profile
elif [ -f ~/.bash_login ]; then . ~/.bash_login
elif [ -f ~/.profile ]; then . ~/.profile
elif [ -f ~/.bashrc ]; then . ~/.bashrc
fi
rm -f "$OSULZER_RC"; unset OSULZER_RC
__osulzer_dir() { local d=$PWD; case $d in "$HOME"|"$HOME"/*) d="~${d#"$HOME"}";; esac; printf '\033]2;osulzer-dir:%s\007' "$d"; }
PROMPT_COMMAND="__osulzer_dir${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
PS1='\$ '
"#;

/// The command ssh runs on the server for an SSH session with `show_dir`: when the person's
/// login shell is bash, bash with `SHELL_RC`; otherwise, or when that cannot be set up (no
/// mktemp or base64), their login shell as usual. Written for any login shell (sh, bash, zsh, fish,
/// csh): one `exec sh -c '...'` without single quotes or backslashes inside, the start file in base64.
pub fn shell_setup() -> String {
    use base64::Engine as _;
    let rc = base64::engine::general_purpose::STANDARD.encode(SHELL_RC);
    format!(
        "exec sh -c 'case \"${{SHELL##*/}}\" in bash) f=$(mktemp 2>/dev/null) && if echo {rc} | base64 -d > \"$f\" 2>/dev/null; then export OSULZER_RC=\"$f\"; exec bash --rcfile \"$f\" -i; fi; rm -f \"$f\";; esac; exec \"${{SHELL:-/bin/sh}}\" -l'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_args(s: &Session) -> Vec<String> {
        match s.launch(false, "") {
            Ok(Launch::Terminal { args, .. }) => args,
            _ => panic!("no terminal launch"),
        }
    }

    #[test]
    fn an_ssh_session_starts_the_shell_that_tells_its_folder_unless_it_has_a_command() {
        let mut s = Session { host: "srv".into(), user: "u".into(), ..Default::default() };
        let args = ssh_args(&s);
        assert_eq!(&args[args.len() - 3..], &["u@srv".to_string(), "-t".into(), shell_setup()]);
        s.show_dir = false;
        assert_eq!(ssh_args(&s).last().map(String::as_str), Some("u@srv"));
        s.show_dir = true;
        s.command = "htop".into();
        assert_eq!(ssh_args(&s).last().map(String::as_str), Some("htop"));
    }

    #[test]
    fn the_shell_setup_survives_any_login_shell_and_carries_the_start_file() {
        use base64::Engine as _;
        let cmd = shell_setup();
        // one single-quoted sh -c: nothing inside that a login shell (fish, csh) would read
        assert!(cmd.starts_with("exec sh -c '") && cmd.ends_with('\''));
        assert_eq!(cmd.matches('\'').count(), 2);
        assert!(!cmd.contains('\\'));
        let b64 = cmd.split("echo ").nth(1).and_then(|r| r.split(' ').next()).unwrap();
        let rc = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(String::from_utf8(rc).unwrap(), SHELL_RC);
        assert!(SHELL_RC.contains(DIR_TITLE));
    }

    #[test]
    fn quick_connect_reads_user_host_and_port() {
        assert_eq!(quick_target("root@srv:2222"), ("root".into(), "srv".into(), 2222));
        assert_eq!(quick_target("srv"), (String::new(), "srv".into(), 22));
        assert_eq!(quick_target("srv:notaport"), (String::new(), "srv:notaport".into(), 22));
    }

    #[test]
    fn quick_connect_keeps_an_ipv6_address_whole() {
        assert_eq!(quick_target("fe80::1"), (String::new(), "fe80::1".into(), 22));
        assert_eq!(quick_target("root@2001:db8::22"), ("root".into(), "2001:db8::22".into(), 22));
        assert_eq!(quick_target("root@[2001:db8::1]:2222"), ("root".into(), "2001:db8::1".into(), 2222));
        assert_eq!(quick_target("[::1]"), (String::new(), "::1".into(), 22));
    }

    #[test]
    fn an_rdp_session_opens_in_the_app_by_default() {
        let s = Session { kind: Kind::Rdp, host: "srv".into(), port: 3389, ..Default::default() };
        assert!(matches!(s.launch(false, ""), Ok(Launch::Rdp)));
    }

    #[test]
    fn the_outside_program_is_still_a_choice() {
        let s = Session { kind: Kind::Rdp, host: "srv".into(), port: 3389, rdp_external: true, ..Default::default() };
        assert!(matches!(s.launch(false, ""), Ok(Launch::Terminal { .. })));
    }

    #[test]
    fn old_saved_sessions_open_in_the_app() {
        let s: Session = serde_json::from_str(r#"{"name":"x","kind":"Rdp","host":"srv","port":3389}"#).unwrap();
        assert!(!s.rdp_external);
    }

    #[test]
    fn filter_chips_pick_the_right_sessions() {
        let s = |kind: Kind, f: &dyn Fn(&mut Session)| {
            let mut x = Session { kind, name: format!("{kind:?}"), ..Default::default() };
            f(&mut x);
            x
        };
        let ssh_files = s(Kind::Ssh, &|_| {});
        let ssh_plain = s(Kind::Ssh, &|x| x.sftp_browser = false);
        let sftp = s(Kind::Sftp, &|_| {});
        let ftp = s(Kind::Ftp, &|_| {});
        let ftps = s(Kind::Ftp, &|x| x.ftp_security = "explicit".into());
        let wsl = s(Kind::Wsl, &|_| {});
        let all = [&ssh_files, &ssh_plain, &sftp, &ftp, &ftps, &wsl];
        let shown = |chip: Chip| all.iter().filter(|x| chip.shows(x)).count();
        assert_eq!(shown(Chip::All), 6);
        assert_eq!(shown(Chip::Ssh), 2);
        assert_eq!(shown(Chip::Files), 4); // SSH with file view, SFTP, FTP, FTPS
        assert!(Chip::Files.shows(&ssh_files) && !Chip::Files.shows(&ssh_plain));
        assert_eq!(shown(Chip::Ftp), 2);
        assert_eq!(shown(Chip::Sftp), 1);
        // with a search text
        let f = ListFilter { text: "sftp".into(), chip: Chip::Files };
        assert!(f.shows(&sftp) && !f.shows(&ftp) && f.active());
        assert!(!ListFilter { text: String::new(), chip: Chip::All }.active());
        assert_eq!(Chip::from_setting("files"), Chip::Files);
        assert_eq!(Chip::from_setting("bogus"), Chip::All);
        assert_eq!(Chip::Files.setting(), "files");
    }

    #[test]
    fn what_a_connection_type_can_do_is_said_in_one_place() {
        let all = [Kind::Ssh, Kind::Rdp, Kind::Vnc, Kind::Ftp, Kind::Sftp, Kind::Shell, Kind::Wsl, Kind::File, Kind::Browser];
        let which = |f: fn(Kind) -> bool| all.iter().copied().filter(|k| f(*k)).collect::<Vec<_>>();
        assert_eq!(which(Kind::serves_files), [Kind::Ssh, Kind::Ftp, Kind::Sftp]);
        assert_eq!(which(Kind::saves_password), [Kind::Ssh, Kind::Ftp, Kind::Sftp]);
        assert_eq!(which(Kind::needs_host), [Kind::Ssh, Kind::Rdp, Kind::Vnc, Kind::Ftp, Kind::Sftp]);
    }

    #[test]
    fn badge_labels() {
        assert_eq!(Kind::Ssh.badge().0, "SSH");
        assert_eq!(Kind::Wsl.badge().0, "WSL");
        assert_eq!(Kind::Browser.badge().0, "WEB");
    }
    #[test]
    fn windows_offers_its_shells_and_every_wsl_system() {
        let has = |p: &str| p == "pwsh";
        let list = local_shells(true, &has, &["Ubuntu".to_string(), "Debian".to_string()], "");
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["PowerShell", "Windows PowerShell", "cmd", "WSL: Ubuntu", "WSL: Debian"]);
        assert_eq!((list[0].kind, list[0].shell.as_str()), (Kind::Shell, "pwsh.exe -NoLogo"));
        assert_eq!(list[2].shell, "cmd.exe");
        assert_eq!((list[3].kind, list[3].shell.as_str()), (Kind::Wsl, "Ubuntu"));
        // without PowerShell 7 the one that comes with Windows is simply "PowerShell"
        let list = local_shells(true, &|_| false, &[], "");
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["PowerShell", "cmd"]);
        assert_eq!(list[0].shell, "powershell.exe -NoLogo");
    }

    #[test]
    fn other_systems_offer_the_login_shell_and_the_other_installed_ones() {
        let has = |p: &str| p == "bash" || p == "fish";
        let list = local_shells(false, &has, &[], "/usr/bin/zsh");
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["zsh", "bash", "fish"]);
        assert_eq!(list[0].shell, "/usr/bin/zsh -l");
        // the login shell is not listed twice
        let list = local_shells(false, &has, &[], "/bin/bash");
        assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["bash", "fish"]);
    }

    #[test]
    fn the_list_of_wsl_systems_is_read_from_what_wsl_prints() {
        // wsl.exe prints UTF-16, with a line end after each name
        let bytes: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\n\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(wsl_names(&bytes), ["Ubuntu", "docker-desktop"]);
        assert!(wsl_names(&[]).is_empty());
    }

    #[test]
    fn key_with_spaces_stays_one_argument() {
        let dir = std::env::temp_dir().join("osulzer-connect key test");
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("my key");
        std::fs::write(&key, "x").unwrap();
        let s = Session { host: "kundenserver".into(), private_key: format!("\"{}\" ", key.display()), ..Default::default() };
        match s.launch(false, "").unwrap() {
            Launch::Terminal { args, .. } => {
                let i = args.iter().position(|a| a == "-i").unwrap();
                // One argument, pointing at the key (or its protected copy) with the same content.
                assert_eq!(std::fs::read_to_string(&args[i + 1]).unwrap(), "x");
            }
            _ => panic!("expected a terminal"),
        }
        let missing = Session { host: "h".into(), private_key: "/no/such key".into(), ..Default::default() };
        assert!(missing.launch(false, "").is_err());
    }
    #[test]
    fn args() {
        assert_eq!(split_args("a 'b c' \"d\""), vec!["a", "b c", "d"]);
    }
}

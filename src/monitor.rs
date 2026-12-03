//! Remote monitoring: while an SSH tab is open, a background SSH connection reads the
//! server's load every 1.2 s (/proc/stat, /proc/meminfo, /proc/net/dev, /proc/loadavg,
//! /proc/uptime, /proc/sys/fs/file-nr, hostname, who, df, TCP connections) and a small
//! status bar under the terminal shows it.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, RichText, Vec2};

use crate::sshlogin::{Login, Reply, ssh_login};
use crate::i18n::{Lang, fmt_decimal, t, tf, tf_in};

/// How often the server's load is read.
pub const INTERVAL_MS: u64 = 1200;
/// Height of the status bar under the terminal.
pub const BAR_HEIGHT: f32 = 24.0;

const CMD: &str = "LC_ALL=C; export LC_ALL; \
echo '==> stat'; head -n 1 /proc/stat; \
echo '==> meminfo'; cat /proc/meminfo; \
echo '==> netdev'; cat /proc/net/dev; \
echo '==> loadavg'; cat /proc/loadavg; \
echo '==> uptime'; cat /proc/uptime; \
echo '==> filenr'; cat /proc/sys/fs/file-nr; \
echo '==> hostname'; cat /proc/sys/kernel/hostname 2>/dev/null || hostname; \
echo '==> version'; cat /proc/version; \
echo '==> who'; who 2>/dev/null | wc -l; \
echo '==> df'; df -P / 2>/dev/null | tail -n 1; \
echo '==> tcp'; cat /proc/net/tcp /proc/net/tcp6 2>/dev/null | awk '$4==\"01\"' | wc -l; \
echo '==> dfall'; df -P -x tmpfs -x devtmpfs -x squashfs -x overlay -x efivarfs 2>/dev/null | tail -n +2; \
echo '==> nproc'; nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo; \
echo '==> end'";

#[derive(Clone, Default, Debug)]
pub struct Stats {
    pub host: String,
    pub os: String,
    pub cpu: f32,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_detail: String,
    pub disk_pct: f32,
    pub disk_detail: String,
    pub up_mbps: f64,
    pub down_mbps: f64,
    pub procs_active: u32,
    pub procs_total: u32,
    pub fds: u64,
    pub fds_max: u64,
    /// Uptime in English (remote-control answers and the terminal overview).
    pub uptime: String,
    pub uptime_secs: u64,
    pub users: u32,
    pub conns: u32,
    /// Load averages over 1, 5 and 15 minutes.
    pub load: [f32; 3],
    pub cpus: u32,
    /// Mounted file systems: (mount point, use %, used GB, size GB).
    pub disks: Vec<(String, f32, f64, f64)>,
    /// How many readings went into these figures (CPU and network need two).
    pub samples: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    Connecting,
    NeedPassword,
    Failed(String),
    Running,
}

struct Shared {
    state: State,
    stats: Option<Stats>,
}

pub struct Monitor {
    pub login: Login,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Counters {
    cpu: Option<(u64, u64)>,
    net: Option<(u64, u64, Instant)>,
    samples: u32,
}

fn sections(text: &str) -> std::collections::HashMap<String, Vec<String>> {
    let mut map = std::collections::HashMap::new();
    let mut cur = String::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("==> ") {
            cur = name.trim().to_string();
            map.entry(cur.clone()).or_insert_with(Vec::new);
        } else if !cur.is_empty() {
            map.entry(cur.clone()).or_insert_with(Vec::new).push(line.to_string());
        }
    }
    map
}

fn kb(lines: &[String], key: &str) -> Option<u64> {
    lines.iter().find(|l| l.starts_with(key)).and_then(|l| l[key.len()..].split_whitespace().next()).and_then(|v| v.parse().ok())
}

/// The uptime in English (remote-control answers and the terminal overview).
pub fn uptime_text(secs: u64) -> String {
    uptime_text_in(Lang::En, secs)
}

pub fn uptime_text_in(l: Lang, secs: u64) -> String {
    let d = secs / 86400;
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    if d > 0 {
        tf_in(l, "mon.uptime.days", &[("d", &d), ("h", &h)])
    } else if h > 0 {
        tf_in(l, "mon.uptime.hours", &[("h", &h), ("m", &m)])
    } else {
        tf_in(l, "mon.uptime.minutes", &[("m", &m), ("s", &(secs % 60))])
    }
}

fn distro(version: &str) -> String {
    let v = version.to_lowercase();
    for (k, name) in [("microsoft", "WSL"), ("ubun", "Ubuntu"), ("debian", "Debian"), ("red hat", "Red Hat"), ("red-hat", "Red Hat"), ("redhat", "Red Hat"), ("rasp", "Raspberry Pi"), ("suse", "SUSE"), ("cygwin", "Cygwin"), ("linux", "Linux")] {
        if v.contains(k) {
            return name.to_string();
        }
    }
    String::new()
}

/// Turn one round of command output into figures (rates use the previous round).
fn parse(text: &str, c: &mut Counters) -> Option<Stats> {
    let s = sections(text);
    if !s.contains_key("end") {
        return None;
    }
    let mut st = Stats::default();
    let first = |k: &str| s.get(k).and_then(|v| v.first().cloned()).unwrap_or_default();
    // CPU: busy share of the time since the previous reading.
    let cpu: Vec<u64> = first("stat").split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    if cpu.len() >= 4 {
        let total: u64 = cpu.iter().sum();
        let idle = cpu[3] + cpu.get(4).copied().unwrap_or(0);
        if let Some((pt, pi)) = c.cpu {
            let dt = total.saturating_sub(pt);
            let di = idle.saturating_sub(pi);
            if dt > 0 {
                st.cpu = (100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0) as f32;
            }
        }
        c.cpu = Some((total, idle));
    }
    // RAM: used = total - available (or free + buffers + cached on old kernels).
    if let Some(mem) = s.get("meminfo") {
        let total = kb(mem, "MemTotal:").unwrap_or(0);
        let avail = kb(mem, "MemAvailable:").unwrap_or_else(|| kb(mem, "MemFree:").unwrap_or(0) + kb(mem, "Buffers:").unwrap_or(0) + kb(mem, "Cached:").unwrap_or(0));
        st.ram_total_gb = total as f64 / 1048576.0;
        st.ram_used_gb = total.saturating_sub(avail) as f64 / 1048576.0;
        st.ram_detail = tf(
            "mon.ram_detail",
            &[
                ("total", &(total / 1024)),
                ("used", &(total.saturating_sub(avail) / 1024)),
                ("available", &(avail / 1024)),
                ("cached", &(kb(mem, "Cached:").unwrap_or(0) / 1024)),
                ("buffers", &(kb(mem, "Buffers:").unwrap_or(0) / 1024)),
            ],
        );
    }
    // Network: bytes in/out of every interface but loopback.
    if let Some(net) = s.get("netdev") {
        let (mut rx, mut tx) = (0u64, 0u64);
        for l in net {
            let Some((name, rest)) = l.split_once(':') else { continue };
            if name.trim() == "lo" {
                continue;
            }
            let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if f.len() >= 9 {
                rx += f[0];
                tx += f[8];
            }
        }
        let now = Instant::now();
        if let Some((prx, ptx, pt)) = c.net {
            let dt = now.duration_since(pt).as_secs_f64().max(0.001);
            st.down_mbps = rx.saturating_sub(prx) as f64 * 8.0 / 1e6 / dt;
            st.up_mbps = tx.saturating_sub(ptx) as f64 * 8.0 / 1e6 / dt;
        }
        c.net = Some((rx, tx, now));
    }
    if let Some((a, t)) = first("loadavg").split_whitespace().nth(3).and_then(|x| x.split_once('/')) {
        st.procs_active = a.parse().unwrap_or(0);
        st.procs_total = t.parse().unwrap_or(0);
    }
    let up: f64 = first("uptime").split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    st.uptime_secs = up as u64;
    st.uptime = uptime_text(up as u64);
    let fd: Vec<u64> = first("filenr").split_whitespace().filter_map(|x| x.parse().ok()).collect();
    st.fds = fd.first().copied().unwrap_or(0);
    st.fds_max = fd.get(2).copied().unwrap_or(0);
    st.host = first("hostname").trim().to_string();
    st.os = distro(&first("version"));
    st.users = first("who").trim().parse().unwrap_or(0);
    let df: Vec<String> = first("df").split_whitespace().map(|x| x.to_string()).collect();
    if df.len() >= 6 {
        st.disk_pct = df[4].trim_end_matches('%').parse().unwrap_or(0.0);
        let gb = |k: &str| k.parse::<f64>().map(|v| v / 1048576.0).unwrap_or(0.0);
        st.disk_detail = tf("mon.disk_detail", &[("device", &df[0]), ("mount", &df[5]), ("used", &fmt_decimal(gb(&df[2]), 1)), ("size", &fmt_decimal(gb(&df[1]), 1))]);
    }
    st.conns = first("tcp").trim().parse().unwrap_or(0);
    let la: Vec<f32> = first("loadavg").split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
    for (i, v) in la.iter().enumerate().take(3) {
        st.load[i] = *v;
    }
    st.cpus = first("nproc").trim().parse().unwrap_or(0);
    if let Some(lines) = s.get("dfall") {
        for l in lines {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 {
                continue;
            }
            let mount = f[5..].join(" ");
            if mount.starts_with("/snap") || mount.starts_with("/run") || mount.starts_with("/sys") || mount.starts_with("/proc") {
                continue;
            }
            let gb = |k: &str| k.parse::<f64>().map(|v| v / 1048576.0).unwrap_or(0.0);
            let pct = f[4].trim_end_matches('%').parse().unwrap_or(0.0);
            if !st.disks.iter().any(|d| d.0 == mount) {
                st.disks.push((mount, pct, gb(f[2]), gb(f[1])));
            }
        }
        st.disks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    }
    c.samples += 1;
    st.samples = c.samples;
    Some(st)
}

fn run(login: Login, shared: Arc<Mutex<Shared>>, stop: Arc<AtomicBool>, ctx: egui::Context) {
    let set = |state: State, stats: Option<Stats>| {
        let mut s = shared.lock().unwrap();
        s.state = state;
        if stats.is_some() {
            s.stats = stats;
        }
        drop(s);
        ctx.request_repaint();
    };
    while !stop.load(Ordering::Relaxed) {
        crate::dlog!("monitor", "{}:{} connecting as {:?} key={:?} password_known={}", login.host, login.port, login.user, login.key, login.password.is_some());
        set(State::Connecting, None);
        let sess = match ssh_login(&login) {
            Ok(s) => s,
            Err(Reply::NeedPassword) => {
                crate::dlog!("monitor", "{}: waiting for a password or key passphrase (typed at the terminal prompt)", login.host);
                return set(State::NeedPassword, None);
            }
            Err(Reply::Failed(e)) => {
                crate::dlog!("monitor", "{}: connection failed: {e}", login.host);
                set(State::Failed(e), None);
                // Try again later (the server may be rebooting).
                for _ in 0..100 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };
        sess.set_keepalive(true, 30);
        let mut counters = Counters::default();
        let mut failures = 0;
        while !stop.load(Ordering::Relaxed) {
            let started = Instant::now();
            let out = sess.channel_session().and_then(|mut ch| {
                ch.exec(CMD)?;
                let mut text = String::new();
                let _ = ch.read_to_string(&mut text);
                let _ = ch.wait_close();
                Ok(text)
            });
            match out {
                Ok(text) => {
                    failures = 0;
                    if let Some(st) = parse(&text, &mut counters) {
                        if st.samples <= 2 {
                            crate::dlog!("monitor", "{}: reading #{} ok: cpu {:.0}% ram {:.1}/{:.1} GB disks {:?}", login.host, st.samples, st.cpu, st.ram_used_gb, st.ram_total_gb, st.disks);
                        }
                        set(State::Running, Some(st));
                    } else {
                        crate::dlog!("monitor", "{}: unexpected answer: {}", login.host, crate::debuglog::visible(&text, 600));
                        set(State::Failed(t("mon.no_proc").into()), None);
                    }
                }
                Err(e) => {
                    failures += 1;
                    if failures > 3 {
                        crate::dlog!("monitor", "{}: stopped after repeated errors: {e}", login.host);
                        set(State::Failed(tf("mon.stopped", &[("error", &e)])), None);
                        break;
                    }
                }
            }
            let wait = Duration::from_millis(INTERVAL_MS).saturating_sub(started.elapsed());
            let until = Instant::now() + wait;
            while Instant::now() < until {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

impl Monitor {
    pub fn new(ctx: &egui::Context, login: Login) -> Self {
        let mut m = Monitor { login, shared: Arc::new(Mutex::new(Shared { state: State::Connecting, stats: None })), stop: Arc::new(AtomicBool::new(true)) };
        m.restart(ctx);
        m
    }

    /// A bar with fixed sample figures (for the --demo-monitor preview); no connection.
    pub fn demo() -> Self {
        let stats = Stats {
            host: "web01".into(),
            os: "Ubuntu".into(),
            cpu: 23.0,
            ram_used_gb: 3.81,
            ram_total_gb: 7.63,
            disk_pct: 45.0,
            up_mbps: 0.12,
            down_mbps: 1.48,
            procs_active: 2,
            procs_total: 345,
            fds: 1504,
            uptime: uptime_text(90061),
            uptime_secs: 90061,
            users: 2,
            conns: 7,
            load: [0.52, 0.40, 0.31],
            cpus: 4,
            disks: vec![("/var".into(), 93.0, 46.5, 50.0), ("/".into(), 45.0, 22.5, 50.0), ("/home".into(), 78.0, 390.0, 500.0)],
            samples: 2,
            ..Default::default()
        };
        let login = Login { host: "web01".into(), port: 22, user: String::new(), password: None, key: String::new() };
        Monitor { login, shared: Arc::new(Mutex::new(Shared { state: State::Running, stats: Some(stats) })), stop: Arc::new(AtomicBool::new(true)) }
    }

    pub fn restart(&mut self, ctx: &egui::Context) {
        self.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        // a state of its own: the thread being stopped may still write, but only to the old one
        let stats = self.shared.lock().unwrap().stats.clone();
        self.shared = Arc::new(Mutex::new(Shared { state: State::Connecting, stats }));
        let shared = self.shared.clone();
        let login = self.login.clone();
        let c = ctx.clone();
        std::thread::spawn(move || run(login, shared, stop, c));
    }

    pub fn state(&self) -> State {
        self.shared.lock().unwrap().state.clone()
    }

    pub fn stats(&self) -> Option<Stats> {
        self.shared.lock().unwrap().stats.clone()
    }

    /// The status bar under the SSH terminal.
    /// Returns true when the host name was clicked (to show the server overview again).
    pub fn bar(&self, ui: &mut egui::Ui, rect: Rect) -> bool {
        let mut host_clicked = false;
        let dark = ui.visuals().dark_mode;
        let bg = if dark { Color32::from_rgb(32, 34, 38) } else { Color32::from_rgb(232, 236, 242) };
        let fg = if dark { Color32::from_rgb(220, 222, 226) } else { Color32::from_rgb(30, 34, 40) };
        let weak = if dark { Color32::from_gray(140) } else { Color32::from_gray(110) };
        ui.painter().rect_filled(rect, 0.0, bg);
        ui.painter().line_segment([rect.left_top(), rect.right_top()], egui::Stroke::new(1.0, if dark { Color32::from_gray(60) } else { Color32::from_gray(200) }));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(6.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let ui = &mut child;
        ui.spacing_mut().item_spacing.x = 7.0;
        let small = |t: String, c: Color32| RichText::new(t).size(11.5).color(c);
        match (self.state(), self.stats()) {
            (State::Running, Some(s)) | (State::Connecting, Some(s)) => {
                let host = if s.os.is_empty() { s.host.clone() } else { format!("{} ({})", s.host, s.os) };
                let r = ui.add(egui::Label::new(small(format!("🖧 {host}"), fg)).sense(egui::Sense::click()));
                if r.on_hover_text(tf("mon.host_tip", &[("host", &s.host), ("os", &s.os)])).clicked() {
                    host_clicked = true;
                }
                gauge(ui, "CPU", s.cpu / 100.0, format!("{:.0}%", s.cpu), fg).on_hover_text(tf("mon.cpu_tip", &[("pct", &fmt_decimal(s.cpu as f64, 1))]));
                let ram = if s.ram_total_gb > 0.0 { (s.ram_used_gb / s.ram_total_gb) as f32 } else { 0.0 };
                gauge(ui, "RAM", ram, format!("{} GB / {} GB", fmt_decimal(s.ram_used_gb, 2), fmt_decimal(s.ram_total_gb, 2)), fg).on_hover_text(&s.ram_detail);
                gauge(ui, t("mon.disk"), s.disk_pct / 100.0, format!("{:.0}%", s.disk_pct), fg).on_hover_text(&s.disk_detail);
                ui.label(small(format!("⬆ {} Mb/s", fmt_decimal(s.up_mbps, 2)), fg)).on_hover_text(t("mon.net_up"));
                ui.label(small(format!("⬇ {} Mb/s", fmt_decimal(s.down_mbps, 2)), fg)).on_hover_text(t("mon.net_down"));
                ui.label(small(format!("⚙ {}/{}", s.procs_active, s.procs_total), fg)).on_hover_text(t("mon.procs_tip"));
                ui.label(small(format!("📂 {}", s.fds), fg)).on_hover_text(tf("mon.fds_tip", &[("n", &s.fds), ("max", &s.fds_max)]));
                ui.label(small(format!("⏱ {}", uptime_text_in(crate::i18n::lang(), s.uptime_secs)), fg)).on_hover_text(t("mon.uptime_tip"));
                ui.label(small(format!("👤 {}", s.users), fg)).on_hover_text(t("mon.users_tip"));
                ui.label(small(format!("🔗 {}", s.conns), fg)).on_hover_text(t("mon.conns_tip"));
            }
            (State::NeedPassword, _) => {
                ui.label(small(format!("📊 {}", t("mon.need_password")), weak));
            }
            (State::Failed(e), _) => {
                ui.label(small(format!("📊 {e}"), weak));
            }
            _ => {
                ui.spinner();
                ui.label(small(format!("📊 {}", tf("mon.connecting", &[("host", &self.login.host)])), weak));
            }
        }
        host_clicked
    }
}

/// A text bar of `width` blocks, like `██████░░░░`.
pub fn blocks(pct: f32, width: usize) -> (String, String) {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f32).round() as usize;
    ("█".repeat(filled), "░".repeat(width - filled.min(width)))
}

/// Things worth a look right after connecting, in English (remote-control answers and the terminal overview).
pub fn warnings(s: &Stats) -> Vec<(f32, String)> {
    warnings_in(Lang::En, s)
}

pub fn warnings_in(l: Lang, s: &Stats) -> Vec<(f32, String)> {
    let dec = |v: f64, n: usize| if l == Lang::De { format!("{v:.n$}").replace('.', ",") } else { format!("{v:.n$}") };
    let mut w = Vec::new();
    for (m, pct, used, size) in &s.disks {
        if *pct >= 75.0 {
            w.push((*pct, tf_in(l, "mon.warn.disk", &[("mount", m), ("pct", &format!("{pct:.0}")), ("free", &dec((size - used).max(0.0), 1))])));
        }
    }
    let ram = if s.ram_total_gb > 0.0 { (s.ram_used_gb / s.ram_total_gb * 100.0) as f32 } else { 0.0 };
    if ram >= 75.0 {
        w.push((ram, tf_in(l, "mon.warn.ram", &[("pct", &format!("{ram:.0}"))])));
    }
    if s.cpus > 0 && s.load[0] > s.cpus as f32 {
        let pct = (s.load[0] / s.cpus as f32 * 100.0).min(100.0);
        w.push((pct.max(90.0), tf_in(l, "mon.warn.load", &[("load", &dec(s.load[0] as f64, 2)), ("cpus", &s.cpus)])));
    }
    if s.cpu >= 90.0 {
        w.push((s.cpu, tf_in(l, "mon.warn.cpu", &[("pct", &format!("{:.0}", s.cpu))])));
    }
    w
}

fn gauge(ui: &mut egui::Ui, label: &str, frac: f32, text: String, fg: Color32) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let tw = ui.ctx().fonts_mut(|f| f.layout_no_wrap(text.clone(), font.clone(), fg).size().x);
    let lw = ui.ctx().fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(lw + 6.0 + 36.0 + 6.0 + tw, 16.0), egui::Sense::hover());
    let p = ui.painter();
    p.text(Pos2::new(rect.left(), rect.center().y), egui::Align2::LEFT_CENTER, label, font.clone(), fg);
    let bar = Rect::from_min_size(Pos2::new(rect.left() + lw + 6.0, rect.center().y - 5.0), Vec2::new(36.0, 10.0));
    p.rect_filled(bar, 2.0, Color32::from_gray(if ui.visuals().dark_mode { 70 } else { 200 }));
    let f = frac.clamp(0.0, 1.0);
    let col = if f < 0.6 { Color32::from_rgb(40, 170, 80) } else if f < 0.85 { Color32::from_rgb(230, 150, 20) } else { Color32::from_rgb(210, 50, 40) };
    p.rect_filled(Rect::from_min_size(bar.min, Vec2::new(36.0 * f, 10.0)), 2.0, col);
    p.text(Pos2::new(bar.right() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font, fg);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = "==> stat\ncpu  100 0 100 800 0 0 0 0 0 0\n==> meminfo\nMemTotal:        8000000 kB\nMemFree:          1000000 kB\nMemAvailable:     4000000 kB\nBuffers:           100000 kB\nCached:           2000000 kB\n==> netdev\nInter-|   Receive\n face |bytes\n    lo: 500 5 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n  eth0: 1000000 10 0 0 0 0 0 0 2000000 20 0 0 0 0 0 0\n==> loadavg\n0.10 0.20 0.30 2/345 6789\n==> uptime\n90061.5 12345.6\n==> filenr\n1504 0 9223372036854775807\n==> hostname\nweb01\n==> version\nLinux version 6.8.0 (buildd@ubuntu) #1 SMP\n==> who\n2\n==> df\n/dev/sda1 100000000 45000000 55000000 45% /\n==> tcp\n7\n==> end\n";
    #[test]
    fn parses_proc_output() {
        let mut c = Counters::default();
        let a = parse(SAMPLE, &mut c).unwrap();
        assert_eq!(a.host, "web01");
        assert_eq!(a.os, "Ubuntu");
        assert_eq!((a.procs_active, a.procs_total), (2, 345));
        assert_eq!(a.disk_pct, 45.0);
        assert_eq!(a.users, 2);
        assert_eq!(a.conns, 7);
        assert_eq!(a.uptime, "1 days 1 hours");
        assert!((a.ram_total_gb - 7.63).abs() < 0.01);
        assert!((a.ram_used_gb - 3.81).abs() < 0.01);
        // Second reading: 100 more busy and 100 more idle ticks -> 50 % CPU.
        let next = SAMPLE.replace("cpu  100 0 100 800", "cpu  150 0 150 900");
        let b = parse(&next, &mut c).unwrap();
        assert!((b.cpu - 50.0).abs() < 0.1);
    }
}

/// The server overview as coloured text for the terminal (box drawing and block bars),
/// shown in the SSH session right after login.
pub fn overview_ansi(s: &Stats, cols: usize) -> String {
    // Fit the terminal: inner width W, bar width B.
    let w_: usize = cols.saturating_sub(6).clamp(40, 66);
    #[allow(non_snake_case)]
    let W = w_;
    let bw: usize = W.saturating_sub(32).clamp(6, 24);
    let c = |pct: f32| if pct >= 90.0 { "\x1b[38;5;203m" } else if pct >= 75.0 { "\x1b[38;5;215m" } else { "\x1b[38;5;78m" };
    let frame = "\x1b[38;5;75m";
    let dim = "\x1b[38;5;245m";
    let white = "\x1b[1;97m";
    let reset = "\x1b[0m";
    let mut out = String::new();
    // A row: visible text length is counted so the right border lines up.
    let row = |out: &mut String, text: &str, visible: usize| {
        out.push_str(&format!("  {frame}│{reset} {text}{} {frame}│{reset}\r\n", " ".repeat(W.saturating_sub(visible))));
    };
    let host = if s.os.is_empty() { s.host.clone() } else { format!("{} · {}", s.host, s.os) };
    let title = format!(" SERVER OVERVIEW · {host} ");
    let tl = title.chars().count().min(W);
    out.push_str(&format!("\r\n  {frame}┌─{white}{}{frame}{}┐{reset}\r\n", title.chars().take(W).collect::<String>(), "─".repeat((W + 1).saturating_sub(tl))));
    let info = format!("up {} · {} users · {} procs · {} conns", s.uptime, s.users, s.procs_total, s.conns);
    let info: String = info.chars().take(W).collect();
    row(&mut out, &format!("{dim}{info}{reset}"), info.chars().count());
    row(&mut out, "", 0);
    let bar = |out: &mut String, label: &str, pct: f32, detail: &str| {
        let (full, empty) = blocks(pct, bw);
        let label: String = if label.chars().count() > 9 { format!("{}…", label.chars().take(8).collect::<String>()) } else { label.to_string() };
        let pct_s = format!("{pct:>3.0}%");
        let detail: String = detail.chars().take(W.saturating_sub(18 + bw)).collect();
        let text = format!("{label:<9} {dim}▕{reset}{}{full}{reset}\x1b[38;5;238m{empty}{reset}{dim}▏{reset} {}{pct_s}{reset} {dim}{detail}{reset}", c(pct), c(pct));
        let visible = 9 + 1 + 1 + bw + 1 + 1 + pct_s.chars().count() + 1 + detail.chars().count();
        row(out, &text, visible);
    };
    bar(&mut out, "CPU", s.cpu, &if s.cpus > 0 { format!("{} CPUs", s.cpus) } else { String::new() });
    let ram = if s.ram_total_gb > 0.0 { (s.ram_used_gb / s.ram_total_gb * 100.0) as f32 } else { 0.0 };
    bar(&mut out, "RAM", ram, &format!("{:.1}/{:.1} GB", s.ram_used_gb, s.ram_total_gb));
    let disks: Vec<_> = if s.disks.is_empty() { vec![("/".to_string(), s.disk_pct, 0.0, 0.0)] } else { s.disks.iter().take(5).cloned().collect() };
    for (m, pct, used, size) in disks {
        let detail = if size > 0.0 { format!("{used:.1}/{size:.1} GB") } else { String::new() };
        bar(&mut out, &m, pct, &detail);
    }
    let load_pct = if s.cpus > 0 { s.load[0] / s.cpus as f32 * 100.0 } else { 0.0 };
    let load = format!("{:.2}  {:.2}  {:.2}", s.load[0], s.load[1], s.load[2]);
    let tail = "   (1 / 5 / 15 min)";
    row(&mut out, &format!("{:<9} {}{load}{reset}{dim}{tail}{reset}", "Load", c(load_pct)), 10 + load.chars().count() + tail.chars().count());
    row(&mut out, "", 0);
    let w = warnings(s);
    if w.is_empty() {
        let t = "✔ No problems found";
        row(&mut out, &format!("{}{t}{reset}", c(0.0)), t.chars().count());
    } else {
        for (pct, text) in w {
            let t: String = format!("⚠ {text}").chars().take(W).collect();
            row(&mut out, &format!("{}{t}{reset}", c(pct)), t.chars().count());
        }
    }
    out.push_str(&format!("  {frame}└{}┘{reset}\r\n", "─".repeat(W + 2)));
    out
}

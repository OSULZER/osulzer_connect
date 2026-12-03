//! RDP inside the app: the server's screen drawn in a tab (IronRDP).

pub mod clip;
pub mod driver;
pub mod keys;
pub mod map;
pub mod probe;

use crate::i18n::{t, tf};
use crate::theme;
use driver::{PointerState, RdpConfig, RdpEvent, RdpHandle, RdpInput};
use egui::{Event, Rect, Vec2};
use ironrdp_input::{MouseButton, MousePosition, Operation, WheelRotations};

/// egui input as RDP operations: keys by their physical place (Ctrl+C/X/V, which egui turns into
/// Copy/Cut/Paste, as taps of C/X/V), pointer moves and clicks inside the picture, the wheel.
#[cfg(test)]
pub fn input_ops(events: &[Event], picture: Rect, server: (u16, u16)) -> Vec<Operation> {
    input_ops_with(events, picture, server, egui::Modifiers::NONE)
}

/// [`input_ops`] knowing the modifiers held: egui makes Cut of Shift+Delete and Paste of
/// Shift+Insert too, which stay Delete and Insert (Shift is already down on the server).
pub fn input_ops_with(events: &[Event], picture: Rect, server: (u16, u16), mods: egui::Modifiers) -> Vec<Operation> {
    let mut out = Vec::new();
    let shift_only = mods.shift && !mods.ctrl && !mods.command;
    let tap = |out: &mut Vec<Operation>, k: egui::Key| {
        if let Some(s) = keys::scancode(k) {
            out.push(Operation::KeyPressed(s));
            out.push(Operation::KeyReleased(s));
        }
    };
    for e in events {
        match e {
            Event::Key { key, physical_key, pressed, .. } => {
                if let Some(s) = physical_key.and_then(keys::scancode).or_else(|| keys::scancode(*key)) {
                    out.push(if *pressed { Operation::KeyPressed(s) } else { Operation::KeyReleased(s) });
                }
            }
            Event::Copy => tap(&mut out, egui::Key::C),
            Event::Cut => tap(&mut out, if shift_only { egui::Key::Delete } else { egui::Key::X }),
            Event::Paste(_) => tap(&mut out, if shift_only { egui::Key::Insert } else { egui::Key::V }),
            Event::PointerMoved(p) => {
                if let Some((x, y)) = map::to_server(*p, picture, server) {
                    out.push(Operation::MouseMove(MousePosition { x, y }));
                }
            }
            Event::PointerButton { pos, button, pressed, .. } => {
                let b = match button {
                    egui::PointerButton::Primary => MouseButton::Left,
                    egui::PointerButton::Secondary => MouseButton::Right,
                    egui::PointerButton::Middle => MouseButton::Middle,
                    egui::PointerButton::Extra1 => MouseButton::X1,
                    egui::PointerButton::Extra2 => MouseButton::X2,
                };
                match map::to_server(*pos, picture, server) {
                    Some((x, y)) => {
                        out.push(Operation::MouseMove(MousePosition { x, y }));
                        out.push(if *pressed { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) });
                    }
                    // a release outside still goes out, so no button stays down on the server
                    None if !pressed => out.push(Operation::MouseButtonReleased(b)),
                    None => {}
                }
            }
            Event::MouseWheel { unit, delta, .. } => {
                let k = match unit {
                    egui::MouseWheelUnit::Line => 120.0,
                    egui::MouseWheelUnit::Page => 360.0,
                    egui::MouseWheelUnit::Point => 3.0,
                };
                for (d, vertical) in [(delta.y, true), (delta.x, false)] {
                    let units = (d * k).round().clamp(-255.0, 255.0) as i16;
                    if units != 0 {
                        out.push(Operation::WheelRotations(WheelRotations { is_vertical: vertical, rotation_units: if vertical { units } else { -units } }));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Where the tab is in the connection.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    NeedPassword,
    Connecting,
    AskCert { fingerprint: String, subject: String },
    /// The certificate is not the one accepted before.
    CertChanged { old: String, new: String },
    Connected,
    Failed(String),
    Closed,
}

/// What the app has to do for the tab.
pub enum RdpAct {
    /// The person trusts this certificate: keep it (trust store).
    Trust { key: String, fingerprint: String },
    /// A typed password worked: offer to keep it in the vault.
    PasswordWorked(String),
    /// The person chose to forget the certificate accepted before (it changed on the server).
    Untrust { key: String },
}

pub struct RdpTab {
    pub host: String,
    pub port: u16,
    cfg: RdpConfig,
    trusted: Option<String>,
    fixed: Option<(u16, u16)>,
    pub state: State,
    handle: Option<RdpHandle>,
    tex: Option<egui::TextureHandle>,
    server: (u16, u16),
    debounce: map::Debounce,
    had_focus: bool,
    pointer: PointerState,
    pointer_tex: Option<egui::TextureHandle>,
    pw: String,
    typed: bool,
    pending_trust: Option<String>,
    /// The person chose to forget the old certificate (the app removes it from the trust store).
    forget: bool,
    /// Waiting for the first frame of the tab to know its size before connecting.
    start_pending: bool,
    /// The clipboard text the server and the app last agreed on (nothing is sent back and forth twice).
    clip_seen: Option<String>,
    board: Option<arboard::Clipboard>,
    ctx: egui::Context,
}

impl RdpTab {
    /// A tab for `cfg`; without a password it asks for one first. `fixed` is the session's fixed
    /// resolution (None: the picture follows the tab's size).
    pub fn new(mut cfg: RdpConfig, fixed: Option<(u16, u16)>, trusted: Option<String>, ctx: &egui::Context) -> Self {
        if let Some(f) = fixed {
            cfg.size = f;
        }
        let mut tab = Self {
            host: cfg.host.clone(),
            port: cfg.port,
            trusted,
            fixed,
            state: State::NeedPassword,
            handle: None,
            tex: None,
            server: cfg.size,
            debounce: map::Debounce::new(std::time::Duration::from_millis(300)),
            had_focus: false,
            pointer: PointerState::Default,
            pointer_tex: None,
            pw: String::new(),
            typed: false,
            pending_trust: None,
            forget: false,
            start_pending: false,
            clip_seen: None,
            board: None,
            ctx: ctx.clone(),
            cfg,
        };
        if !tab.cfg.password.is_empty() {
            // connects with the first frame, at the tab's size
            tab.start_pending = true;
            tab.state = State::Connecting;
        }
        tab
    }

    /// Connects right away (the password is in `cfg`).
    #[cfg(test)]
    pub fn connect(cfg: RdpConfig, trusted: Option<String>, ctx: &egui::Context) -> Self {
        let mut tab = Self::new(cfg, None, trusted, ctx);
        tab.start();
        tab
    }

    /// A tab with a channel instead of a connection (tests).
    #[cfg(test)]
    pub fn fake(ctx: &egui::Context) -> (Self, tokio::sync::mpsc::UnboundedReceiver<RdpInput>) {
        let cfg = RdpConfig { host: "h".into(), port: 3389, user: "u".into(), domain: None, password: String::new(), size: (800, 600), scale: 100 };
        let mut tab = Self::new(cfg, None, None, ctx);
        let (input, rx) = tokio::sync::mpsc::unbounded_channel();
        let (_tx, events) = std::sync::mpsc::channel();
        tab.handle = Some(RdpHandle { input, events, frame: Default::default() });
        tab.state = State::Connected;
        (tab, rx)
    }

    /// The tab is not shown or has not got the keyboard: nothing stays pressed on the server.
    pub fn blur(&mut self) {
        if self.had_focus {
            self.had_focus = false;
            self.send(RdpInput::ReleaseAll);
        }
    }

    fn start(&mut self) {
        self.start_pending = false;
        self.close();
        let ctx = self.ctx.clone();
        self.handle = Some(driver::start(self.cfg.clone(), self.trusted.clone(), move || ctx.request_repaint()));
        self.state = State::Connecting;
    }

    /// Ends the connection (the driver thread ends on its own).
    pub fn close(&mut self) {
        if let Some(h) = &self.handle {
            let _ = h.input.send(RdpInput::Close);
        }
    }

    /// Waits until the driver has ended (tests).
    #[cfg(test)]
    pub fn wait_end(&mut self, timeout: std::time::Duration) -> bool {
        let Some(h) = &self.handle else { return true };
        let end = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < end {
            match h.events.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(RdpEvent::Closed) | Ok(RdpEvent::Failed(_)) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return true,
                _ => {}
            }
        }
        false
    }

    /// A made-up desktop, no network (screenshots).
    pub fn demo(ctx: &egui::Context, host: &str) -> Self {
        let cfg = RdpConfig { host: host.into(), port: 3389, user: "demo".into(), domain: None, password: String::new(), size: (1280, 720), scale: 100 }; // i18n-ok
        let mut tab = Self::new(cfg, None, None, ctx);
        let (w, h) = (1280usize, 720usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                // a blue desktop with a task bar and two windows
                let (mut r, mut g, mut b) = (16 + (y * 40 / h) as u8, 70 + (y * 50 / h) as u8, 140 + (x * 60 / w) as u8);
                if y > h - 40 {
                    (r, g, b) = (32, 32, 40);
                }
                if (120..620).contains(&x) && (100..420).contains(&y) || (700..1150).contains(&x) && (180..560).contains(&y) {
                    (r, g, b) = if (y < 130 && x < 620) || ((180..210).contains(&y) && x >= 700) { (230, 230, 235) } else { (250, 250, 250) };
                }
                rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        tab.tex = Some(ctx.load_texture("rdp-demo", egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba), egui::TextureOptions::LINEAR));
        tab.server = (w as u16, h as u16);
        tab.fixed = Some(tab.server);
        tab.state = State::Connected;
        tab
    }

    /// A changed certificate, no network (screenshots).
    pub fn demo_cert_changed(ctx: &egui::Context, host: &str) -> Self {
        let mut tab = Self::demo(ctx, host);
        tab.state = State::CertChanged { old: driver::fingerprint(b"old"), new: driver::fingerprint(b"new") };
        tab
    }

    /// The certificate question, no network (screenshots).
    pub fn demo_cert(ctx: &egui::Context, host: &str) -> Self {
        let mut tab = Self::demo(ctx, host);
        tab.state = State::AskCert { fingerprint: driver::fingerprint(b"demo"), subject: format!("CN={host}") };
        tab
    }

    fn poll(&mut self, acts: &mut Vec<RdpAct>) {
        let Some(h) = &self.handle else { return };
        while let Ok(ev) = h.events.try_recv() {
            match ev {
                RdpEvent::AskCert { fingerprint, subject } => self.state = State::AskCert { fingerprint, subject },
                RdpEvent::Connected { width, height } => {
                    self.state = State::Connected;
                    self.server = (width, height);
                    self.debounce.set_sent((width, height));
                    if let Some(fp) = self.pending_trust.take() {
                        acts.push(RdpAct::Trust { key: map::trust_key(&self.host, self.port), fingerprint: fp.clone() });
                        self.trusted = Some(fp);
                    }
                    if self.typed {
                        self.typed = false;
                        acts.push(RdpAct::PasswordWorked(self.cfg.password.clone()));
                    }
                }
                RdpEvent::Pointer(p) => {
                    if let PointerState::Bitmap { rgba, width, height, .. } = &p {
                        if *width > 0 && *height > 0 && rgba.len() == *width as usize * *height as usize * 4 {
                            let img = egui::ColorImage::from_rgba_unmultiplied([*width as usize, *height as usize], rgba);
                            self.pointer_tex = Some(self.ctx.load_texture("rdp-pointer", img, egui::TextureOptions::NEAREST));
                        }
                    }
                    self.pointer = p;
                }
                RdpEvent::ClipboardText(text) => {
                    // copied on the server: into the system clipboard
                    if self.board.is_none() {
                        self.board = arboard::Clipboard::new().ok();
                    }
                    if let Some(b) = &mut self.board {
                        let _ = b.set_text(text.clone());
                    }
                    self.clip_seen = Some(text);
                }
                RdpEvent::Failed(driver::RdpError::CertRefused(new)) => {
                    self.state = State::CertChanged { old: self.trusted.clone().unwrap_or_default(), new };
                }
                RdpEvent::Failed(e) => self.state = State::Failed(map::error_text(&e)),
                RdpEvent::Closed => {
                    if !matches!(self.state, State::NeedPassword | State::Failed(_) | State::CertChanged { .. }) {
                        self.state = State::Closed;
                    }
                }
            }
        }
        // Only what changed is converted and sent to the graphics card: the part named by the
        // driver, or the whole picture the first time and after a change of size.
        let taken = {
            let mut fr = h.frame.lock().unwrap_or_else(|e| e.into_inner());
            let ok = fr.width > 0 && fr.height > 0 && fr.rgba.len() == fr.width as usize * fr.height as usize * 4;
            let size = (fr.width, fr.height);
            let part = match fr.dirty {
                driver::Dirty::Part(a) if self.tex.is_some() && self.server == size => Some(a),
                _ => None,
            };
            if fr.dirty == driver::Dirty::Clean || !ok {
                None
            } else {
                fr.dirty = driver::Dirty::Clean;
                Some(match part {
                    Some(a) => (size, Some(a), driver::area_pixels(&fr.rgba, size.0 as usize, a)),
                    None => (size, None, driver::opaque_pixels(&fr.rgba)),
                })
            }
        };
        if let Some(((w, h), part, pixels)) = taken {
            self.server = (w, h);
            match (&mut self.tex, part) {
                (Some(t), Some(a)) => t.set_partial([a.x, a.y], egui::ColorImage::new([a.w, a.h], pixels), egui::TextureOptions::LINEAR),
                (Some(t), None) => t.set(egui::ColorImage::new([w as usize, h as usize], pixels), egui::TextureOptions::LINEAR),
                (None, _) => self.tex = Some(self.ctx.load_texture("rdp-frame", egui::ColorImage::new([w as usize, h as usize], pixels), egui::TextureOptions::LINEAR)),
            }
        }
    }

    fn send(&self, i: RdpInput) {
        if let Some(h) = &self.handle {
            let _ = h.input.send(i);
        }
    }

    /// The tab: the picture with the keyboard and mouse going to the server, or the state of the
    /// connection (connecting, the certificate question, the password, an error).
    pub fn ui(&mut self, ui: &mut egui::Ui, rect: Rect, focused: bool) -> Vec<RdpAct> {
        let mut acts = Vec::new();
        if self.start_pending {
            if self.fixed.is_none() {
                let ppp = ui.ctx().pixels_per_point();
                self.cfg.size = map::fit_size(rect.size() * ppp);
                self.cfg.scale = (ppp * 100.0).round() as u32;
            }
            self.start();
        }
        self.poll(&mut acts);
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_gray(18));
        match self.state.clone() {
            State::Connected => self.picture(ui, rect, focused),
            State::Connecting => self.card(ui, rect, |ui, tab| {
                theme::ask_header(ui, "🖥", theme::pal().accent, &tf("rdp.ui.connecting", &[("host", &tab.host)]), t("rdp.ui.connecting_sub"));
                ui.add_space(8.0);
                ui.vertical_centered(|ui| ui.spinner());
            }),
            State::AskCert { fingerprint, subject } => self.card(ui, rect, |ui, tab| {
                theme::ask_header(ui, "⚠", theme::pal().warn, t("rdp.ui.cert_title"), &tf("rdp.ui.cert_sub", &[("host", &tab.host)]));
                theme::ask_box(ui, |ui| {
                    ui.label(egui::RichText::new(&subject).strong());
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(t("rdp.ui.cert_fingerprint")).weak());
                    ui.label(egui::RichText::new(&fingerprint).monospace().size(11.0));
                });
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("rdp.ui.cert_trust"), theme::Btn::Primary)]) {
                    Some(1) => {
                        tab.pending_trust = Some(fingerprint.clone());
                        tab.send(RdpInput::TrustAnswer(true));
                        tab.state = State::Connecting;
                    }
                    Some(_) => {
                        tab.send(RdpInput::TrustAnswer(false));
                        tab.state = State::Failed(t("rdp.ui.cert_declined").to_string());
                    }
                    None => {}
                }
            }),
            State::CertChanged { old, new } => self.card(ui, rect, |ui, tab| {
                theme::ask_header(ui, "⚠", theme::pal().danger, t("rdp.ui.cert_changed_title"), &tf("rdp.ui.cert_changed_sub", &[("host", &tab.host)]));
                theme::ask_box(ui, |ui| {
                    ui.label(egui::RichText::new(t("rdp.ui.cert_old")).weak());
                    ui.label(egui::RichText::new(&old).monospace().size(11.0));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(t("rdp.ui.cert_new")).weak());
                    ui.label(egui::RichText::new(&new).monospace().size(11.0));
                });
                ui.add_space(6.0);
                ui.label(egui::RichText::new(t("rdp.ui.cert_changed_hint")).small());
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("rdp.ui.cert_forget"), theme::Btn::Danger)]) {
                    Some(1) => {
                        // forgotten; the next connection asks again (never accepted in one step)
                        tab.trusted = None;
                        tab_untrust(tab);
                        tab.start();
                    }
                    Some(_) => tab.state = State::Failed(map::error_text(&driver::RdpError::CertRefused(new.clone()))),
                    None => {}
                }
            }),
            State::NeedPassword => self.card(ui, rect, |ui, tab| {
                let who = match &tab.cfg.domain {
                    Some(d) => format!("{d}\\{}", tab.cfg.user),
                    None => tab.cfg.user.clone(),
                };
                theme::ask_header(ui, "🔑", theme::pal().accent, &tf("rdp.ui.password_title", &[("host", &tab.host)]), &tf("rdp.ui.password_sub", &[("user", &who)]));
                let r = ui.add(egui::TextEdit::singleline(&mut tab.pw).password(true).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
                if focused && !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let b = theme::ask_buttons(ui, &[(t("rdp.ui.connect"), theme::Btn::Primary)]);
                if (enter || b == Some(0)) && !tab.pw.is_empty() {
                    tab.cfg.password = std::mem::take(&mut tab.pw);
                    tab.typed = true;
                    tab.start();
                }
            }),
            State::Failed(msg) => self.card(ui, rect, |ui, tab| {
                theme::ask_header(ui, "⚠", theme::pal().danger, t("rdp.ui.failed_title"), &tab.host.clone());
                theme::ask_box(ui, |ui| {
                    ui.label(&msg);
                });
                if theme::ask_buttons(ui, &[(t("rdp.ui.reconnect"), theme::Btn::Primary)]) == Some(0) {
                    tab.reconnect();
                }
            }),
            State::Closed => self.card(ui, rect, |ui, tab| {
                theme::ask_header(ui, "🖥", theme::pal().weak, t("rdp.ui.closed_title"), &tab.host.clone());
                if theme::ask_buttons(ui, &[(t("rdp.ui.reconnect"), theme::Btn::Primary)]) == Some(0) {
                    tab.reconnect();
                }
            }),
        }
        if std::mem::take(&mut self.forget) {
            acts.push(RdpAct::Untrust { key: map::trust_key(&self.host, self.port) });
        }
        acts
    }

    fn reconnect(&mut self) {
        // a wrong password is asked for again
        if matches!(&self.state, State::Failed(m) if *m == map::error_text(&driver::RdpError::WrongLogin)) {
            self.cfg.password.clear();
            self.state = State::NeedPassword;
            return;
        }
        if self.cfg.password.is_empty() {
            self.state = State::NeedPassword;
        } else {
            self.start();
        }
    }

    /// A card in the middle of the tab in the app's question style.
    fn card(&mut self, ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui, &mut Self)) {
        let w = (rect.width() - 24.0).min(480.0);
        let id = ui.id().with(("rdp_card", self.host.as_str(), self.port));
        egui::Area::new(id)
            .order(egui::Order::Middle)
            .fixed_pos(rect.center() - Vec2::new(0.0, rect.height() * 0.08))
            .pivot(egui::Align2::CENTER_CENTER)
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                    ui.set_width(w - 32.0);
                    add(ui, self);
                });
            });
    }

    fn picture(&mut self, ui: &mut egui::Ui, rect: Rect, focused: bool) {
        let ppp = ui.ctx().pixels_per_point();
        let picture = match self.fixed {
            // scaled down into the tab when it is larger (sizes in points)
            Some(_) => map::picture_rect(rect, ((self.server.0 as f32 / ppp).round() as u16, (self.server.1 as f32 / ppp).round() as u16), true),
            None => Rect::from_min_size(rect.min, Vec2::new(self.server.0 as f32, self.server.1 as f32) / ppp),
        };
        if let Some(tex) = &self.tex {
            ui.painter().image(tex.id(), picture, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        // the picture follows the tab's size (once it stayed the same for a moment)
        if self.fixed.is_none() && self.handle.is_some() {
            let now = std::time::Instant::now();
            self.debounce.feed(map::fit_size(rect.size() * ppp), now);
            if let Some((w, h)) = self.debounce.due(now) {
                self.send(RdpInput::Resize { width: w, height: h, scale: (ppp * 100.0).round() as u32 });
            } else if self.debounce.waiting() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        let id = ui.id().with(("rdp", self.host.as_str(), self.port));
        let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
        if resp.clicked() || resp.drag_started() || resp.secondary_clicked() {
            resp.request_focus();
        }
        if !focused && resp.has_focus() {
            resp.surrender_focus();
        }
        if focused && !resp.has_focus() && ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
        }
        let window = ui.input(|i| i.focused);
        let has_focus = focused && resp.has_focus() && window;
        if has_focus {
            // Tab, arrows and Escape belong to the server, not to egui's focus moves
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            let events = ui.input(|i| i.events.clone());
            // the system clipboard goes to the server when the tab gets the keyboard and on Ctrl+V
            if !self.had_focus {
                if self.board.is_none() {
                    self.board = arboard::Clipboard::new().ok();
                }
                if let Some(text) = self.board.as_mut().and_then(|b| b.get_text().ok()) {
                    self.offer_text(text);
                }
            }
            for e in &events {
                if let Event::Paste(text) = e {
                    self.offer_text(text.clone());
                }
            }
            let mods = ui.input(|i| i.modifiers);
            let ops = input_ops_with(&events, picture, self.server, mods);
            if !ops.is_empty() {
                self.send(RdpInput::Ops(ops));
            }
        }
        if self.had_focus && !has_focus {
            // nothing stays pressed on the server
            self.send(RdpInput::ReleaseAll);
        }
        self.had_focus = has_focus;
        // the server's pointer
        if let Some(pos) = resp.hover_pos().filter(|p| picture.contains(*p)) {
            match (&self.pointer, &self.pointer_tex) {
                (PointerState::Hidden, _) => ui.ctx().set_cursor_icon(egui::CursorIcon::None),
                (PointerState::Bitmap { width, height, hot_x, hot_y, .. }, Some(tex)) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                    let k = picture.width() / self.server.0.max(1) as f32;
                    let min = pos - Vec2::new(*hot_x as f32, *hot_y as f32) * k;
                    let r = Rect::from_min_size(min, Vec2::new(*width as f32, *height as f32) * k);
                    ui.painter().with_clip_rect(rect).image(tex.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                }
                _ => {}
            }
        }
    }

    fn offer_text(&mut self, text: String) {
        if !text.is_empty() && self.clip_seen.as_deref() != Some(text.as_str()) {
            self.clip_seen = Some(text.clone());
            self.send(RdpInput::ClipboardText(text));
        }
    }

    /// A short state line for the status bar.
    pub fn status(&self) -> String {
        match &self.state {
            State::Connected => tf("rdp.ui.status_connected", &[("host", &self.host), ("w", &self.server.0), ("h", &self.server.1)]),
            State::Failed(_) => t("rdp.ui.failed_title").to_string(),
            State::CertChanged { .. } => t("rdp.ui.cert_changed_title").to_string(),
            State::Closed => t("rdp.ui.closed_title").to_string(),
            _ => tf("rdp.ui.connecting", &[("host", &self.host)]),
        }
    }
}

impl Drop for RdpTab {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, Key, Modifiers, Rect};
    use ironrdp_input::Operation;

    fn pic() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 450.0))
    }

    fn key(k: Key, physical: Option<Key>, pressed: bool) -> Event {
        Event::Key { key: k, physical_key: physical, pressed, repeat: false, modifiers: Modifiers::NONE }
    }

    #[test]
    fn keys_go_to_the_server_by_physical_position() {
        // a German keyboard: the key labelled Z sits where the US keyboard has Y
        let ops = input_ops(&[key(Key::Z, Some(Key::Y), true)], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::KeyPressed(s)] if s.as_u8() == (false, 0x15)), "{ops:?}");
        // no physical key: the logical one
        let ops = input_ops(&[key(Key::A, None, false)], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::KeyReleased(s)] if s.as_u8() == (false, 0x1E)), "{ops:?}");
    }

    #[test]
    fn copy_and_paste_are_taps_of_c_and_v() {
        // egui turns Ctrl+C / Ctrl+V into these; Ctrl itself went to the server as a key of its own
        let ops = input_ops(&[Event::Copy, Event::Paste("x".into())], pic(), (1600, 900));
        let codes: Vec<String> = ops.iter().map(|o| format!("{o:?}")).collect();
        assert_eq!(ops.len(), 4, "{codes:?}");
        assert!(matches!(&ops[0], Operation::KeyPressed(s) if s.as_u8() == (false, 0x2E)));
        assert!(matches!(&ops[1], Operation::KeyReleased(s) if s.as_u8() == (false, 0x2E)));
        assert!(matches!(&ops[2], Operation::KeyPressed(s) if s.as_u8() == (false, 0x2F)));
    }

    #[test]
    fn mouse_moves_map_into_the_picture() {
        let ops = input_ops(&[Event::PointerMoved(pos2(400.0, 225.0))], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::MouseMove(p)] if (p.x, p.y) == (800, 450)), "{ops:?}");
        // outside: nothing
        assert!(input_ops(&[Event::PointerMoved(pos2(900.0, 225.0))], pic(), (1600, 900)).is_empty());
    }

    #[test]
    fn a_click_moves_the_pointer_first() {
        let ev = Event::PointerButton { pos: pos2(10.0, 10.0), button: egui::PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE };
        let ops = input_ops(&[ev], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::MouseMove(_), Operation::MouseButtonPressed(ironrdp_input::MouseButton::Right)]), "{ops:?}");
        // a release outside the picture still goes out (no stuck button)
        let ev = Event::PointerButton { pos: pos2(2000.0, 10.0), button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
        let ops = input_ops(&[ev], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::MouseButtonReleased(ironrdp_input::MouseButton::Left)]), "{ops:?}");
    }

    #[test]
    fn wheel_lines_become_rotation_units() {
        let ev = Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -1.0), phase: egui::TouchPhase::Move, modifiers: Modifiers::NONE };
        let ops = input_ops(&[ev], pic(), (1600, 900));
        assert!(matches!(ops.as_slice(), [Operation::WheelRotations(w)] if w.is_vertical && w.rotation_units == -120), "{ops:?}");
    }

    #[test]
    fn shift_delete_and_shift_insert_stay_what_they_are() {
        // egui turns Shift+Delete into Cut and Shift+Insert into Paste
        let ops = input_ops_with(&[Event::Cut, Event::Paste("x".into())], pic(), (1600, 900), Modifiers::SHIFT);
        assert!(matches!(&ops[0], Operation::KeyPressed(s) if s.as_u8() == (true, 0x53)), "{ops:?}");
        assert!(matches!(&ops[2], Operation::KeyPressed(s) if s.as_u8() == (true, 0x52)), "{ops:?}");
        // with Ctrl they are Ctrl+X / Ctrl+V
        let ops = input_ops_with(&[Event::Cut], pic(), (1600, 900), Modifiers::CTRL);
        assert!(matches!(&ops[0], Operation::KeyPressed(s) if s.as_u8() == (false, 0x2D)), "{ops:?}");
    }

    #[test]
    fn leaving_the_tab_lets_go_of_the_keys_once() {
        let ctx = egui::Context::default();
        let (mut tab, mut rx) = RdpTab::fake(&ctx);
        tab.had_focus = true;
        tab.blur();
        assert!(matches!(rx.try_recv(), Ok(driver::RdpInput::ReleaseAll)));
        tab.blur();
        assert!(rx.try_recv().is_err(), "only once");
    }

    #[test]
    fn a_silent_server_can_be_closed_while_connecting() {
        // accepts the connection and never answers
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let keep = std::thread::spawn(move || {
            let c = l.accept();
            std::thread::sleep(std::time::Duration::from_secs(6));
            drop(c);
        });
        let ctx = egui::Context::default();
        let cfg = driver::RdpConfig { host: "127.0.0.1".into(), port, user: "u".into(), domain: None, password: "p".into(), size: (800, 600), scale: 100 };
        let mut tab = RdpTab::connect(cfg, None, &ctx);
        std::thread::sleep(std::time::Duration::from_millis(300));
        tab.close();
        assert!(tab.wait_end(std::time::Duration::from_secs(3)), "the driver ended");
        let _ = keep;
    }

    #[test]
    fn closing_while_connecting_ends_the_driver() {
        let ctx = egui::Context::default();
        let cfg = driver::RdpConfig { host: "127.0.0.1".into(), port: 1, user: "u".into(), domain: None, password: "p".into(), size: (800, 600), scale: 100 };
        let mut tab = RdpTab::connect(cfg, None, &ctx);
        tab.close();
        let t0 = std::time::Instant::now();
        let ev = tab.wait_end(std::time::Duration::from_secs(5));
        assert!(ev, "the driver ended");
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    }
}

/// Marks the old certificate to be forgotten by the app (it is removed before the next connection).
fn tab_untrust(tab: &mut RdpTab) {
    tab.forget = true;
}

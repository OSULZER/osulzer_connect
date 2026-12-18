//! Terminal tab: a VT/xterm emulator (alacritty_terminal grid + parser) drawn with egui.
//! Backends: a pseudo terminal running a program (shell, ssh, wsl, ...).

use std::borrow::Cow;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::event::{Event as TEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};
use egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

/// Colours of one terminal theme (fg, bg, cursor, 16 ANSI colours).
#[derive(Clone)]
pub struct Palette {
    pub fg: Color32,
    pub bg: Color32,
    pub cursor: Color32,
    pub ansi: [Color32; 16],
    pub selection: Color32,
}

impl Palette {
    /// Default terminal colours (light grey text on a near-black background).
    pub fn standard() -> Self {
        let c = |r, g, b| Color32::from_rgb(r, g, b);
        Palette {
            fg: c(236, 236, 236),
            bg: c(30, 30, 30),
            cursor: c(180, 180, 192),
            ansi: [
                c(0, 0, 0),
                c(205, 49, 49),
                c(13, 188, 121),
                c(229, 229, 16),
                c(36, 114, 200),
                c(188, 63, 188),
                c(17, 168, 205),
                c(229, 229, 229),
                c(102, 102, 102),
                c(241, 76, 76),
                c(35, 209, 139),
                c(245, 245, 67),
                c(59, 142, 234),
                c(214, 112, 214),
                c(41, 184, 219),
                c(255, 255, 255),
            ],
            selection: Color32::from_rgba_unmultiplied(90, 120, 200, 140),
        }
    }
    fn indexed(&self, i: u8) -> Color32 {
        let i = i as usize;
        if i < 16 {
            return self.ansi[i];
        }
        if i < 232 {
            let i = i - 16;
            let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            return Color32::from_rgb(step(i / 36), step((i / 6) % 6), step(i % 6));
        }
        let g = (8 + (i - 232) * 10) as u8;
        Color32::from_rgb(g, g, g)
    }
}

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

fn to_rgb(c: Color32) -> Rgb {
    Rgb { r: c.r(), g: c.g(), b: c.b() }
}

#[derive(Clone)]
pub struct Listener {
    tx: Sender<TEvent>,
    ctx: egui::Context,
    /// A repaint for new output is asked for and not drawn yet.
    woken: Arc<std::sync::atomic::AtomicBool>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TEvent) {
        // "there is new output" comes once per batch read from the program, thousands of
        // times a second under a flood: one repaint request per drawn frame is enough, and
        // the event itself carries nothing.
        if matches!(event, TEvent::Wakeup) {
            if !self.woken.swap(true, std::sync::atomic::Ordering::AcqRel) {
                self.ctx.request_repaint();
            }
            return;
        }
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// What happened in the terminal widget this frame.
#[derive(Default)]
pub struct TermResponse {
    pub clicked: bool,
    /// Bytes typed by the person (for multi-exec, macro recording and password capture).
    pub typed: Vec<u8>,
    pub context_menu: bool,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    events: Receiver<TEvent>,
    /// Shared with the listener: cleared when a frame looks at the terminal, so the next
    /// output asks for a repaint again.
    woken: Arc<std::sync::atomic::AtomicBool>,
    /// Input, resizes and the shutdown for the program in the pseudo terminal.
    io: EventLoopSender,
    pub title: String,
    /// The folder the shell on the server is in, as it last told (see `session::shell_setup`).
    pub remote_dir: Option<String>,
    pub exited: Option<String>,
    size: Size,
    cell: Vec2,
    pub font_size: f32,
    pub lock_title: bool,
    pub backspace_ctrl_h: bool,
    pub paste_right_click: bool,
    pub copy_on_select: bool,
    pub search_hit: Option<(i32, usize, usize)>,
    /// The cells of the hit as they stood when it was found: new output moves the text up, and the
    /// mark goes with it (see `moved_hit`).
    search_text: String,
    pub started: Instant,
    /// Password to type automatically when a password prompt appears (session auto-login).
    pub auto_password: Option<String>,
    /// Whose login `auto_password` is for (user and host as the login prompt names them).
    pub login_user: String,
    pub login_host: String,
    /// A shell prompt was seen: the login of this connection is over.
    pub login_over: bool,
    /// Multi-line text waiting for the person's OK before it is pasted.
    pub pending_paste: Option<String>,
    pub warn_multiline: bool,
    last_click: Option<(Instant, Pos2)>,
    /// Wheel movement not yet turned into whole lines.
    wheel_acc: f32,
    /// Text to show once the terminal knows its width (connection banner).
    pub pending_banner: Option<Box<dyn FnOnce(usize) -> String + Send>>,
}

fn make_term(ctx: &egui::Context, scrollback: usize, cursor: CursorShape) -> (Arc<FairMutex<Term<Listener>>>, Listener, Receiver<TEvent>) {
    let (tx, rx) = channel();
    let listener = Listener { tx, ctx: ctx.clone(), woken: Arc::new(std::sync::atomic::AtomicBool::new(false)) };
    let cfg = TermConfig {
        scrolling_history: scrollback,
        default_cursor_style: CursorStyle { shape: cursor, blinking: false },
        ..Default::default()
    };
    let size = Size { cols: 80, lines: 24 };
    let term = Arc::new(FairMutex::new(Term::new(cfg, &size, listener.clone())));
    (term, listener, rx)
}

pub struct TermOptions {
    pub scrollback: usize,
    pub cursor: CursorShape,
    pub font_size: f32,
    pub term_type: String,
    pub backspace_ctrl_h: bool,
    pub paste_right_click: bool,
    pub copy_on_select: bool,
    pub warn_multiline: bool,
}

/// The line counts to report so the program in the terminal is told its size once more: a
/// report of the size it already has is dropped on the way, so another one goes first.
pub fn size_again(lines: usize) -> [usize; 2] {
    [if lines > 1 { lines - 1 } else { lines + 1 }, lines]
}

/// The font size after a step of `d`, kept between the smallest and largest the terminal offers.
pub fn zoomed(size: f32, d: f32) -> f32 {
    (size + d).clamp(6.0, 40.0)
}

impl Terminal {
    /// Makes the font bigger or smaller by `d` points.
    pub fn zoom(&mut self, d: f32) {
        self.font_size = zoomed(self.font_size, d);
    }

    fn new_with(term: Arc<FairMutex<Term<Listener>>>, events: Receiver<TEvent>, woken: Arc<std::sync::atomic::AtomicBool>, io: EventLoopSender, title: &str, o: &TermOptions) -> Self {
        Terminal {
            term,
            events,
            woken,
            io,
            title: title.to_string(),
            remote_dir: None,
            exited: None,
            size: Size { cols: 80, lines: 24 },
            cell: Vec2::new(8.0, 16.0),
            font_size: o.font_size,
            lock_title: false,
            backspace_ctrl_h: o.backspace_ctrl_h,
            paste_right_click: o.paste_right_click,
            copy_on_select: o.copy_on_select,
            search_hit: None,
            search_text: String::new(),
            started: Instant::now(),
            auto_password: None,
            login_user: String::new(),
            login_host: String::new(),
            login_over: false,
            pending_paste: None,
            warn_multiline: o.warn_multiline,
            last_click: None,
            wheel_acc: 0.0,
            pending_banner: None,
        }
    }

    /// Run `program args` in a pseudo terminal.
    pub fn spawn(ctx: &egui::Context, title: &str, program: &str, args: &[String], cwd: Option<std::path::PathBuf>, o: &TermOptions) -> Result<Self, String> {
        let (term, listener, rx) = make_term(ctx, o.scrollback, o.cursor);
        let woken = listener.woken.clone();
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".to_string(), o.term_type.clone());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        // On Windows the program and its arguments become one command line: quote what has
        // spaces (key files like "Z:\ssh\my key"), so it reaches the program as one argument.
        let prog = if cfg!(windows) && program.contains(' ') && !program.starts_with('"') { format!("\"{program}\"") } else { program.to_string() };
        #[allow(unused_mut)]
        let mut opts = tty::Options {
            shell: Some(tty::Shell::new(prog, args.to_vec())),
            working_directory: cwd,
            drain_on_exit: true,
            env,
            ..Default::default()
        };
        #[cfg(windows)]
        {
            opts.escape_args = true;
        }
        let ws = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::dlog!("term", "start {program:?} args={args:?} TERM={} cwd={:?}", o.term_type, opts.working_directory);
        let pty = tty::new(&opts, ws, id).map_err(|e| crate::i18n::tf("term.err.start", &[("program", &program), ("error", &e)]))?;
        let el = EventLoop::new(term.clone(), listener, pty, true, false).map_err(|e| e.to_string())?;
        let sender = el.channel();
        el.spawn();
        Ok(Self::new_with(term, rx, woken, sender, title, o))
    }

    /// The cursor waits at a password or key passphrase prompt
    /// ("user@host's password:", "Enter passphrase for key '...':").
    pub fn at_secret_prompt(&self) -> bool {
        is_secret_prompt(&self.cursor_line())
    }

    /// The cursor waits at the login prompt of this connection: the login is not over yet and
    /// the prompt does not name another host or user (a jump host asking for its own password).
    pub fn at_login_prompt(&self, user: &str, host: &str) -> bool {
        !self.login_over && is_login_prompt(&self.cursor_line(), user, host)
    }

    /// What the screen holds, for the debug log: size, modes, how many cells have colours,
    /// and the last non-empty lines with colour changes marked like {fg=Red}.
    pub fn debug_snapshot(&self) -> String {
        let t = self.term.lock();
        let g = t.grid();
        let cols = t.columns();
        let lines = t.screen_lines();
        let (mut fg, mut bg, mut bold) = (0usize, 0usize, 0usize);
        let mut sample: Vec<String> = Vec::new();
        for l in 0..lines as i32 {
            let row = &g[Line(l)];
            let mut text = String::new();
            let mut last = String::new();
            for c in 0..cols {
                let cell = &row[Column(c)];
                let is_fg = !matches!(cell.fg, Color::Named(NamedColor::Foreground));
                let is_bg = !matches!(cell.bg, Color::Named(NamedColor::Background));
                if is_fg {
                    fg += 1;
                }
                if is_bg {
                    bg += 1;
                }
                if cell.flags.contains(Flags::BOLD) {
                    bold += 1;
                }
                let mark = if is_fg || is_bg { format!("{{fg={:?} bg={:?}}}", cell.fg, cell.bg) } else { "{}".to_string() };
                if mark != last && cell.c != ' ' {
                    text.push_str(&mark);
                    last = mark;
                }
                text.push(cell.c);
            }
            let tt = text.trim_end().to_string();
            if !tt.replace("{}", "").trim().is_empty() {
                sample.push(tt);
            }
        }
        let tail: Vec<String> = sample.iter().rev().take(6).rev().cloned().collect();
        format!(
            "size {cols}x{lines}, modes {:?}, coloured cells fg={fg} bg={bg} bold={bold}, exited={:?}\n    {}",
            t.mode(),
            self.exited,
            tail.iter().map(|s| crate::debuglog::visible(s, 400)).collect::<Vec<_>>().join("\n    ")
        )
    }

    /// Columns of the visible screen.
    pub fn cols(&self) -> usize {
        self.size.cols
    }

    pub fn inject(&self, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        let mut t = self.term.lock();
        parser.advance(&mut *t, bytes);
    }

    pub fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.exited.is_some() {
            return;
        }
        let _ = self.io.send(Msg::Input(Cow::Owned(bytes.to_vec())));
    }

    /// Paste text the way terminals do (bracketed paste when the program asked for it).
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(&paste_bytes(text, bracketed));
    }

    /// Paste, but ask first when the text has several lines and the setting says so.
    pub fn request_paste(&mut self, text: String) {
        if self.warn_multiline && text.trim_end().contains('\n') {
            self.pending_paste = Some(text);
        } else {
            self.paste(&text);
        }
    }

    pub fn shutdown(&self) {
        let _ = self.io.send(Msg::Shutdown);
    }

    /// Handle what the emulator reported (title, answers to queries, child exit).
    pub fn poll(&mut self, ctx: &egui::Context, palette: &Palette) {
        self.woken.store(false, std::sync::atomic::Ordering::Release);
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                TEvent::Title(t) => {
                    // not a title: the folder the shell is in, for the status bar
                    if let Some(d) = t.strip_prefix(crate::session::DIR_TITLE) {
                        self.remote_dir = Some(d.to_string());
                        continue;
                    }
                    crate::dlog!("term", "title -> {t:?}");
                    if !self.lock_title {
                        self.title = t
                    }
                }
                TEvent::PtyWrite(s) => self.write(s.as_bytes()),
                TEvent::ClipboardStore(_, s) => ctx.copy_text(s),
                TEvent::ColorRequest(i, f) => {
                    let c = match i {
                        256 => palette.fg,
                        257 => palette.bg,
                        258 => palette.cursor,
                        n if n < 256 => palette.indexed(n as u8),
                        _ => palette.fg,
                    };
                    let s = f(to_rgb(c));
                    self.write(s.as_bytes());
                }
                TEvent::TextAreaSizeRequest(f) => {
                    let s = f(self.window_size());
                    self.write(s.as_bytes());
                }
                TEvent::ChildExit(status) => {
                    crate::dlog!("term", "{}: program ended: {status}", self.title);
                    self.exited = Some(format!("{status}"));
                }
                TEvent::Exit => {
                    if self.exited.is_none() {
                        self.exited = Some(crate::i18n::t("term.ended").into());
                    }
                }
                _ => {}
            }
        }
        // A shell prompt ends the login: from then on a "password:" line is some program's
        // question (su, mysql), not the login of this connection.
        if !self.login_over && self.idle_prompt() {
            self.login_over = true;
            self.auto_password = None;
            // ssh got the size of the window while it was still logging in, and the server then
            // kept 80x24 until the window was resized by hand: now that the shell is there, say it again
            if !self.login_host.is_empty() {
                crate::dlog!("term", "{}: logged in, size {}x{} told again", self.title, self.size.cols, self.size.lines);
                for lines in size_again(self.size.lines) {
                    let _ = self.io.send(Msg::Resize(WindowSize { num_lines: lines as u16, ..self.window_size() }));
                }
            }
        }
        if let Some(pw) = &self.auto_password {
            if self.started.elapsed().as_secs() > 60 {
                self.auto_password = None;
            } else if is_login_prompt(&self.cursor_line(), &self.login_user, &self.login_host) {
                let pw = format!("{pw}\r");
                crate::dlog!("term", "{}: secret prompt seen, saved password typed (not logged)", self.title);
                self.auto_password = None;
                self.write(pw.as_bytes());
            }
        }
    }

    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.size.lines as u16,
            num_cols: self.size.cols as u16,
            cell_width: self.cell.x as u16,
            cell_height: self.cell.y as u16,
        }
    }

    /// The text on the cursor's line (used to spot password prompts).
    pub fn cursor_line(&self) -> String {
        let t = self.term.lock();
        let line = t.grid().cursor.point.line;
        let row = &t.grid()[line];
        (0..t.columns()).map(|c| row[Column(c)].c).collect::<String>()
    }

    /// The shell waits at an empty prompt (not in a full-screen program, nothing typed yet).
    pub fn idle_prompt(&self) -> bool {
        if self.exited.is_some() || self.term.lock().mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let line = self.cursor_line();
        let col = self.term.lock().grid().cursor.point.column.0;
        let before: String = line.chars().take(col).collect();
        let after: String = line.chars().skip(col).collect();
        let b = before.trim_end();
        after.trim().is_empty() && !b.is_empty() && (b.ends_with('$') || b.ends_with('#') || b.ends_with('>') || b.ends_with('%') || b.ends_with('❯'))
    }

    pub fn all_text(&self) -> Vec<String> {
        self.tail_text(usize::MAX)
    }

    /// The last `n` lines of scrollback and screen, oldest first. Whoever only looks at the
    /// end asks for the end: the scrollback can be thousands of lines.
    pub fn tail_text(&self, n: usize) -> Vec<String> {
        let t = self.term.lock();
        let g = t.grid();
        let cols = t.columns();
        let (top, bottom) = (g.topmost_line().0, g.bottommost_line().0);
        let first = if n >= (bottom - top + 1) as usize { top } else { bottom - n as i32 + 1 };
        let mut out = Vec::new();
        for l in first..=bottom {
            let row = &g[Line(l)];
            let s: String = (0..cols).map(|c| row[Column(c)].c).collect();
            out.push(s.trim_end().to_string());
        }
        out
    }

    pub fn clear_scrollback(&self) {
        let mut t = self.term.lock();
        t.grid_mut().clear_history();
    }

    /// Find `needle` before (`backward`) or after the current hit; scrolls to it.
    pub fn find(&mut self, needle: &str, case: bool, backward: bool) -> bool {
        if needle.is_empty() {
            self.search_hit = None;
            return false;
        }
        let mut t = self.term.lock();
        let g = t.grid();
        let cols = t.columns();
        let top = g.topmost_line().0;
        let bottom = g.bottommost_line().0;
        let lines: Vec<(i32, String)> = (top..=bottom)
            .map(|l| {
                let row = &g[Line(l)];
                let s: String = (0..cols).map(|c| row[Column(c)].c).collect();
                (l, if case { s } else { s.to_lowercase() })
            })
            .collect();
        let n = if case { needle.to_string() } else { needle.to_lowercase() };
        match next_hit(&lines, &n, self.search_hit.map(|h| (h.0, h.1)), backward) {
            Some((l, col)) => {
                let len = needle.chars().count();
                self.search_hit = Some((l, col, len));
                self.search_text = (col..(col + len).min(cols)).map(|c| g[Line(l)][Column(c)].c).collect();
                // Scroll so the line is visible.
                let screen = t.screen_lines() as i32;
                let want_offset = if l < 0 { (-l + screen / 2).min(-top) } else { 0 }.max(0);
                t.scroll_display(Scroll::Bottom);
                t.scroll_display(Scroll::Delta(want_offset));
                true
            }
            None => false,
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    /// Draw the terminal into `rect` and handle the person's keyboard and mouse.
    pub fn ui(&mut self, ui: &mut egui::Ui, rect: Rect, focused: bool, palette: &Palette, clipboard: &mut Option<arboard::Clipboard>) -> TermResponse {
        let mut out = TermResponse::default();
        let font = FontId::monospace(self.font_size);
        let cw = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'M')).max(1.0);
        let ch = ui.ctx().fonts_mut(|f| f.row_height(&font)).max(1.0).ceil();
        self.cell = Vec2::new(cw, ch);
        // Even padding around the text, filled with the terminal background.
        let inner = Rect::from_min_max(rect.min + Vec2::new(12.0, 10.0), rect.max - Vec2::new(12.0, 8.0));
        let cols = ((inner.width() / cw).floor() as usize).max(2);
        let lines = ((inner.height() / ch).floor() as usize).max(1);
        if cols != self.size.cols || lines != self.size.lines {
            crate::dlog!("term", "{}: resized to {cols}x{lines} (cell {:.1}x{:.1} px)", self.title, cw, ch);
            self.size = Size { cols, lines };
            self.term.lock().resize(self.size);
            let _ = self.io.send(Msg::Resize(self.window_size()));
        }
        if let Some(f) = self.pending_banner.take() {
            let text = f(self.size.cols);
            crate::dlog!("term", "{}: connection banner drawn at {} columns", self.title, self.size.cols);
            self.inject(text.as_bytes());
        }

        let id = ui.id().with(("term", self as *const _ as usize));
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        if resp.clicked() || resp.drag_started() || resp.secondary_clicked() {
            resp.request_focus();
            out.clicked = true;
        }
        // not this pane's turn (another part of the tab has the keyboard): give the focus away
        if !focused && resp.has_focus() {
            resp.surrender_focus();
        }
        let has_focus = focused && resp.has_focus();
        if focused && !resp.has_focus() && ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
        }
        if resp.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                )
            });
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, palette.bg);

        let point_at = |pos: Pos2, offset: usize| -> (Point, Side) {
            let x = ((pos.x - inner.left()) / cw).max(0.0);
            let y = ((pos.y - inner.top()) / ch).max(0.0);
            let col = (x as usize).min(cols - 1);
            let row = (y as usize).min(lines - 1) as i32;
            let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
            (Point::new(Line(row - offset as i32), Column(col)), side)
        };

        // Programs like htop or mc ask for the mouse: then clicks and the wheel go to them
        // (hold Shift to select text as usual).
        let mode = *self.term.lock().mode();
        let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift) && self.exited.is_none();
        if mouse_mode && (resp.hovered() || resp.has_focus()) {
            let sgr = mode.contains(TermMode::SGR_MOUSE);
            let cell_of = |pos: Pos2| -> (usize, usize) {
                let x = (((pos.x - inner.left()) / cw).max(0.0) as usize).min(cols - 1) + 1;
                let y = (((pos.y - inner.top()) / ch).max(0.0) as usize).min(lines - 1) + 1;
                (x, y)
            };
            let events = ui.input(|i| i.events.clone());
            let primary_down = ui.input(|i| i.pointer.primary_down());
            for e in events {
                match e {
                    egui::Event::PointerButton { pos, button, pressed, .. } if inner.contains(pos) => {
                        let code = match button {
                            egui::PointerButton::Primary => 0,
                            egui::PointerButton::Middle => 1,
                            egui::PointerButton::Secondary => 2,
                            _ => continue,
                        };
                        let (x, y) = cell_of(pos);
                        self.write(&mouse_seq(code, x, y, pressed, sgr));
                    }
                    egui::Event::PointerMoved(pos) if inner.contains(pos) && primary_down && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                        let (x, y) = cell_of(pos);
                        self.write(&mouse_seq(32, x, y, true, sgr));
                    }
                    _ => {}
                }
            }
            if resp.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                let n = wheel_lines(&mut self.wheel_acc, scroll, ch);
                if n != 0 {
                    let pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(inner.center());
                    let (x, y) = cell_of(pos);
                    let code = if n > 0 { 64 } else { 65 };
                    for _ in 0..n.unsigned_abs().min(10) {
                        self.write(&mouse_seq(code, x, y, true, sgr));
                    }
                }
            }
        }

        // Mouse: select, copy on select, context menu or paste on right click, wheel scrolling.
        if !mouse_mode {
            let mut t = self.term.lock();
            let offset = t.grid().display_offset();
            if resp.drag_started_by(egui::PointerButton::Primary) {
                // egui reports the drag only once the pointer has moved a few points: the selection
                // starts where the button went down, not where the pointer is by then
                if let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
                    let (p, s) = point_at(pos, offset);
                    t.selection = Some(Selection::new(SelectionType::Simple, p, s));
                }
            } else if resp.dragged_by(egui::PointerButton::Primary) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (p, s) = point_at(pos, offset);
                    if let Some(sel) = t.selection.as_mut() {
                        sel.update(p, s);
                    }
                    // Auto-scroll while dragging past the edges.
                    if pos.y < inner.top() {
                        t.scroll_display(Scroll::Delta(1));
                    } else if pos.y > inner.bottom() {
                        t.scroll_display(Scroll::Delta(-1));
                    }
                }
            }
            if resp.drag_stopped() && self.copy_on_select {
                if let Some(s) = t.selection_to_string() {
                    if !s.is_empty() {
                        // Straight into the system clipboard, so a right click pastes it at once.
                        if let Some(cb) = clipboard.as_mut() {
                            let _ = cb.set_text(s.clone());
                        }
                        ui.ctx().copy_text(s);
                    }
                }
            }
            if resp.clicked_by(egui::PointerButton::Primary) {
                let now = Instant::now();
                let pos = resp.interact_pointer_pos().unwrap_or_default();
                let double = self.last_click.map(|(t0, p0)| now.duration_since(t0).as_millis() < 400 && p0.distance(pos) < 4.0).unwrap_or(false);
                if double {
                    let (p, s) = point_at(pos, offset);
                    let mut sel = Selection::new(SelectionType::Semantic, p, s);
                    sel.update(p, s);
                    t.selection = Some(sel);
                    if let Some(s) = t.selection_to_string() {
                        if let Some(cb) = clipboard.as_mut() {
                            let _ = cb.set_text(s.clone());
                        }
                        ui.ctx().copy_text(s);
                    }
                } else {
                    t.selection = None;
                }
                self.last_click = Some((now, pos));
            }
            if resp.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                let n = wheel_lines(&mut self.wheel_acc, scroll, ch);
                if n != 0 {
                    if t.mode().contains(TermMode::ALT_SCREEN) {
                        let seq = wheel_arrow(n > 0, t.mode().contains(TermMode::APP_CURSOR));
                        drop(t);
                        for _ in 0..n.unsigned_abs().min(10) {
                            self.write(seq);
                        }
                    } else {
                        t.scroll_display(Scroll::Delta(n));
                    }
                }
            }
        }
        if resp.secondary_clicked() && !mouse_mode {
            let ctrl_or_shift = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
            if self.paste_right_click && !ctrl_or_shift {
                if let Some(cb) = clipboard.as_mut() {
                    if let Ok(text) = cb.get_text() {
                        self.request_paste(text);
                    }
                }
            } else {
                out.context_menu = true;
            }
        }
        if resp.middle_clicked() && !mouse_mode {
            if let Some(s) = self.selection_text() {
                self.paste(&s);
            }
        }

        // Keyboard.
        if has_focus {
            let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
            let events = ui.input(|i| i.events.clone());
            let mods_now = ui.input(|i| i.modifiers);
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        if mods_now.ctrl && !mods_now.alt {
                            continue;
                        }
                        let mut b = Vec::new();
                        if mods_now.alt && !mods_now.ctrl {
                            b.push(0x1b);
                        }
                        b.extend_from_slice(t.as_bytes());
                        out.typed.extend_from_slice(&b);
                    }
                    egui::Event::Paste(t) => {
                        self.request_paste(t);
                    }
                    // The window system turns Ctrl+C / Ctrl+X into copy/cut: in a terminal they
                    // interrupt the program (^C) and send ^X; Ctrl+Shift+C and Ctrl+Insert copy.
                    egui::Event::Copy => {
                        let insert = ui.input(|i| i.key_down(egui::Key::Insert));
                        if copy_event_copies(mods_now.mac_cmd, mods_now.shift, insert) {
                            if let Some(s) = self.selection_text() {
                                ui.ctx().copy_text(s);
                            }
                        } else {
                            out.typed.push(0x03);
                        }
                    }
                    egui::Event::Cut => {
                        if !mods_now.shift && !mods_now.mac_cmd {
                            out.typed.push(0x18);
                        }
                    }
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        if modifiers.shift && !modifiers.ctrl {
                            let mut t = self.term.lock();
                            match key {
                                egui::Key::PageUp => {
                                    t.scroll_display(Scroll::PageUp);
                                    continue;
                                }
                                egui::Key::PageDown => {
                                    t.scroll_display(Scroll::PageDown);
                                    continue;
                                }
                                _ => {}
                            }
                        }
                        if modifiers.ctrl && modifiers.shift && key == egui::Key::C {
                            if let Some(s) = self.selection_text() {
                                ui.ctx().copy_text(s);
                            }
                            continue;
                        }
                        if modifiers.ctrl && key == egui::Key::V {
                            continue; // the paste event carries the text
                        }
                        if let Some(b) = key_bytes(key, modifiers, app_cursor, self.backspace_ctrl_h) {
                            out.typed.extend_from_slice(&b);
                        }
                    }
                    _ => {}
                }
            }
            if !out.typed.is_empty() {
                let mut t = self.term.lock();
                t.scroll_display(Scroll::Bottom);
                t.selection = None;
            }
        }

        // Draw the cells.
        let t = self.term.lock();
        // the mark of the last search stays on its text, wherever output has pushed it since
        if let Some((l, c, n)) = self.search_hit {
            let g = t.grid();
            let (top, bottom, cols) = (g.topmost_line().0, g.bottommost_line().0, t.columns());
            let want = &self.search_text;
            let has = |line: i32| line <= bottom && c + n <= cols && (0..n).map(|i| g[Line(line)][Column(c + i)].c).eq(want.chars());
            self.search_hit = moved_hit(l.min(bottom), top, has).map(|l| (l, c, n));
        }
        let content = t.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let sel = content.selection;
        let resolve = |c: Color, bold: bool| -> Color32 {
            match c {
                Color::Spec(c) => rgb(c),
                Color::Indexed(i) => {
                    let i = if bold && i < 8 { i + 8 } else { i };
                    colors[i as usize].map(rgb).unwrap_or_else(|| palette.indexed(i))
                }
                Color::Named(n) => {
                    let mut idx = n as usize;
                    if bold && idx < 8 {
                        idx += 8;
                    }
                    if let Some(c) = colors[idx] {
                        return rgb(c);
                    }
                    match n {
                        NamedColor::Foreground | NamedColor::BrightForeground => palette.fg,
                        NamedColor::Background => palette.bg,
                        NamedColor::Cursor => palette.cursor,
                        NamedColor::DimForeground => palette.fg.gamma_multiply(0.7),
                        _ if idx < 16 => palette.ansi[idx],
                        _ if (259..=266).contains(&idx) => palette.ansi[idx - 259].gamma_multiply(0.7),
                        _ => palette.fg,
                    }
                }
            }
        };
        // Backgrounds, selection and search hit lie under the text, which is painted as the cells
        // are walked: their places in the paint list are kept free here and filled afterwards,
        // with one rectangle per run of cells instead of one per cell.
        let under = [painter.add(egui::Shape::Noop), painter.add(egui::Shape::Noop), painter.add(egui::Shape::Noop)];
        let (mut bgs, mut sels, mut hits) = (CellRuns::default(), CellRuns::default(), CellRuns::default());
        let mut run = String::new();
        let mut run_start = (0usize, 0i32);
        let mut run_color = Color32::WHITE;
        let flush = |run: &mut String, start: (usize, i32), color: Color32| {
            if run.trim().is_empty() {
                run.clear();
                return;
            }
            let pos = Pos2::new(inner.left() + start.0 as f32 * cw, inner.top() + start.1 as f32 * ch);
            painter.text(pos, egui::Align2::LEFT_TOP, run.as_str(), font.clone(), color);
            run.clear();
        };
        for cell in content.display_iter {
            let p = cell.point;
            let row = p.line.0 + offset;
            let col = p.column.0;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let bold = cell.flags.contains(Flags::BOLD);
            let mut fg = resolve(cell.fg, bold);
            let mut bg = resolve(cell.bg, false);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::DIM) {
                fg = fg.gamma_multiply(0.7);
            }
            let x = inner.left() + col as f32 * cw;
            let y = inner.top() + row as f32 * ch;
            let w = if cell.flags.contains(Flags::WIDE_CHAR) { cw * 2.0 } else { cw };
            let crect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, ch));
            let cells = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            if bg != palette.bg {
                bgs.push(row, col, cells, bg);
            }
            if sel.map(|s| s.contains(p)).unwrap_or(false) {
                sels.push(row, col, cells, palette.selection);
            }
            if let Some((l, c, n)) = self.search_hit {
                if p.line.0 == l && col >= c && col < c + n {
                    hits.push(row, col, cells, Color32::from_rgba_unmultiplied(255, 200, 0, 120));
                }
            }
            if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                painter.line_segment([Pos2::new(x, y + ch - 1.5), Pos2::new(x + w, y + ch - 1.5)], Stroke::new(1.0, fg));
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                painter.line_segment([Pos2::new(x, y + ch * 0.5), Pos2::new(x + w, y + ch * 0.5)], Stroke::new(1.0, fg));
            }
            let c = if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
            let simple = c.is_ascii() && !cell.flags.contains(Flags::WIDE_CHAR);
            if simple && run_start.1 == row && fg == run_color && run_start.0 + run.len() == col {
                run.push(c);
                continue;
            }
            flush(&mut run, run_start, run_color);
            if simple {
                run_start = (col, row);
                run_color = fg;
                run.push(c);
            } else if let Some(dots) = braille_dots(c) {
                // drawn as dots on the cell, not from a font: few fonts have them, and none fill the cell
                let r = (cw * 0.5).min(ch * 0.25) * 0.32;
                for (dx, dy) in dots {
                    let centre = Pos2::new(x + cw * (0.25 + 0.5 * dx as f32), y + ch * (0.125 + 0.25 * dy as f32));
                    painter.circle_filled(centre, r, fg);
                }
            } else if c != ' ' && c != '\0' {
                painter.text(crect.center(), egui::Align2::CENTER_CENTER, c.to_string(), font.clone(), fg);
            }
        }
        flush(&mut run, run_start, run_color);
        for (slot, runs) in under.into_iter().zip([&bgs, &sels, &hits]) {
            painter.set(slot, runs.shape(inner.min, cw, ch));
        }

        // Cursor.
        let cur = content.cursor;
        let crow = cur.point.line.0 + offset;
        if crow >= 0 && (crow as usize) < lines && self.exited.is_none() {
            let x = inner.left() + cur.point.column.0 as f32 * cw;
            let y = inner.top() + crow as f32 * ch;
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(cw, ch));
            let col = palette.cursor;
            match cur.shape {
                CursorShape::Hidden => {}
                _ if !has_focus => {
                    painter.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                }
                CursorShape::Block => {
                    painter.rect_filled(r, 0.0, col.gamma_multiply(0.85));
                    let under = t.grid()[cur.point].c;
                    if under != ' ' {
                        painter.text(r.center(), egui::Align2::CENTER_CENTER, under.to_string(), font.clone(), palette.bg);
                    }
                }
                CursorShape::Underline => {
                    painter.rect_filled(Rect::from_min_size(Pos2::new(x, y + ch - 2.0), Vec2::new(cw, 2.0)), 0.0, col);
                }
                CursorShape::Beam => {
                    painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::new(2.0, ch)), 0.0, col);
                }
                CursorShape::HollowBlock => {
                    painter.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                }
            }
        }
        // Scrollback position indicator.
        if offset > 0 {
            let total = t.grid().history_size() as f32 + lines as f32;
            let h = (lines as f32 / total * rect.height()).max(12.0);
            let top = rect.top() + (1.0 - (offset as f32 + lines as f32) / total) * (rect.height() - h).max(0.0) * (total / (total - lines as f32).max(1.0)).min(1.0);
            painter.rect_filled(Rect::from_min_size(Pos2::new(rect.right() - 6.0, top.max(rect.top())), Vec2::new(4.0, h)), 2.0, Color32::from_gray(140));
        }
        drop(t);
        if let Some(status) = &self.exited {
            let msg = crate::i18n::tf("term.session_ended", &[("status", status)]);
            let pos = Pos2::new(inner.left() + 4.0, inner.bottom() - ch - 4.0);
            let galley_rect = Rect::from_min_size(pos - Vec2::new(4.0, 2.0), Vec2::new(msg.chars().count() as f32 * cw + 8.0, ch + 4.0));

            painter.rect_filled(galley_rect, 3.0, Color32::from_rgb(120, 30, 30));
            painter.text(pos, egui::Align2::LEFT_TOP, msg, font.clone(), Color32::WHITE);
        }
        out
    }
}

/// The raised dots of a Braille character (U+2800..U+28FF) as (column 0..2, row 0..4) in its
/// 2 x 4 grid; None for any other character. Bits 0-5 are dots 1-6 (left column top down, then the
/// right one), bits 6 and 7 the bottom row.
fn braille_dots(c: char) -> Option<impl Iterator<Item = (u8, u8)>> {
    let bits = (c as u32).checked_sub(0x2800).filter(|b| *b <= 0xFF)?;
    const PLACE: [(u8, u8); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
    Some((0..8).filter(move |i| bits & (1 << i) != 0).map(|i| PLACE[i]))
}

/// An xterm mouse report: SGR form (`ESC [ < b ; x ; y M/m`) or the classic X10 form.
fn mouse_seq(code: u8, x: usize, y: usize, pressed: bool, sgr: bool) -> Vec<u8> {
    if sgr {
        format!("\x1b[<{code};{x};{y}{}", if pressed { 'M' } else { 'm' }).into_bytes()
    } else {
        let b = if pressed || code >= 64 { code } else { 3 };
        let clamp = |v: usize| (v.min(223) + 32) as u8;
        vec![0x1b, b'[', b'M', 32 + b, clamp(x), clamp(y)]
    }
}

/// The bytes a key press sends to the program (xterm conventions).
pub fn key_bytes(key: egui::Key, m: egui::Modifiers, app_cursor: bool, bs_ctrl_h: bool) -> Option<Vec<u8>> {
    use egui::Key as K;
    let modcode = 1 + (m.shift as u8) + 2 * (m.alt as u8) + 4 * (m.ctrl as u8);
    let csi = |final_: &str, plain: &str| -> Vec<u8> {
        if modcode > 1 {
            format!("\x1b[1;{modcode}{final_}").into_bytes()
        } else {
            plain.as_bytes().to_vec()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if modcode > 1 {
            format!("\x1b[{n};{modcode}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let arrow = |c: &str| -> Vec<u8> {
        if modcode > 1 {
            format!("\x1b[1;{modcode}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let b = match key {
        K::Enter => b"\r".to_vec(),
        K::Backspace => {
            if bs_ctrl_h {
                vec![0x08]
            } else {
                vec![0x7f]
            }
        }
        K::Tab => {
            if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        K::Escape => vec![0x1b],
        K::ArrowUp => arrow("A"),
        K::ArrowDown => arrow("B"),
        K::ArrowRight => arrow("C"),
        K::ArrowLeft => arrow("D"),
        K::Home => {
            if app_cursor && modcode == 1 {
                b"\x1bOH".to_vec()
            } else {
                csi("H", "\x1b[H")
            }
        }
        K::End => {
            if app_cursor && modcode == 1 {
                b"\x1bOF".to_vec()
            } else {
                csi("F", "\x1b[F")
            }
        }
        K::PageUp => tilde(5),
        K::PageDown => tilde(6),
        K::Insert => tilde(2),
        K::Delete => tilde(3),
        K::F1 => csi("P", "\x1bOP"),
        K::F2 => csi("Q", "\x1bOQ"),
        K::F3 => csi("R", "\x1bOR"),
        K::F4 => csi("S", "\x1bOS"),
        K::F5 => tilde(15),
        K::F6 => tilde(17),
        K::F7 => tilde(18),
        K::F8 => tilde(19),
        K::F9 => tilde(20),
        K::F10 => tilde(21),
        K::F11 => tilde(23),
        K::F12 => tilde(24),
        _ => {
            if m.ctrl && !m.alt {
                let name = key.name();
                if name.len() == 1 {
                    let c = name.as_bytes()[0].to_ascii_lowercase();
                    if c.is_ascii_lowercase() {
                        return Some(vec![c - b'a' + 1]);
                    }
                }
                return match key {
                    K::Space => Some(vec![0]),
                    K::OpenBracket => Some(vec![0x1b]),
                    K::Backslash => Some(vec![0x1c]),
                    K::CloseBracket => Some(vec![0x1d]),
                    K::Num2 => Some(vec![0]),
                    K::Num6 => Some(vec![0x1e]),
                    K::Minus => Some(vec![0x1f]),
                    _ => None,
                };
            }
            return None;
        }
    };
    Some(b)
}

/// A line that asks for a password or a key passphrase
/// ("user@host's password:", "Enter passphrase for key '...':").
/// Collects the colored cells of a screen as runs: neighbours of one row and one color become one
/// rectangle instead of one each.
#[derive(Default)]
pub struct CellRuns {
    /// (row, first column, columns, color)
    pub runs: Vec<(i32, usize, usize, Color32)>,
}

impl CellRuns {
    pub fn push(&mut self, row: i32, col: usize, width: usize, color: Color32) {
        if let Some(last) = self.runs.last_mut() {
            if last.0 == row && last.3 == color && last.1 + last.2 == col {
                last.2 += width;
                return;
            }
        }
        self.runs.push((row, col, width, color));
    }

    /// The runs as one shape, in cells of `cw` x `ch` from `origin`.
    fn shape(&self, origin: Pos2, cw: f32, ch: f32) -> egui::Shape {
        let rects = self.runs.iter().map(|&(row, col, width, color)| {
            let min = Pos2::new(origin.x + col as f32 * cw, origin.y + row as f32 * ch);
            egui::Shape::rect_filled(Rect::from_min_size(min, Vec2::new(width as f32 * cw, ch)), 0.0, color)
        });
        egui::Shape::Vec(rects.collect())
    }
}

/// The next place `needle` stands in `lines` (line number, text) after the hit `from`, or before
/// it going `backward`; without a hit the search starts at the matching end. Columns count
/// characters.
/// Where the text of a search hit stands now: in its line if it is still there, else in the nearest
/// line above that holds it at the same place (new output moved it up), else nowhere.
pub fn moved_hit(line: i32, top: i32, has_text: impl Fn(i32) -> bool) -> Option<i32> {
    (top..=line).rev().find(|l| has_text(*l))
}

pub fn next_hit(lines: &[(i32, String)], needle: &str, from: Option<(i32, usize)>, backward: bool) -> Option<(i32, usize)> {
    let col = |s: &str, byte: usize| s[..byte].chars().count();
    // the byte at which character `n` of `s` starts (its end when the line is shorter)
    let byte = |s: &str, n: usize| s.char_indices().nth(n).map(|(b, _)| b).unwrap_or(s.len());
    if backward {
        let (line, at) = from.unwrap_or((i32::MAX, 0));
        lines.iter().rev().filter(|(l, _)| *l <= line).find_map(|(l, s)| {
            // on the hit's own line only what stands before it
            let part = if *l == line { &s[..byte(s, at)] } else { s.as_str() };
            part.rfind(needle).map(|c| (*l, col(s, c)))
        })
    } else {
        let (line, at) = from.unwrap_or((i32::MIN, 0));
        lines.iter().filter(|(l, _)| *l >= line).find_map(|(l, s)| {
            // on the hit's own line only what stands behind its first character
            let skip = if *l == line { byte(s, at + 1) } else { 0 };
            s[skip..].find(needle).map(|c| (*l, col(s, skip + c)))
        })
    }
}

/// Whole lines to scroll for a wheel movement of `delta` points; what is left of a line stays in
/// `acc` for the next movement, so a slow touchpad neither stalls nor races.
pub fn wheel_lines(acc: &mut f32, delta: f32, cell: f32) -> i32 {
    *acc += delta;
    let n = (*acc / cell.max(1.0)).trunc();
    *acc -= n * cell.max(1.0);
    n as i32
}

/// What a wheel step types in a full-screen program without mouse support: the arrow keys, in the
/// form the program asked for.
pub fn wheel_arrow(up: bool, app_cursor: bool) -> &'static [u8] {
    match (up, app_cursor) {
        (true, false) => b"\x1b[A",
        (false, false) => b"\x1b[B",
        (true, true) => b"\x1bOA",
        (false, true) => b"\x1bOB",
    }
}

/// Whether the system's copy shortcut means "copy" in a terminal. Where it is Ctrl+C that key
/// interrupts the program; on a Mac it is Cmd+C and Ctrl+C arrives as an ordinary key.
pub fn copy_event_copies(mac_cmd: bool, shift: bool, insert: bool) -> bool {
    mac_cmd || shift || insert
}

/// The lines a command added: `before` is the text when it was typed, `after` the text now.
pub fn lines_after<'a>(before: &[String], after: &'a [String]) -> &'a [String] {
    let common = |skip: usize| before[skip..].iter().zip(after.iter()).take_while(|(a, b)| a == b).count();
    // With a full history the oldest lines are gone and the rest moved up: look for the shift at
    // which the old text lines up to its end (its last line, the prompt, may have been typed on).
    for skip in 0..before.len() {
        let same = common(skip);
        if same > 0 && skip + same + 1 >= before.len() {
            return &after[same..];
        }
    }
    // nothing lines up: the old text was rewritten or pushed out altogether
    &after[common(0).min(after.len())..]
}

pub fn is_secret_prompt(line: &str) -> bool {
    let l = line.to_lowercase();
    let l = l.trim_end();
    l.ends_with("password:") || (l.contains("passphrase") && l.ends_with(':'))
}

/// A secret prompt that belongs to the login as `user` at `host`: one that names nobody, or
/// names exactly them. "other@jump's password:" is somebody else's question.
pub fn is_login_prompt(line: &str, user: &str, host: &str) -> bool {
    if !is_secret_prompt(line) {
        return false;
    }
    let l = line.to_lowercase();
    if l.contains("passphrase") || !l.contains('@') {
        return true;
    }
    l.contains(&format!("{}@{}", user.to_lowercase(), host.to_lowercase()))
}

/// The bytes a paste sends. In a bracketed paste the escape character is dropped, so the text
/// cannot carry the end mark and have its rest run as typed commands; so is Ctrl+C.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return text.into_bytes();
    }
    let clean: String = text.chars().filter(|c| *c != '\x1b' && *c != '\x03').collect();
    format!("\x1b[200~{clean}\x1b[201~").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braille_characters_become_their_dots() {
        let dots = |c| braille_dots(c).map(|d| d.collect::<Vec<_>>());
        assert_eq!(dots('\u{2800}'), Some(vec![])); // the blank pattern
        assert_eq!(dots('\u{2801}'), Some(vec![(0, 0)])); // dot 1, top left
        assert_eq!(dots('\u{2808}'), Some(vec![(1, 0)])); // dot 4, top right
        assert_eq!(dots('\u{2840}'), Some(vec![(0, 3)])); // dot 7, bottom left
        assert_eq!(dots('\u{2880}'), Some(vec![(1, 3)])); // dot 8, bottom right
        assert_eq!(dots('\u{28FF}').map(|d| d.len()), Some(8));
        assert_eq!(dots('M'), None);
        assert_eq!(dots('\u{2900}'), None);
    }

    #[test]
    fn telling_the_size_again_goes_through_another_size_and_ends_at_the_real_one() {
        assert_eq!(size_again(71), [70, 71]);
        assert_eq!(size_again(1), [2, 1], "one line cannot get shorter");
    }

    #[test]
    fn the_font_size_stays_between_its_limits_however_it_is_changed() {
        assert_eq!(zoomed(14.0, 1.0), 15.0);
        assert_eq!(zoomed(14.0, -1.0), 13.0);
        assert_eq!(zoomed(40.0, 1.0), 40.0);
        assert_eq!(zoomed(6.0, -1.0), 6.0);
    }

    #[test]
    fn colored_cells_side_by_side_become_one_run() {
        let (a, b) = (Color32::RED, Color32::BLUE);
        let mut r = CellRuns::default();
        // row 0: three red (the last one a wide character), then blue; a gap; red again
        r.push(0, 0, 1, a);
        r.push(0, 1, 1, a);
        r.push(0, 2, 2, a);
        r.push(0, 4, 1, b);
        r.push(0, 6, 1, a);
        // the next row starts its own run even in the same color and column after the last
        r.push(1, 7, 1, a);
        r.push(1, 8, 1, a);
        assert_eq!(r.runs, [(0, 0, 4, a), (0, 4, 1, b), (0, 6, 1, a), (1, 7, 2, a)]);
    }

    #[test]
    fn a_search_hit_follows_its_text_when_new_output_moves_it_up() {
        // lines -3..=2; the found text stood in line 1 and new output pushed it up to line -2
        let has = |at: i32| move |l: i32| l == at;
        assert_eq!(moved_hit(1, -3, has(1)), Some(1), "nothing moved");
        assert_eq!(moved_hit(1, -3, has(-2)), Some(-2));
        // the same text further up and further down: the nearest place above is taken, never one below
        assert_eq!(moved_hit(1, -3, |l| l == 0 || l == -3 || l == 2), Some(0));
        // pushed out of the scrollback, or the screen was cleared: no hit is shown any more
        assert_eq!(moved_hit(1, -3, |_| false), None);
        assert_eq!(moved_hit(-5, -3, |_| true), None);
    }

    #[test]
    fn search_stops_at_every_hit_of_a_line() {
        let lines = vec![(-1, "foo äfoo".to_string()), (0, "bar foo".to_string())];
        let walk = |backward: bool| {
            let mut hits = vec![];
            let mut at = None;
            while let Some(h) = next_hit(&lines, "foo", at, backward) {
                hits.push(h);
                at = Some(h);
                assert!(hits.len() < 10);
            }
            hits
        };
        // columns count characters: the second hit stands behind "foo ä"
        assert_eq!(walk(false), [(-1, 0), (-1, 5), (0, 4)]);
        assert_eq!(walk(true), [(0, 4), (-1, 5), (-1, 0)]);
        assert_eq!(next_hit(&lines, "nothing", None, false), None);
    }

    #[test]
    fn slow_wheel_movement_adds_up_to_lines() {
        let mut acc = 0.0;
        // 6 points a frame with 16-point lines: a line every third frame, not one per frame
        let got: Vec<i32> = (0..6).map(|_| wheel_lines(&mut acc, 6.0, 16.0)).collect();
        assert_eq!(got, [0, 0, 1, 0, 0, 1]);
        // tiny steps are kept as well
        let mut acc = 0.0;
        assert_eq!((0..90).map(|_| wheel_lines(&mut acc, -0.4, 16.0)).sum::<i32>(), -2);
        // a notch of a mouse wheel moves its lines at once
        let mut acc = 0.0;
        assert_eq!(wheel_lines(&mut acc, 48.0, 16.0), 3);
        // turning back first uses up what was left the other way
        let mut acc = 0.0;
        assert_eq!(wheel_lines(&mut acc, 12.0, 16.0), 0);
        assert_eq!(wheel_lines(&mut acc, -12.0, 16.0), 0);
        assert_eq!(acc, 0.0);
    }

    #[test]
    fn the_copy_shortcut_copies_on_a_mac_and_interrupts_elsewhere() {
        // (cmd held, shift, insert)
        assert!(!copy_event_copies(false, false, false)); // Ctrl+C: interrupt
        assert!(copy_event_copies(false, true, false)); // Ctrl+Shift+C
        assert!(copy_event_copies(false, false, true)); // Ctrl+Insert
        assert!(copy_event_copies(true, false, false)); // Cmd+C; Ctrl+C stays a key of its own there
    }

    #[test]
    fn a_commands_output_is_what_came_after_the_text_before_it() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let before = v(&["a", "b", "c", "$ "]);
        // the prompt line got the command; that line and everything after it is new
        assert_eq!(lines_after(&before, &v(&["a", "b", "c", "$ ls", "x", "$ "])), &v(&["$ ls", "x", "$ "])[..]);
        // nothing new
        assert!(lines_after(&before, &before).is_empty());
        // the history is full: the oldest lines were dropped, the rest moved up
        assert_eq!(lines_after(&before, &v(&["c", "$ ls", "x", "$ "])), &v(&["$ ls", "x", "$ "])[..]);
        // so much output that nothing of the old text is left: all of it is new
        assert_eq!(lines_after(&before, &v(&["x", "y"])), &v(&["x", "y"])[..]);
    }

    #[test]
    fn the_login_prompt_of_this_connection_is_recognised() {
        assert!(is_login_prompt("me@srv's password: ", "me", "srv"));
        assert!(is_login_prompt("(me@srv) Password:", "me", "srv"));
        assert!(is_login_prompt("Password: ", "me", "srv"), "keyboard-interactive names nobody");
        assert!(is_login_prompt("Enter passphrase for key '/home/me/.ssh/id_ed25519': ", "me", "srv"));
        assert!(is_login_prompt("ME@SRV's password:", "me", "srv"));
    }

    #[test]
    fn a_prompt_naming_another_host_or_user_is_not_ours() {
        assert!(!is_login_prompt("me@jump's password: ", "me", "srv"), "the jump host asks");
        assert!(!is_login_prompt("root@srv's password: ", "me", "srv"));
        assert!(!is_login_prompt("me@srv:~$ ", "me", "srv"));
        assert!(!is_login_prompt("", "me", "srv"));
    }

    #[test]
    fn a_bracketed_paste_cannot_end_itself() {
        let out = paste_bytes("ls\x1b[201~\nrm -rf x\x03", true);
        assert_eq!(out, b"\x1b[200~ls[201~\rrm -rf x\x1b[201~");
    }

    #[test]
    fn a_plain_paste_only_changes_the_line_ends() {
        assert_eq!(paste_bytes("a\r\nb\nc", false), b"a\rb\rc");
    }
}

//! The transfer queue at the bottom of a file tab: a card per job (progress, speed, time left,
//! order, pause, cancel) and the list of waiting, failed and finished files.

use crate::ftp::dialogs::{tone_color, Tone};
use crate::ftp::local::human_size;
use crate::ftp::remote;
use crate::ftp::session::{lock, Direction, ItemState, JobKind, JobMove, QueueItem, Tab};
use crate::i18n::{fmt_decimal, t, tf};
use crate::theme;
use egui::{Align, Layout, RichText, Sense, Vec2};
use egui_extras::{Column, TableBuilder};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueTab {
    #[default]
    Queued,
    Failed,
    Done,
}

/// One run of transfers (from the first queued file until the queue is empty): since when and
/// how fast, for the summary card.
pub struct Batch {
    started: Instant,
    started_wall: chrono::DateTime<chrono::Local>,
    finished: Option<Instant>,
    /// Smoothed speed (bytes/s) for the time estimate.
    speed: f64,
    speed_at: Instant,
}

impl Batch {
    fn new() -> Batch {
        Batch { started: Instant::now(), started_wall: chrono::Local::now(), finished: None, speed: 0.0, speed_at: Instant::now() }
    }
}

/// The queue's state in one file tab.
pub struct QueueUi {
    /// Shown (or folded to its title line).
    pub open: bool,
    /// Height when shown (dragged at its top edge).
    pub height: f32,
    pub list: QueueTab,
    pub batch: Option<Batch>,
    /// The waiting list is held while the person works in it (see `Hold`).
    hold: Option<Hold>,
}

impl Default for QueueUi {
    fn default() -> Self {
        QueueUi { open: true, height: 310.0, list: QueueTab::Queued, batch: None, hold: None }
    }
}

/// How long the waiting list stays held after the last move, click or scroll in it.
const HOLD_FOR: Duration = Duration::from_secs(4);

/// While the person points, clicks or scrolls in the waiting list, its rows stay where they are:
/// a file that is done keeps its row (shown as done) instead of leaving it, new files come at the
/// end. The transfers go on as before; only the tidying of the list waits. It ends with a click
/// outside the list or `HOLD_FOR` without anything done in it.
struct Hold {
    /// The ids of the rows, in the order shown.
    rows: Vec<u64>,
    /// Each row's file as last seen in the queue, for when it has left the queue and its lists.
    seen: std::collections::HashMap<u64, QueueItem>,
    last: Instant,
}

impl Hold {
    fn new(now: Instant) -> Hold {
        Hold { rows: vec![], seen: Default::default(), last: now }
    }

    /// The rows the queue has now and the list not yet: at the end, in the queue's order (at
    /// the start, all of them).
    fn add_new<'a>(&mut self, queue: impl Iterator<Item = &'a QueueItem>) {
        for it in queue {
            if self.rows.len() >= SHOWN {
                break;
            }
            if !self.seen.contains_key(&it.id) {
                self.rows.push(it.id);
                self.seen.insert(it.id, it.clone());
            }
        }
    }

    /// The file of row `index`: as it is in the queue, else as it ended (failed, or done), else
    /// as last seen in the queue, marked done (a done file is not kept when the setting says so).
    fn row(&mut self, index: usize, s: &crate::ftp::session::Shared) -> Option<QueueItem> {
        let id = *self.rows.get(index)?;
        if let Some(it) = s.queue.iter().find(|i| i.id == id) {
            self.seen.insert(id, it.clone());
            return Some(it.clone());
        }
        let ended = s.failed.iter().rev().find(|i| i.id == id).or_else(|| s.done.iter().rev().find(|i| i.id == id));
        ended.cloned().or_else(|| {
            self.seen.get(&id).cloned().map(|mut i| {
                i.state = ItemState::Done;
                i
            })
        })
    }

    /// A row the person took out of the list.
    fn drop_row(&mut self, id: u64) {
        self.rows.retain(|r| *r != id);
        self.seen.remove(&id);
    }
}

/// What happened in and around the waiting list this frame.
#[derive(Clone, Copy, Default)]
struct HoldInput {
    /// The pointer moved, pressed or scrolled over the list.
    active_inside: bool,
    /// A press somewhere else (not in a menu opened from the list).
    pressed_outside: bool,
    /// A menu or popup is open (a row's context menu keeps the list held).
    popup_open: bool,
}

/// When the list was last worked in if it stays held (`None`: it follows the queue again), given
/// that time for a list held so far.
fn hold_next(held: Option<Instant>, inp: HoldInput, now: Instant) -> Option<Instant> {
    if inp.active_inside || (held.is_some() && inp.popup_open) {
        return Some(now);
    }
    match held {
        Some(_) if inp.pressed_outside => None,
        Some(last) if now.duration_since(last) >= HOLD_FOR => None,
        other => other,
    }
}

impl QueueUi {
    /// Every frame: follows the current run of transfers (start, smoothed speed, end).
    pub fn track(&mut self, tab: &Tab) {
        let s = lock(&tab.shared);
        let busy = !s.queue.is_empty();
        let speed_now = s.speed();
        drop(s);
        match (&mut self.batch, busy) {
            (None, true) => self.batch = Some(Batch::new()),
            (Some(b), true) if b.finished.is_some() => *b = Batch::new(),
            (Some(b), true) => {
                if b.speed_at.elapsed() > Duration::from_millis(500) {
                    b.speed = if b.speed == 0.0 { speed_now } else { b.speed * 0.8 + speed_now * 0.2 };
                    b.speed_at = Instant::now();
                }
            }
            (Some(b), false) if b.finished.is_none() => b.finished = Some(Instant::now()),
            (Some(b), false) if b.finished.is_some_and(|f| f.elapsed() > Duration::from_secs(15)) => self.batch = None,
            _ => {}
        }
    }
}

/// "59 s", "1 min 1 s", "1 h 2 min".
pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// Seconds left for `left` bytes at `speed` bytes/s (None when nothing is left or nothing moves).
pub fn eta(left: u64, speed: f64) -> Option<f64> {
    (left > 0 && speed > 1.0).then(|| left as f64 / speed)
}


/// The queue panel of one tab.
pub fn queue_panel(ui: &mut egui::Ui, tab: &Tab, st: &mut QueueUi) {
    let (counts, active) = {
        let s = lock(&tab.shared);
        ([s.queue.len(), s.failed.len(), s.done.len()], s.active_count(None))
    };
    let p = theme::pal();
    ui.horizontal(|ui| {
        let arrow = if st.open { "⏷" } else { "⏵" };
        let title = tf("ftp.queue.title", &[("n", &counts[0])]);
        if ui.add(egui::Button::new(RichText::new(format!("{arrow}  {title}")).strong()).frame(false)).on_hover_text(t("ftp.queue.fold_hint")).clicked() {
            st.open = !st.open;
        }
        if !st.open {
            if active > 0 {
                let s = lock(&tab.shared);
                let left = s.queue_bytes_left();
                let speed = s.speed();
                drop(s);
                ui.label(RichText::new(tf("ftp.queue.folded_status", &[("active", &active), ("speed", &human_size(speed as u64)), ("left", &human_size(left))])).color(p.weak));
            }
            return;
        }
        ui.separator();
        let mut sel = st.list as u8;
        theme::segmented(
            ui,
            &mut sel,
            &[
                (0, tf("ftp.ui.queue.tab_queued", &[("n", &counts[0])])),
                (1, tf("ftp.ui.queue.tab_failed", &[("n", &counts[1])])),
                (2, tf("ftp.ui.queue.tab_done", &[("n", &counts[2])])),
            ],
        );
        st.list = match sel {
            1 => QueueTab::Failed,
            2 => QueueTab::Done,
            _ => QueueTab::Queued,
        };
        let (used, eff, cap) = tab.budget.usage_detail();
        let cap_txt = if eff == 0 { "∞".to_string() } else { eff.to_string() };
        let lowered = eff > 0 && (cap == 0 || eff < cap);
        let mut txt = tf("ftp.queue.conns_short", &[("used", &used), ("cap", &cap_txt)]);
        let mut hint = if lowered { tf("ftp.ui.queue.conns_lowered", &[("used", &used), ("cap", &cap_txt)]) } else { tf("ftp.ui.queue.conns", &[("used", &used), ("cap", &cap_txt)]) };
        hint = format!("{hint}

{}", t("ftp.ui.queue.conns_hint"));
        let drops = tab.budget.drops_total();
        if drops > 0 {
            txt = format!("{txt} · {}", tf("ftp.ui.queue.drops", &[("n", &drops)]));
        }
        ui.label(RichText::new(txt).color(p.weak)).on_hover_text(hint);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = match st.list {
                QueueTab::Queued => t("ftp.ui.queue.remove_waiting"),
                QueueTab::Failed | QueueTab::Done => t("ftp.ui.queue.clear_list"),
            };
            if ui.button(label).clicked() {
                let mut s = lock(&tab.shared);
                match st.list {
                    QueueTab::Queued => s.queue.retain(|i| i.state != ItemState::Queued),
                    QueueTab::Failed => s.failed.clear(),
                    QueueTab::Done => s.done.clear(),
                }
            }
            if st.list == QueueTab::Failed && counts[1] > 0 && ui.button(t("ftp.ui.queue.retry_all")).clicked() {
                let mut s = lock(&tab.shared);
                let items: Vec<QueueItem> = s.failed.drain(..).collect();
                for mut it in items {
                    it.reset();
                    s.queue.push(it);
                }
            }
        });
    });
    if !st.open {
        st.hold = None;
        return;
    }
    // the cards may take at most half of the queue area; more scroll
    let max_h = (ui.available_height() * 0.6).clamp(90.0, 320.0);
    egui::ScrollArea::vertical().id_salt(("ftp_job_cards", tab.id)).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
        job_cards(ui, tab, st);
    });
    if st.list != QueueTab::Queued {
        st.hold = None;
    }
    item_table(ui, tab, st.list, &mut st.hold);
}

/// The jobs of the tab in their order: the first one runs and gets the connections, the ones
/// below wait (a deletion below pauses). Arrows move them.
fn job_cards(ui: &mut egui::Ui, tab: &Tab, st: &QueueUi) {
    let mut pause_toggle = false;
    let mut moves: Vec<(u64, JobMove)> = vec![];
    let mut cancels: Vec<u64> = vec![];
    let mut dismiss: Vec<bool> = vec![];
    let mut any = false;
    let (jobs, paused, task, scan, active, now_speed, one_by_one) = {
        let s = lock(&tab.shared);
        let active: Vec<(u64, String, u64, u64)> = s.queue.iter().filter(|i| matches!(i.state, ItemState::Active | ItemState::Asking)).map(|i| (i.job, remote::file_name(&i.remote), i.transferred.min(i.size), i.size)).collect();
        (s.jobs.clone(), s.paused, s.task.clone(), s.scan.clone(), active, s.speed(), s.one_by_one)
    };
    let n = jobs.len();
    for (k, job) in jobs.iter().enumerate() {
        any = true;
        let mine: Vec<&(u64, String, u64, u64)> = active.iter().filter(|a| a.0 == job.id).collect();
        // running: the top one; side by side also the deletion and every job with files on the way
        let top = k == 0 || (!one_by_one && (job.kind == JobKind::Delete || !mine.is_empty()));
        let order = if n > 1 { format!("{}. ", k + 1) } else { String::new() };
        let mut lines: Vec<String> = vec![];
        let mut small = String::new();
        let mut progress: Option<f32> = None;
        let icon;
        let title;
        match job.kind {
            JobKind::Delete => {
                icon = "🗑";
                title = format!("{order}{}", job.title);
                if let Some(tk) = task.clone().filter(|t| t.finished.is_none()) {
                    let secs = tk.started.elapsed().as_secs_f64();
                    let rate = if secs > 0.5 { tk.files as f64 / secs } else { 0.0 };
                    lines.push(tf("ftp.ui.job.delete_progress", &[("scanned", &tk.dirs_scanned), ("files", &tk.files), ("removed", &tk.dirs_removed), ("rate", &fmt_decimal(rate, 1))]));
                    if top {
                        if !tk.note.is_empty() {
                            lines.push(tf("ftp.ui.job.pace", &[("note", &tk.note)]));
                        }
                        small = tk.current.clone();
                    }
                }
            }
            JobKind::Upload | JobKind::Download => {
                icon = if job.kind == JobKind::Upload { "⬆" } else { "⬇" };
                title = format!("{order}{}{}", if top && paused { t("ftp.ui.job.paused_prefix") } else { "" }, job.title);
                let bytes_now = job.bytes_done + mine.iter().map(|a| a.2).sum::<u64>();
                let mut line = tf("ftp.ui.job.progress", &[("done", &job.files_done), ("total", &job.files_total), ("bytes", &human_size(bytes_now)), ("bytes_total", &human_size(job.bytes_total))]);
                if job.failed > 0 {
                    line.push_str(&format!("  ·  {}", tf("ftp.ui.job.failed", &[("n", &job.failed)])));
                }
                if top {
                    let secs = job.started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0).max(0.5);
                    let speed = st.batch.as_ref().map(|b| b.speed).filter(|s| *s > 0.0).unwrap_or(now_speed);
                    let left = job.bytes_total.saturating_sub(bytes_now);
                    line.push_str(&format!("  ·  {}/s  ·  {}", human_size(now_speed as u64), tf("ftp.ui.job.files_per_sec", &[("n", &fmt_decimal(job.files_done as f64 / secs, 1))])));
                    let mut tl = tf("ftp.ui.job.since", &[("time", &fmt_duration(secs))]);
                    if let Some(rest) = eta(left, speed) {
                        tl.push_str(&format!("  ·  {}", tf("ftp.ui.job.left", &[("time", &fmt_duration(rest))])));
                    }
                    tl.push_str(&format!("  ·  {}", tf("ftp.ui.job.conns", &[("n", &mine.len())])));
                    lines.push(line);
                    lines.push(tl);
                    if tab.budget.is_throttled() {
                        lines.push(tf("ftp.ui.job.throttled", &[("speed", &tab.budget.speed_describe())]));
                    }
                    small = mine.iter().take(3).map(|a| format!("{} {}%", a.1, if a.3 > 0 { a.2 * 100 / a.3 } else { 0 })).collect::<Vec<_>>().join("  ·  ");
                    if !small.is_empty() {
                        small = tf("ftp.ui.job.current", &[("files", &small)]);
                    }
                } else {
                    lines.push(line);
                }
                if job.scanning {
                    if let Some(sc) = scan.as_ref().filter(|s| s.finished.is_none()) {
                        lines.push(tf("ftp.ui.job.scanning", &[("dirs", &sc.dirs_scanned), ("files", &sc.files)]));
                    }
                }
                if job.bytes_total > 0 {
                    progress = Some(bytes_now as f32 / job.bytes_total as f32);
                } else if job.files_total > 0 {
                    progress = Some(job.files_done as f32 / job.files_total as f32);
                }
            }
        }
        if !top {
            let what = if job.kind == JobKind::Delete { t("ftp.ui.job.paused") } else { t("ftp.ui.job.waiting") };
            let txt = if one_by_one { tf("ftp.ui.job.waiting_one_by_one", &[("what", &what)]) } else { t("ftp.ui.job.waiting_parallel").to_string() };
            lines.insert(0, txt);
        }
        let mut buttons: Vec<CardButton> = vec![];
        if k > 0 {
            buttons.push(CardButton::Top);
            buttons.push(CardButton::Up);
        }
        if k + 1 < n {
            buttons.push(CardButton::Down);
        }
        if top && job.kind != JobKind::Delete {
            buttons.push(CardButton::Pause(paused));
        }
        buttons.push(CardButton::Cancel);
        let tone = if job.failed > 0 { Tone::Warn } else { Tone::Info };
        let card = Card { tone, running: top, waiting: !top, icon: if top { icon } else { "⏸" }, title: &title, lines: &lines, small: &small, progress };
        match job_card(ui, &card, &buttons) {
            Some(CardButton::Top) => moves.push((job.id, JobMove::Top)),
            Some(CardButton::Up) => moves.push((job.id, JobMove::Up)),
            Some(CardButton::Down) => moves.push((job.id, JobMove::Down)),
            Some(CardButton::Pause(_)) => pause_toggle = true,
            Some(CardButton::Cancel) => cancels.push(job.id),
            Some(CardButton::Close) | None => {}
        }
    }
    // finished: a short summary for a while
    for (is_scan, tk) in [(false, task), (true, scan)] {
        let Some(tk) = tk else { continue };
        let Some((summary, at, ok)) = tk.finished.clone() else { continue };
        if at.elapsed() > Duration::from_secs(15) {
            dismiss.push(is_scan);
            continue;
        }
        any = true;
        let card = Card { tone: if ok { Tone::Info } else { Tone::Danger }, running: false, waiting: false, icon: "", title: &summary, lines: &[], small: "", progress: None };
        if job_card(ui, &card, &[CardButton::Close]).is_some() {
            dismiss.push(is_scan);
        }
    }
    if let Some(b) = &st.batch {
        if b.finished.is_some() && jobs.is_empty() {
            let s = lock(&tab.shared);
            let since = b.started_wall;
            let done = s.done.iter().filter(|i| i.finished.is_some_and(|f| f >= since)).count();
            let failed = s.failed.iter().filter(|i| i.finished.is_some_and(|f| f >= since)).count();
            drop(s);
            let secs = b.finished.unwrap_or_else(Instant::now).duration_since(b.started).as_secs_f64();
            let title = if failed > 0 {
                tf("ftp.ui.job.batch_failed", &[("done", &done), ("failed", &failed), ("time", &fmt_duration(secs))])
            } else {
                tf("ftp.ui.job.batch_done", &[("done", &done), ("time", &fmt_duration(secs))])
            };
            any = true;
            let card = Card { tone: if failed > 0 { Tone::Warn } else { Tone::Info }, running: false, waiting: false, icon: "", title: &title, lines: &[], small: "", progress: None };
            job_card(ui, &card, &[]);
        }
    }
    {
        let mut s = lock(&tab.shared);
        for is_scan in dismiss {
            if is_scan {
                s.scan = None;
            } else if s.task.as_ref().is_some_and(|t| t.finished.is_some()) {
                s.task = None;
            }
        }
        for (id, how) in &moves {
            s.move_job(*id, *how);
        }
        for id in &cancels {
            s.cancel_job(*id);
        }
        if pause_toggle {
            s.paused = !s.paused;
            s.gave_up = None;
        }
    }
    if !moves.is_empty() || !cancels.is_empty() || pause_toggle {
        tab.schedule();
    }
    if any {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CardButton {
    Top,
    Up,
    Down,
    /// Pause (false) or resume (true).
    Pause(bool),
    Cancel,
    Close,
}

struct Card<'a> {
    tone: Tone,
    running: bool,
    /// Queued behind the running one (shown quieter).
    waiting: bool,
    icon: &'a str,
    title: &'a str,
    lines: &'a [String],
    small: &'a str,
    progress: Option<f32>,
}

/// A job's card: symbol, title, a few lines, the files being worked on, a progress bar and
/// buttons (returns the clicked one).
fn job_card(ui: &mut egui::Ui, c: &Card<'_>, buttons: &[CardButton]) -> Option<CardButton> {
    let col = tone_color(c.tone);
    let dark = theme::is_dark();
    let mut clicked = None;
    let fill = if c.waiting { col.gamma_multiply(if dark { 0.10 } else { 0.05 }) } else { col.gamma_multiply(if dark { 0.20 } else { 0.10 }) };
    egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, col.gamma_multiply(if c.waiting { 0.25 } else { 0.45 }))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 15.0, col.gamma_multiply(if c.waiting { 0.12 } else { 0.22 }));
            if c.running {
                egui::Spinner::new().size(28.0).color(col).paint_at(ui, rect);
            }
            let shown = if c.running || c.waiting { c.icon } else if c.tone == Tone::Danger { "⚠" } else { "✔" };
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, shown, egui::FontId::proportional(14.0), col);
            let btn_w = 40.0 + buttons.len() as f32 * 40.0;
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - btn_w).max(160.0));
                ui.add(egui::Label::new(RichText::new(c.title).strong()).truncate());
                let lines = if c.running || c.waiting { c.lines } else { &c.lines[..0] };
                for l in lines {
                    let txt = if c.waiting { RichText::new(l).color(theme::pal().weak) } else { RichText::new(l) };
                    ui.add(egui::Label::new(txt).wrap());
                }
                if let Some(pr) = c.progress.filter(|_| c.running || c.waiting) {
                    ui.add(egui::ProgressBar::new(pr.clamp(0.0, 1.0)).desired_height(8.0).desired_width((ui.available_width() - 20.0).max(120.0)).fill(theme::pal().accent));
                }
                if !c.small.is_empty() {
                    ui.add(egui::Label::new(RichText::new(c.small).small().color(theme::pal().weak)).truncate());
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for b in buttons.iter().rev() {
                    let r = match b {
                        CardButton::Top => arrow_button(ui, Arrow::Top).on_hover_text(t("ftp.dlg.job.to_top")),
                        CardButton::Up => arrow_button(ui, Arrow::Up).on_hover_text(t("ftp.dlg.job.up")),
                        CardButton::Down => arrow_button(ui, Arrow::Down).on_hover_text(t("ftp.dlg.job.down")),
                        CardButton::Pause(paused) => ui.button(if *paused { t("ftp.ui.job.resume") } else { t("ftp.ui.job.pause") }),
                        CardButton::Cancel => ui.button(t("ftp.ui.job.cancel")),
                        CardButton::Close => ui.button("✖").on_hover_text(t("ftp.queue.dismiss")),
                    };
                    if r.clicked() {
                        clicked = Some(*b);
                    }
                }
            });
        });
    });
    ui.add_space(4.0);
    clicked
}

#[derive(Clone, Copy)]
enum Arrow {
    Top,
    Up,
    Down,
}

/// A small button with a drawn arrow (the fonts lack some of these symbols).
fn arrow_button(ui: &mut egui::Ui, a: Arrow) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 24.0), Sense::click());
    let v = ui.style().interact(&resp);
    ui.painter().rect(rect, 5.0, v.weak_bg_fill, v.bg_stroke, egui::StrokeKind::Inside);
    let c = rect.center();
    let col = v.fg_stroke.color;
    let tri = |up: bool, dy: f32| {
        let s = if up { -1.0 } else { 1.0 };
        vec![egui::pos2(c.x - 5.0, c.y - 2.5 * s + dy), egui::pos2(c.x + 5.0, c.y - 2.5 * s + dy), egui::pos2(c.x, c.y + 3.5 * s + dy)]
    };
    match a {
        Arrow::Up => ui.painter().add(egui::Shape::convex_polygon(tri(true, 0.0), col, egui::Stroke::NONE)),
        Arrow::Down => ui.painter().add(egui::Shape::convex_polygon(tri(false, 0.0), col, egui::Stroke::NONE)),
        Arrow::Top => {
            ui.painter().line_segment([egui::pos2(c.x - 5.5, c.y - 5.0), egui::pos2(c.x + 5.5, c.y - 5.0)], egui::Stroke::new(1.8, col));
            ui.painter().add(egui::Shape::convex_polygon(tri(true, 2.0), col, egui::Stroke::NONE))
        }
    };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// How many entries of one list are drawn.
const SHOWN: usize = 5000;

/// The files of the chosen list, with a context menu (cancel, retry, remove).
fn item_table(ui: &mut egui::Ui, tab: &Tab, list: QueueTab, hold: &mut Option<Hold>) {
    fn pick(s: &crate::ftp::session::Shared, list: QueueTab) -> &Vec<QueueItem> {
        match list {
            QueueTab::Queued => &s.queue,
            QueueTab::Failed => &s.failed,
            QueueTab::Done => &s.done,
        }
    }
    // the waiting list: held while the person works in it, else following the queue
    if list == QueueTab::Queued {
        let area = ui.available_rect_before_wrap();
        let inp = ui.input(|i| {
            let inside = i.pointer.hover_pos().is_some_and(|p| area.contains(p));
            let acted = i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed() || i.smooth_scroll_delta != Vec2::ZERO;
            HoldInput { active_inside: inside && acted, pressed_outside: !inside && i.pointer.any_pressed(), popup_open: false }
        });
        let inp = HoldInput { popup_open: egui::Popup::is_any_open(ui.ctx()), ..inp };
        // a press in a menu opened from the list is not a press outside it
        let inp = HoldInput { pressed_outside: inp.pressed_outside && !inp.popup_open, ..inp };
        let now = Instant::now();
        match hold_next(hold.as_ref().map(|h| h.last), inp, now) {
            None => *hold = None,
            Some(last) => {
                let s = lock(&tab.shared);
                let h = hold.get_or_insert_with(|| Hold::new(now));
                h.last = last;
                h.add_new(s.queue.iter());
                drop(s);
                // the hold ends by itself: look again when its time is up
                ui.ctx().request_repaint_after(HOLD_FOR);
            }
        }
    }
    // Only the count is taken here. The table draws just the rows in view, and each of those
    // copies its one entry: a long list costs nothing while it is not scrolled through.
    let (count, hidden) = match hold.as_ref() {
        Some(h) => (h.rows.len(), 0),
        None => {
            let s = lock(&tab.shared);
            let n = pick(&s, list).len();
            (n.min(SHOWN), n.saturating_sub(SHOWN))
        }
    };
    if hidden > 0 {
        // the list shows its first entries only; say so instead of looking complete
        ui.label(RichText::new(tf("ftp.queue.more", &[("shown", &SHOWN), ("n", &hidden)])).color(theme::pal().weak));
    }
    let p = theme::pal();
    let mut remove: Vec<u64> = vec![];
    let mut retry: Vec<u64> = vec![];
    let mut cancel: Vec<u64> = vec![];
    if count == 0 {
        ui.add_space(6.0);
        ui.label(RichText::new(t("ftp.queue.empty")).color(p.weak));
        return;
    }
    TableBuilder::new(ui)
        .id_salt(egui::Id::new(("ftp_queue_table", tab.id, list as u8)))
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .auto_shrink([false, false])
        .column(Column::exact(22.0))
        .column(Column::initial(260.0).at_least(80.0).clip(true))
        .column(Column::initial(34.0))
        .column(Column::initial(260.0).at_least(80.0).clip(true))
        .column(Column::initial(80.0))
        .column(Column::initial(120.0))
        .column(Column::remainder().at_least(80.0).clip(true))
        .header(20.0, |mut h| {
            for c in ["", t("ftp.ui.queue.col_local"), "", t("ftp.ui.queue.col_remote"), t("ftp.ui.queue.col_size"), t("ftp.ui.queue.col_progress"), t("ftp.ui.queue.col_status")] {
                h.col(|ui| {
                    ui.strong(c);
                });
            }
        })
        .body(|mut body| {
            // the table's full width: a running row fills from the left as it progresses
            let full = body.ui_mut().max_rect();
            body.rows(20.0, count, |mut row| {
                let entry = match hold.as_mut() {
                    Some(h) => h.row(row.index(), &lock(&tab.shared)),
                    None => pick(&lock(&tab.shared), list).get(row.index()).cloned(),
                };
                let Some(it) = entry.as_ref() else {
                    // the list got shorter since it was counted (a transfer just finished)
                    for _ in 0..7 {
                        row.col(|_| {});
                    }
                    return;
                };
                let fill = match &it.state {
                    ItemState::Active if it.size > 0 => Some((it.transferred as f32 / it.size as f32).clamp(0.0, 1.0)),
                    ItemState::Active => Some(0.0),
                    _ => None,
                };
                let fx = |ui: &mut egui::Ui| {
                    if let Some(pr) = fill {
                        let cell = ui.max_rect().expand2(Vec2::new(4.0, 1.0));
                        let right = full.left() + full.width() * pr;
                        if right > cell.left() {
                            let r = egui::Rect::from_min_max(cell.min, egui::pos2(right.min(cell.right()), cell.bottom()));
                            ui.painter().rect_filled(r, 0.0, p.accent.gamma_multiply(if theme::is_dark() { 0.45 } else { 0.22 }));
                        }
                    }
                };
                // ✕: a file on the way is cancelled, any other leaves the list
                let running = matches!(it.state, ItemState::Active | ItemState::Asking);
                row.col(|ui| {
                    fx(ui);
                    let tip = if running { t("ftp.ui.cancel") } else { t("ftp.ui.queue.remove") };
                    if ui.add(egui::Button::new(RichText::new("✕").small().color(p.weak)).frame(false)).on_hover_text(tip).clicked() {
                        if running {
                            cancel.push(it.id);
                        } else {
                            remove.push(it.id);
                        }
                    }
                });
                row.col(|ui| {
                    fx(ui);
                    ui.label(it.local.display().to_string());
                });
                row.col(|ui| {
                    fx(ui);
                    let (txt, c) = match it.dir {
                        Direction::Upload => ("⬆", p.accent),
                        Direction::Download => ("⬇", p.ok),
                    };
                    ui.label(RichText::new(txt).strong().color(c)).on_hover_text(if it.dir == Direction::Upload { t("ftp.queue.upload") } else { t("ftp.queue.download") });
                });
                row.col(|ui| {
                    fx(ui);
                    ui.label(&it.remote);
                });
                row.col(|ui| {
                    fx(ui);
                    ui.label(human_size(it.size));
                });
                row.col(|ui| {
                    fx(ui);
                    match &it.state {
                        ItemState::Active => {
                            let f = if it.size > 0 { it.transferred as f32 / it.size as f32 } else { 0.0 };
                            ui.label(RichText::new(format!("{:.0}%", (f * 100.0).min(100.0))).strong());
                            ui.label(RichText::new(format!("{}/s", human_size(it.speed as u64))).small());
                        }
                        ItemState::Done | ItemState::Skipped | ItemState::Failed(_) => {
                            ui.label(it.finished.map(|d| crate::i18n::fmt_datetime(&d, true)).unwrap_or_default());
                        }
                        _ => {}
                    }
                });
                row.col(|ui| {
                    fx(ui);
                    let txt = match &it.state {
                        ItemState::Queued if it.priority => t("ftp.ui.queue.priority").to_string(),
                        ItemState::Queued => t("ftp.ui.job.waiting").to_string(),
                        ItemState::Active => it.status.clone(),
                        ItemState::Asking => t("ftp.ui.queue.asking").to_string(),
                        ItemState::Done => t("ftp.ui.queue.done").to_string(),
                        ItemState::Skipped => t("ftp.ui.queue.skipped").to_string(),
                        ItemState::Failed(e) => e.clone(),
                    };
                    let c = match &it.state {
                        ItemState::Failed(_) => p.danger,
                        ItemState::Done => p.ok,
                        _ => ui.visuals().text_color(),
                    };
                    ui.label(RichText::new(txt).color(c));
                });
                let id = it.id;
                let state = it.state.clone();
                row.response().context_menu(|ui| match state {
                    ItemState::Active | ItemState::Asking => {
                        if ui.button(t("ftp.ui.cancel")).clicked() {
                            cancel.push(id);
                            ui.close();
                        }
                    }
                    ItemState::Failed(_) => {
                        if ui.button(t("ftp.ui.retry")).clicked() {
                            retry.push(id);
                            ui.close();
                        }
                        if ui.button(t("ftp.ui.queue.remove")).clicked() {
                            remove.push(id);
                            ui.close();
                        }
                    }
                    _ => {
                        if ui.button(t("ftp.ui.queue.remove")).clicked() {
                            remove.push(id);
                            ui.close();
                        }
                    }
                });
            });
        });
    if !remove.is_empty() || !retry.is_empty() || !cancel.is_empty() {
        if let Some(h) = hold.as_mut() {
            for id in &remove {
                h.drop_row(*id);
            }
        }
        let mut s = lock(&tab.shared);
        s.queue.retain(|i| !(remove.contains(&i.id) && i.state == ItemState::Queued));
        s.failed.retain(|i| !remove.contains(&i.id));
        s.done.retain(|i| !remove.contains(&i.id));
        for i in &s.queue {
            if cancel.contains(&i.id) {
                i.cancel.store(true, Ordering::SeqCst);
            }
        }
        let back: Vec<QueueItem> = s.failed.iter().filter(|i| retry.contains(&i.id)).cloned().collect();
        s.failed.retain(|i| !retry.contains(&i.id));
        for mut it in back {
            it.reset();
            s.queue.push(it);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64) -> QueueItem {
        QueueItem::new(id, Direction::Download, std::path::PathBuf::from(format!("C:/d/{id}.txt")), format!("/w/{id}.txt"), 1)
    }

    #[test]
    fn the_held_list_keeps_its_rows_while_files_finish_and_puts_new_ones_last() {
        let mut s = crate::ftp::session::Shared::default();
        s.queue = (1..=4).map(item).collect();
        let mut h = Hold::new(Instant::now());
        h.add_new(s.queue.iter());
        // 1 is done (kept in "done"), 2 failed, 3 done while done files are not kept
        let mut one = s.queue.remove(0);
        one.state = ItemState::Done;
        s.done.push(one);
        let mut two = s.queue.remove(0);
        two.state = ItemState::Failed("x".into());
        s.failed.push(two);
        s.queue.remove(0);
        s.queue.push(item(5));
        h.add_new(s.queue.iter());
        assert_eq!(h.rows, vec![1, 2, 3, 4, 5], "rows moved or the new file is not last");
        let states: Vec<ItemState> = (0..5).map(|i| h.row(i, &s).unwrap().state).collect();
        assert_eq!(states, vec![ItemState::Done, ItemState::Failed("x".into()), ItemState::Done, ItemState::Queued, ItemState::Queued]);
        // a row taken out of the list leaves it
        h.drop_row(4);
        assert_eq!(h.rows, vec![1, 2, 3, 5]);
    }

    #[test]
    fn the_hold_starts_with_work_in_the_list_and_ends_outside_or_after_a_while() {
        let t0 = Instant::now();
        let inside = HoldInput { active_inside: true, ..Default::default() };
        let idle = HoldInput::default();
        // looking at the list without moving does not hold it
        assert_eq!(hold_next(None, idle, t0), None);
        assert_eq!(hold_next(None, inside, t0), Some(t0));
        // held a little longer after the pointer left, then let go
        assert_eq!(hold_next(Some(t0), idle, t0 + Duration::from_secs(1)), Some(t0));
        assert_eq!(hold_next(Some(t0), idle, t0 + HOLD_FOR), None);
        // a click elsewhere lets go at once, unless it is in the list's menu
        assert_eq!(hold_next(Some(t0), HoldInput { pressed_outside: true, ..Default::default() }, t0), None);
        let t1 = t0 + HOLD_FOR * 3;
        assert_eq!(hold_next(Some(t0), HoldInput { popup_open: true, ..Default::default() }, t1), Some(t1));
        // a menu open elsewhere does not start a hold
        assert_eq!(hold_next(None, HoldInput { popup_open: true, ..Default::default() }, t0), None);
    }

    #[test]
    fn fmt_duration_reads_naturally() {
        assert_eq!(fmt_duration(0.0), "0 s");
        assert_eq!(fmt_duration(59.0), "59 s");
        assert_eq!(fmt_duration(61.0), "1 min 1 s");
        assert_eq!(fmt_duration(3600.0 + 120.0), "1 h 2 min");
    }

    #[test]
    fn eta_from_bytes_and_speed() {
        assert_eq!(eta(1000, 100.0), Some(10.0));
        assert_eq!(eta(0, 100.0), None);
        assert_eq!(eta(1000, 0.0), None);
    }
}

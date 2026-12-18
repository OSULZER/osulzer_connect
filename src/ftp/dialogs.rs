//! Dialogs of the file tab: create folder, rename, delete, permissions, messages, and the
//! questions of the core (existing file, certificate, SFTP host key, password).

use crate::ftp::local::{exact_size, fmt_time, human_size};
use crate::ftp::model::{ExistsAction, Site};
use crate::ftp::remote::{self, Entry};
use crate::ftp::session::{lock, Direction, HostKeyRefusal, Question, Shared, Tab};
use crate::ftp::view::{file_icon, FileEvent, Side};
use crate::i18n::{t, tf};
use crate::theme;
use egui::{Align, Color32, Layout, RichText, Sense, Vec2};

/// A dialog of the file tab waiting for the person.
/// The rights typed into the chmod field, if they are a usable octal number.
pub fn chmod_bits(mode: &str) -> Option<u32> {
    let m = mode.trim();
    if m.is_empty() || m.len() > 4 || !m.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return None;
    }
    u32::from_str_radix(m, 8).ok()
}

pub enum Dialog {
    Mkdir { side: Side, name: String },
    NewFile { side: Side, name: String },
    Rename { side: Side, old: String, new: String },
    /// What to delete and the folders it was in when the question was asked.
    Delete { side: Side, items: Vec<Entry>, local_dir: std::path::PathBuf, remote_dir: String },
    Chmod { paths: Vec<String>, mode: String },
    Info(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warn,
    Danger,
}

pub fn tone_color(tone: Tone) -> Color32 {
    let p = theme::pal();
    match tone {
        Tone::Info => p.accent,
        Tone::Warn => p.warn,
        Tone::Danger => p.danger,
    }
}

/// Coloured round symbol, title and a smaller line underneath.
pub fn dialog_header(ui: &mut egui::Ui, tone: Tone, icon: &str, title: &str, sub: &str) {
    theme::ask_header(ui, icon, tone_color(tone), title, sub);
    ui.add_space(2.0);
}

/// A softly tinted box for details (server, fingerprint, file list).
pub fn info_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let fill = if theme::is_dark() { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(12) };
    egui::Frame::new().fill(fill).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

pub fn detail_row(ui: &mut egui::Ui, label: &str, value: &str, mono: bool) {
    ui.horizontal_top(|ui| {
        ui.add_sized([110.0, 18.0], egui::Label::new(RichText::new(label).color(theme::pal().weak)));
        let t = if mono { RichText::new(value).monospace() } else { RichText::new(value) };
        ui.add(egui::Label::new(t).wrap().selectable(true));
    });
}

/// Right-aligned button row: the magenta main button and an optional plain one.
/// Returns Some(true) for the main button, Some(false) for the other.
pub fn dialog_buttons(ui: &mut egui::Ui, primary: &str, secondary: Option<&str>) -> Option<bool> {
    let mut out = None;
    ui.add_space(16.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let p = theme::pal();
        let main = egui::Button::new(RichText::new(primary).strong().color(Color32::WHITE)).fill(p.primary).stroke(egui::Stroke::NONE).corner_radius(6).min_size(Vec2::new(110.0, 30.0));
        if ui.add(main).clicked() {
            out = Some(true);
        }
        if let Some(sec) = secondary {
            if ui.add(egui::Button::new(sec).corner_radius(6).min_size(Vec2::new(100.0, 30.0))).clicked() {
                out = Some(false);
            }
        }
    });
    out
}

/// Draws the open dialog. Returns it when the person confirmed it (Enter or the main button);
/// Escape or the other button closes it.
pub fn file_dialog(ctx: &egui::Context, slot: &mut Option<Dialog>) -> Option<Dialog> {
    let mut d = slot.take()?;
    let mut cancel = false;
    let mut ok = false;
    theme::modal(egui::Id::new("ftp_dialog")).show(ctx, |ui| {
        ui.set_width(440.0);
        match &mut d {
            Dialog::Mkdir { name, side } => {
                let where_ = if *side == Side::Local { t("ftp.dlg.where.local_cap") } else { t("ftp.dlg.where.remote_cap") };
                dialog_header(ui, Tone::Info, "📁", t("ftp.dlg.mkdir.title"), where_);
                new_name_field(ui, name, false);
                ok |= ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            Dialog::NewFile { name, side } => {
                let where_ = if *side == Side::Local { t("ftp.dlg.where.local_cap") } else { t("ftp.dlg.where.remote_cap") };
                dialog_header(ui, Tone::Info, "📄", t("ftp.dlg.newfile.title"), where_);
                new_name_field(ui, name, true);
                ok |= ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            Dialog::Rename { old, new, .. } => {
                dialog_header(ui, Tone::Info, "✏", t("ftp.dlg.rename"), &tf("ftp.dlg.rename.sub", &[("name", &old)]));
                ui.add(egui::TextEdit::singleline(new).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6))).request_focus();
                ok |= ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            Dialog::Delete { items, side, .. } => {
                let count = items.len();
                let sub = if *side == Side::Local { tf("ftp.dlg.delete.sub_local", &[("count", &count)]) } else { tf("ftp.dlg.delete.sub_remote", &[("count", &count)]) };
                dialog_header(ui, Tone::Danger, "🗑", t("ftp.dlg.delete.title"), &sub);
                let dirs = items.iter().filter(|e| e.is_dir).count();
                if dirs > 0 {
                    ui.label(tf("ftp.dlg.delete.dirs_warning", &[("count", &dirs)]));
                    ui.add_space(6.0);
                }
                info_box(ui, |ui| {
                    for e in items.iter().take(8) {
                        ui.horizontal(|ui| {
                            file_icon(ui, e.is_dir);
                            ui.label(&e.name);
                        });
                    }
                    if items.len() > 8 {
                        ui.weak(tf("ftp.dlg.delete.more", &[("count", &(items.len() - 8))]));
                    }
                });
            }
            Dialog::Chmod { paths, mode } => {
                dialog_header(ui, Tone::Info, "🔐", t("ftp.dlg.chmod.title"), &tf("ftp.dlg.chmod.items", &[("count", &paths.len())]));
                let typed = chmod_bits(mode);
                let mut bits = typed.unwrap_or(0);
                let mut ticked = false;
                info_box(ui, |ui| {
                    egui::Grid::new("ftp_chmod").spacing([18.0, 6.0]).show(ui, |ui| {
                        ui.label("");
                        ui.strong(t("ftp.dlg.chmod.read"));
                        ui.strong(t("ftp.dlg.chmod.write"));
                        ui.strong(t("ftp.dlg.chmod.execute"));
                        ui.end_row();
                        for (who, shift) in [(t("ftp.dlg.chmod.owner"), 6), (t("ftp.dlg.chmod.group"), 3), (t("ftp.dlg.chmod.public"), 0)] {
                            ui.label(who);
                            for b in [4u32, 2, 1] {
                                let mut on = bits & (b << shift) != 0;
                                if ui.checkbox(&mut on, "").changed() {
                                    ticked = true;
                                    if on {
                                        bits |= b << shift;
                                    } else {
                                        bits &= !(b << shift);
                                    }
                                }
                            }
                            ui.end_row();
                        }
                    });
                });
                // the field holds what was typed; only a tick box rewrites it
                if ticked {
                    *mode = format!("{bits:03o}");
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(t("ftp.dlg.chmod.numeric"));
                    ui.add(egui::TextEdit::singleline(mode).desired_width(60.0));
                    if chmod_bits(mode).is_none() {
                        ui.colored_label(theme::pal().danger, t("ftp.dlg.chmod.invalid"));
                    }
                });
            }
            Dialog::Info(title, text) => {
                dialog_header(ui, Tone::Info, "ℹ", title, "");
                ui.label(text.as_str());
            }
        }
        let label = match &d {
            Dialog::Delete { .. } => t("ftp.dlg.delete"),
            Dialog::Mkdir { .. } | Dialog::NewFile { .. } => t("ftp.dlg.create"),
            Dialog::Rename { .. } => t("ftp.dlg.rename"),
            Dialog::Chmod { .. } => t("ftp.dlg.apply"),
            Dialog::Info(..) => t("ftp.dlg.ok"),
        };
        let second = if matches!(d, Dialog::Info(..)) { None } else { Some(t("ftp.dlg.cancel")) };
        match dialog_buttons(ui, label, second) {
            Some(true) => ok = true,
            Some(false) => cancel = true,
            None => {}
        }
    });
    if theme::escape(ctx) {
        cancel = true;
    }
    if ok && !matches!(&d, Dialog::Chmod { mode, .. } if chmod_bits(mode).is_none()) {
        name_selected_reset(ctx);
        return Some(d);
    }
    if cancel {
        name_selected_reset(ctx);
    } else {
        *slot = Some(d);
    }
    None
}

/// Remembers that the proposed name of the open dialog was selected once.
fn name_selected_id() -> egui::Id {
    egui::Id::new("ftp_dialog_name_selected")
}

fn name_selected_reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(name_selected_id()));
}

/// The name field of "New folder" and "New file": it has the keyboard, and when the dialog opens the
/// proposed name is selected (a file's without its extension), so typing replaces it.
fn new_name_field(ui: &mut egui::Ui, name: &mut String, keep_extension: bool) {
    let out = egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)).show(ui);
    out.response.request_focus();
    if !ui.data(|d| d.get_temp::<bool>(name_selected_id()).unwrap_or(false)) {
        ui.data_mut(|d| d.insert_temp(name_selected_id(), true));
        let end = match name.rfind('.') {
            Some(p) if keep_extension && p > 0 => name[..p].chars().count(),
            _ => name.chars().count(),
        };
        let mut state = out.state;
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
        state.store(ui.ctx(), out.response.response.id);
    }
}

// ------------------------------------------------------------------ questions of the core

/// Choices in the open question, kept from frame to frame.
pub struct QuestionUi {
    pub exists_choice: ExistsAction,
    /// Who the answer applies to: 0 = this file, 1 = this tab, 2 = all tabs.
    pub exists_scope: u8,
    pub exists_remember: bool,
    pub trust_always: bool,
}

impl Default for QuestionUi {
    fn default() -> Self {
        QuestionUi { exists_choice: ExistsAction::Overwrite, exists_scope: 0, exists_remember: false, trust_always: true }
    }
}

/// The password the tab asks for (missing, or refused by the server).
pub struct PasswordAsk {
    pub pass: String,
    /// Keep it in OSULZER Connect's password vault once the login worked.
    pub save: bool,
    /// Show the "save in the vault" box (not when passwords are never saved).
    pub offer_save: bool,
    /// The server refused the last one.
    pub refused: bool,
}

impl PasswordAsk {
    /// `save_setting` is the "save passwords" setting: "Ask", "Always" or "Never".
    pub fn new(save_setting: &str, refused: bool) -> PasswordAsk {
        let offer_save = save_setting != "Never";
        PasswordAsk { pass: String::new(), save: offer_save, offer_save, refused }
    }
}

/// Answers every waiting "target exists" question of this direction in one tab, and lets the
/// tab's later ones take the same answer.
pub fn answer_waiting_exists(s: &mut Shared, dir: Direction, action: ExistsAction) {
    s.questions.retain(|q| match q {
        Question::Exists { item, reply, .. } if item.dir == dir => {
            let _ = reply.send((action, true));
            false
        }
        _ => true,
    });
    let idx = if dir == Direction::Download { 0 } else { 1 };
    s.exists_all[idx] = Some(action);
}

/// "Do the same from now on": the default action for existing files in the settings.
pub fn remember_exists(st: &mut crate::store::Settings, dir: Direction, action: ExistsAction) {
    let v = format!("{action:?}");
    match dir {
        Direction::Download => st.ftp_exists_download = v,
        Direction::Upload => st.ftp_exists_upload = v,
    }
}

/// One side of the "target exists" comparison: where, how big, how old.
fn compare_box(ui: &mut egui::Ui, title: &str, path: &str, size: u64, time: Option<i64>, newer: bool, size_differs: bool) {
    info_box(ui, |ui| {
        ui.label(RichText::new(title).small().color(theme::pal().weak));
        ui.add(egui::Label::new(RichText::new(path).strong()).wrap());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(tf("ftp.dlg.exists.size_bytes", &[("size", &human_size(size)), ("bytes", &exact_size(size))]));
            if size_differs {
                badge(ui, t("ftp.dlg.exists.size_differs"), Tone::Warn);
            }
        });
        ui.horizontal(|ui| {
            ui.label(if time.is_some() { fmt_time(time) } else { t("ftp.dlg.exists.time_unknown").into() });
            if newer {
                badge(ui, t("ftp.dlg.exists.newer"), Tone::Info);
            }
        });
    });
}

fn badge(ui: &mut egui::Ui, text: &str, tone: Tone) {
    let c = tone_color(tone);
    egui::Frame::new().fill(c.gamma_multiply(0.18)).corner_radius(4).inner_margin(egui::Margin::symmetric(6, 1)).show(ui, |ui| {
        ui.label(RichText::new(text).small().strong().color(c));
    });
}

/// A selectable tile: round marker, title and a short explanation.
fn option_tile(ui: &mut egui::Ui, selected: bool, title: &str, desc: &str, width: f32) -> egui::Response {
    let p = theme::pal();
    let h = 48.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let fill = if selected {
            p.accent.gamma_multiply(if theme::is_dark() { 0.35 } else { 0.12 })
        } else if resp.hovered() {
            v.widgets.hovered.weak_bg_fill
        } else {
            v.widgets.inactive.weak_bg_fill
        };
        let stroke = if selected { egui::Stroke::new(2.0, p.accent) } else { egui::Stroke::new(1.0, p.border) };
        let painter = ui.painter();
        painter.rect(rect, 8.0, fill, stroke, egui::StrokeKind::Inside);
        let c = egui::pos2(rect.left() + 20.0, rect.center().y);
        painter.circle_stroke(c, 8.0, egui::Stroke::new(1.8, if selected { p.accent } else { p.weak }));
        if selected {
            painter.circle_filled(c, 4.5, p.accent);
        }
        let clip = painter.with_clip_rect(rect.shrink(2.0));
        clip.text(egui::pos2(rect.left() + 38.0, rect.top() + 8.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(14.0), p.text);
        clip.text(egui::pos2(rect.left() + 38.0, rect.top() + 27.0), egui::Align2::LEFT_TOP, desc, egui::FontId::proportional(12.0), p.weak);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The first open question of the tab (host key, certificate, existing file) in front of
/// everything. Returns what the app has to do with the answer.
pub fn question_modal(ctx: &egui::Context, tab: &Tab, st: &mut QuestionUi) -> Vec<FileEvent> {
    let mut out = vec![];
    let tab_name = tab.site.display();
    let mut s = lock(&tab.shared);
    let Some(q) = s.questions.front() else { return out };
    let mut answered = false;
    // (action, direction, scope, remember) when a "target exists" question was answered
    let mut exists_answer: Option<(ExistsAction, Direction, u8, bool)> = None;
    theme::modal(egui::Id::new("ftp_question")).show(ctx, |ui| {
        ui.set_width(540.0);
        match q {
            Question::HostKey { key, fingerprint, reply, .. } => {
                let server = key.trim_start_matches("sftp:").to_string();
                dialog_header(ui, Tone::Warn, "🔑", t("ftp.dlg.question.hostkey_unknown"), &tab_name);
                ui.label(t("ftp.dlg.question.hostkey_unknown_text"));
                ui.add_space(8.0);
                info_box(ui, |ui| {
                    detail_row(ui, t("ftp.dlg.server"), &server, false);
                    detail_row(ui, t("ftp.dlg.question.fingerprint"), fingerprint, true);
                });
                ui.add_space(8.0);
                ui.checkbox(&mut st.trust_always, t("ftp.dlg.question.trust_key"));
                match dialog_buttons(ui, t("ftp.dlg.connect"), Some(t("ftp.dlg.cancel"))) {
                    Some(true) => {
                        let _ = reply.send((true, st.trust_always));
                        answered = true;
                    }
                    Some(false) => {
                        let _ = reply.send((false, false));
                        answered = true;
                    }
                    None => {}
                }
            }
            Question::Cert { key, message, reply } => {
                dialog_header(ui, Tone::Warn, "🔒", t("ftp.dlg.question.cert_title"), &tab_name);
                ui.label(t("ftp.dlg.question.cert_text"));
                ui.add_space(8.0);
                info_box(ui, |ui| {
                    detail_row(ui, t("ftp.dlg.server"), key.trim_start_matches("ftps:"), false);
                    detail_row(ui, t("ftp.dlg.question.message"), message, false);
                });
                ui.add_space(8.0);
                ui.checkbox(&mut st.trust_always, t("ftp.dlg.question.trust_cert"));
                match dialog_buttons(ui, t("ftp.dlg.question.connect_anyway"), Some(t("ftp.dlg.cancel"))) {
                    Some(true) => {
                        let _ = reply.send((true, st.trust_always));
                        answered = true;
                    }
                    Some(false) => {
                        let _ = reply.send((false, false));
                        answered = true;
                    }
                    None => {}
                }
            }
            Question::Exists { item, target_size, target_time, source_time, reply } => {
                ui.set_width(640.0);
                let up = item.dir == Direction::Upload;
                let name = remote::file_name(&item.remote);
                dialog_header(ui, Tone::Info, "📄", t("ftp.dlg.exists.title"), &format!("{name}  ·  {tab_name}"));
                let (src, dst) = if up { (item.local.display().to_string(), item.remote.clone()) } else { (item.remote.clone(), item.local.display().to_string()) };
                let newer = match (source_time, target_time) {
                    (Some(s), Some(t)) if s > t => Some(true),
                    (Some(s), Some(t)) if s < t => Some(false),
                    _ => None,
                };
                ui.columns(2, |c| {
                    compare_box(&mut c[0], if up { t("ftp.dlg.exists.src_local") } else { t("ftp.dlg.exists.src_remote") }, &src, item.size, *source_time, newer == Some(true), item.size != *target_size);
                    compare_box(&mut c[1], if up { t("ftp.dlg.exists.dst_remote") } else { t("ftp.dlg.exists.dst_local") }, &dst, *target_size, *target_time, newer == Some(false), false);
                });
                ui.add_space(12.0);
                ui.label(RichText::new(t("ftp.dlg.exists.what")).strong());
                ui.add_space(4.0);
                let options: [(ExistsAction, &str, &str); 7] = [
                    (ExistsAction::Overwrite, t("ftp.dlg.exists.overwrite"), t("ftp.dlg.exists.overwrite_desc")),
                    (ExistsAction::OverwriteNewer, t("ftp.dlg.exists.overwrite_newer"), t("ftp.dlg.exists.overwrite_newer_desc")),
                    (ExistsAction::OverwriteSize, t("ftp.dlg.exists.overwrite_size"), t("ftp.dlg.exists.overwrite_size_desc")),
                    (ExistsAction::OverwriteSizeOrNewer, t("ftp.dlg.exists.overwrite_size_newer"), t("ftp.dlg.exists.overwrite_size_newer_desc")),
                    (ExistsAction::Resume, t("ftp.dlg.exists.resume"), t("ftp.dlg.exists.resume_desc")),
                    (ExistsAction::Rename, t("ftp.dlg.exists.rename"), t("ftp.dlg.exists.rename_desc")),
                    (ExistsAction::Skip, t("ftp.dlg.exists.skip"), t("ftp.dlg.exists.skip_desc")),
                ];
                let tile_w = (ui.available_width() - 8.0) / 2.0;
                egui::Grid::new("ftp_exists_opts").striped(false).num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
                    for (k, (a, title, desc)) in options.iter().enumerate() {
                        if option_tile(ui, st.exists_choice == *a, title, desc, tile_w).clicked() {
                            st.exists_choice = *a;
                        }
                        if k % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(12.0);
                ui.label(RichText::new(t("ftp.dlg.exists.applies_to")).strong());
                ui.add_space(4.0);
                let what = if up { t("ftp.dlg.exists.uploads") } else { t("ftp.dlg.exists.downloads") };
                let scope_w = (ui.available_width() - 16.0) / 3.0;
                ui.horizontal(|ui| {
                    for (k, (title, desc)) in [
                        (t("ftp.dlg.exists.scope_file"), t("ftp.dlg.exists.scope_file_desc").to_string()),
                        (t("ftp.dlg.exists.scope_tab"), tf("ftp.dlg.exists.scope_tab_desc", &[("what", &what)])),
                        (t("ftp.dlg.exists.scope_all"), tf("ftp.dlg.exists.scope_all_desc", &[("what", &what)])),
                    ]
                    .iter()
                    .enumerate()
                    {
                        if option_tile(ui, st.exists_scope == k as u8, title, desc, scope_w).clicked() {
                            st.exists_scope = k as u8;
                        }
                    }
                });
                ui.add_space(8.0);
                ui.checkbox(&mut st.exists_remember, tf("ftp.dlg.exists.remember", &[("what", &what)]));
                match dialog_buttons(ui, t("ftp.dlg.apply"), Some(t("ftp.dlg.exists.skip_this"))) {
                    Some(true) => {
                        let _ = reply.send((st.exists_choice, st.exists_scope >= 1));
                        exists_answer = Some((st.exists_choice, item.dir, st.exists_scope, st.exists_remember));
                        answered = true;
                    }
                    Some(false) => {
                        let _ = reply.send((ExistsAction::Skip, false));
                        answered = true;
                    }
                    None => {}
                }
            }
        }
    });
    if answered {
        s.questions.pop_front();
        st.exists_remember = false;
    }
    if let Some((action, dir, scope, remember)) = exists_answer {
        // the same question is often already waiting from the other connections: answer those
        // too, so one decision really covers the queue
        if scope >= 1 {
            answer_waiting_exists(&mut s, dir, action);
        }
        drop(s);
        if scope == 2 {
            let idx = if dir == Direction::Download { 0 } else { 1 };
            lock(&tab.globals.exists_all)[idx] = Some(action);
            out.push(FileEvent::ExistsAllTabs { dir, action });
        }
        if remember {
            out.push(FileEvent::SetExistsDefault { dir, action });
        }
    }
    out
}

/// Asks for the password of the tab's server. Some(true): connect with it, Some(false): cancel.
/// The password window's texts: (title, label, refused). A key login asks for the key's passphrase.
pub fn password_texts(site: &Site) -> (&'static str, String, &'static str) {
    if site.logon == crate::ftp::model::Logon::KeyFile && !site.key_file.trim().is_empty() {
        let name = std::path::Path::new(site.key_file.trim()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        return (t("ftp.dlg.passphrase.title"), tf("ftp.pw.for_key", &[("key", &name)]), t("ftp.pw.key_refused"));
    }
    (t("ftp.dlg.password.title"), tf("ftp.pw.for_user", &[("user", &site.effective_user())]), t("ftp.pw.refused"))
}

pub fn password_modal(ctx: &egui::Context, site: &Site, ask: &mut PasswordAsk) -> Option<bool> {
    let mut out = None;
    theme::modal(egui::Id::new("ftp_password")).show(ctx, |ui| {
        ui.set_width(440.0);
        let (title, label, refused) = password_texts(site);
        dialog_header(ui, Tone::Info, "🔑", title, &format!("{} – {}", site.display(), site.url()));
        if ask.refused {
            ui.colored_label(theme::pal().danger, refused);
            ui.add_space(4.0);
        }
        ui.label(label);
        let r = ui.add(egui::TextEdit::singleline(&mut ask.pass).password(true).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
        r.request_focus();
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !ask.pass.is_empty() {
            out = Some(true);
        }
        ui.add_space(6.0);
        if ask.offer_save {
            ui.checkbox(&mut ask.save, t("ftp.pw.save"));
        }
        match dialog_buttons(ui, t("ftp.dlg.connect"), Some(t("ftp.dlg.cancel"))) {
            Some(true) if !ask.pass.is_empty() => out = Some(true),
            Some(false) => out = Some(false),
            _ => {}
        }
    });
    if theme::escape(ctx) {
        out = Some(false);
    }
    out
}

/// A refused SFTP host key, explained. There is no way to accept it here; a key accepted in
/// OSULZER Connect (ftp.json) can be removed on purpose. Some(true): close, Some(false): remove.
pub fn hostkey_refused_modal(ctx: &egui::Context, r: &HostKeyRefusal, tab_name: &str) -> Option<bool> {
    let mut out = None;
    theme::modal(egui::Id::new("ftp_hostkey_refused")).show(ctx, |ui| {
        ui.set_width(540.0);
        dialog_header(ui, Tone::Danger, "⚠", t("ftp.dlg.question.hostkey_changed"), tab_name);
        ui.label(t("ftp.hk.refused_text"));
        ui.add_space(8.0);
        info_box(ui, |ui| {
            detail_row(ui, t("ftp.dlg.server"), r.key.trim_start_matches("sftp:"), false);
            let old = if r.in_ftp_json { r.old.clone() } else { tf("ftp.hk.known_hosts", &[("file", &r.old)]) };
            detail_row(ui, t("ftp.dlg.question.previous"), &old, true);
            detail_row(ui, t("ftp.dlg.question.now"), &r.fingerprint, true);
        });
        ui.add_space(8.0);
        if r.in_ftp_json {
            ui.label(t("ftp.hk.remove_text"));
        } else {
            ui.label(tf("ftp.hk.known_hosts_text", &[("file", &r.old)]));
        }
        ui.add_space(16.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let p = theme::pal();
            let main = egui::Button::new(RichText::new(t("ftp.dlg.close")).strong().color(Color32::WHITE)).fill(p.primary).stroke(egui::Stroke::NONE).corner_radius(6).min_size(Vec2::new(110.0, 30.0));
            if ui.add(main).clicked() {
                out = Some(true);
            }
            if r.in_ftp_json && ui.add(egui::Button::new(RichText::new(t("ftp.hk.remove")).color(p.danger)).corner_radius(6).min_size(Vec2::new(100.0, 30.0))).clicked() {
                out = Some(false);
            }
        });
    });
    if theme::escape(ctx) {
        out = Some(true);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog_frame(ctx: &egui::Context, slot: &mut Option<Dialog>, events: Vec<egui::Event>) -> Option<Dialog> {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(900.0, 700.0))), events, ..Default::default() };
        let mut done = None;
        let mut out = ctx.run_ui(raw, |ui| done = file_dialog(ui.ctx(), slot));
        out.textures_delta.clear();
        done
    }

    fn typed(s: &str) -> Vec<egui::Event> {
        vec![egui::Event::Text(s.into())]
    }

    #[test]
    fn typing_replaces_the_proposed_name_of_a_new_folder_or_file() {
        let ctx = egui::Context::default();
        let mut slot = Some(Dialog::Mkdir { side: Side::Local, name: "Neuer Ordner".into() });
        dialog_frame(&ctx, &mut slot, vec![]);
        dialog_frame(&ctx, &mut slot, typed("B"));
        dialog_frame(&ctx, &mut slot, typed("ilder"));
        assert!(matches!(&slot, Some(Dialog::Mkdir { name, .. }) if name == "Bilder"), "the name was not replaced");
        // a file keeps its extension
        let ctx = egui::Context::default();
        let mut slot = Some(Dialog::NewFile { side: Side::Remote, name: "neue-datei.txt".into() });
        dialog_frame(&ctx, &mut slot, vec![]);
        dialog_frame(&ctx, &mut slot, typed("index"));
        assert!(matches!(&slot, Some(Dialog::NewFile { name, .. }) if name == "index.txt"), "the extension was not kept");
    }

    #[test]
    fn a_dialog_closed_with_escape_selects_the_name_of_the_next_one() {
        let ctx = egui::Context::default();
        let mut slot = Some(Dialog::Mkdir { side: Side::Local, name: "Neuer Ordner".into() });
        dialog_frame(&ctx, &mut slot, vec![]);
        dialog_frame(&ctx, &mut slot, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert!(slot.is_none());
        let mut slot = Some(Dialog::Mkdir { side: Side::Local, name: "Neuer Ordner".into() });
        dialog_frame(&ctx, &mut slot, vec![]);
        dialog_frame(&ctx, &mut slot, typed("x"));
        assert!(matches!(&slot, Some(Dialog::Mkdir { name, .. }) if name == "x"));
    }

    #[test]
    fn rights_are_read_as_octal_and_nothing_else() {
        assert_eq!(chmod_bits("644"), Some(0o644));
        assert_eq!(chmod_bits(" 755 "), Some(0o755));
        assert_eq!(chmod_bits("7"), Some(0o7));
        assert_eq!(chmod_bits("4755"), Some(0o4755));
        // being typed, a typo, or more than the rights bits
        assert_eq!(chmod_bits(""), None);
        assert_eq!(chmod_bits("68"), None);
        assert_eq!(chmod_bits("17777"), None);
        assert_eq!(chmod_bits("+644"), None);
    }

    #[test]
    fn a_key_login_asks_for_the_passphrase() {
        let mut site = Site { user: "bob".into(), ..Default::default() };
        let (title, label, refused) = password_texts(&site);
        assert_eq!(title, t("ftp.dlg.password.title"));
        assert_eq!(label, tf("ftp.pw.for_user", &[("user", &"bob")]));
        assert_eq!(refused, t("ftp.pw.refused"));
        site.logon = crate::ftp::model::Logon::KeyFile;
        site.key_file = "Z:/ssh/id_rsa".into();
        let (title, label, refused) = password_texts(&site);
        assert_eq!(title, t("ftp.dlg.passphrase.title"));
        assert_eq!(label, tf("ftp.pw.for_key", &[("key", &"id_rsa")]));
        assert_eq!(refused, t("ftp.pw.key_refused"));
    }
    use crate::ftp::model::ExistsAction;

    #[test]
    fn password_window_follows_the_save_passwords_setting() {
        let never = PasswordAsk::new("Never", false);
        assert!(!never.save && !never.offer_save);
        let ask = PasswordAsk::new("Ask", true);
        assert!(ask.save && ask.offer_save && ask.refused);
        let always = PasswordAsk::new("Always", false);
        assert!(always.save && always.offer_save);
    }
    use crate::ftp::session::{Direction, QueueItem, Question, Shared};
    use std::path::PathBuf;
    use std::sync::mpsc::channel;

    #[test]
    fn exists_answer_scope_tab_applies_to_waiting_items() {
        let mut s = Shared::default();
        let mut rx = vec![];
        for id in [1, 2] {
            let (tx, r) = channel();
            let item = QueueItem::new(id, Direction::Upload, PathBuf::from("a"), "/a".into(), 1);
            s.questions.push_back(Question::Exists { item, target_size: 1, target_time: None, source_time: None, reply: tx });
            rx.push(r);
        }
        // a download question stays: the answer is for uploads
        let (tx, r_down) = channel();
        let item = QueueItem::new(3, Direction::Download, PathBuf::from("b"), "/b".into(), 1);
        s.questions.push_back(Question::Exists { item, target_size: 1, target_time: None, source_time: None, reply: tx });
        answer_waiting_exists(&mut s, Direction::Upload, ExistsAction::Overwrite);
        for r in &rx {
            assert_eq!(r.try_recv().unwrap(), (ExistsAction::Overwrite, true));
        }
        assert!(r_down.try_recv().is_err());
        assert_eq!(s.questions.len(), 1);
        assert_eq!(s.exists_all[1], Some(ExistsAction::Overwrite));
    }

    #[test]
    fn exists_remember_sets_default() {
        let mut st = crate::store::Settings::default();
        remember_exists(&mut st, Direction::Download, ExistsAction::Skip);
        remember_exists(&mut st, Direction::Upload, ExistsAction::OverwriteNewer);
        let core = crate::ftp::convert::core_settings(&st);
        assert_eq!(core.exists_download, ExistsAction::Skip);
        assert_eq!(core.exists_upload, ExistsAction::OverwriteNewer);
    }
}

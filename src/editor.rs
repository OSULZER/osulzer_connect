//! Built-in text editor for configuration files and scripts: line numbers, syntax highlighting
//! for about 60 languages (syntect, the engine Sublime Text uses), language detection from the
//! file name or the first line (`#!/bin/bash`, `<?xml`...), find, and Ctrl+S to save. Files from
//! the SSH browser are saved back to the server.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use egui::{Color32, RichText, Vec2};
use egui_extras::syntax_highlighting::{CodeTheme, SyntectSettings, highlight_with};

use crate::i18n::{t, tf};
use crate::theme;

/// Lets an editor upload a file where it came from: through an SSH browser's connection or
/// through a file tab's transfer queue.
#[derive(Clone)]
pub struct RemoteHandle {
    up: std::sync::Arc<dyn Fn(PathBuf, String) -> bool + Send + Sync>,
}

impl RemoteHandle {
    pub fn new(up: impl Fn(PathBuf, String) -> bool + Send + Sync + 'static) -> RemoteHandle {
        RemoteHandle { up: std::sync::Arc::new(up) }
    }
    pub fn upload(&self, local: PathBuf, remote: String) -> bool {
        (self.up)(local, remote)
    }
}

fn syntect() -> &'static SyntectSettings {
    static S: OnceLock<SyntectSettings> = OnceLock::new();
    S.get_or_init(SyntectSettings::default)
}

/// Every language the highlighter knows, by name, sorted.
pub fn languages() -> &'static [String] {
    static L: OnceLock<Vec<String>> = OnceLock::new();
    L.get_or_init(|| {
        let mut v: Vec<String> = syntect().ps.syntaxes().iter().map(|s| s.name.clone()).collect();
        v.sort_by_key(|s| s.to_lowercase());
        v.dedup();
        v
    })
}

/// Guess the language from the file name, then from the first line.
pub fn detect(name: &str, text: &str) -> String {
    let ps = &syntect().ps;
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let lower = base.to_lowercase();
    // Well-known file names without a telling extension.
    let by_name = match lower.as_str() {
        "makefile" | "gnumakefile" => Some("Makefile"),
        ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".bash_aliases" | "profile" | "bashrc" | ".env" | "environment" => Some("Bourne Again Shell (bash)"),
        "dockerfile" | "containerfile" => Some("Bourne Again Shell (bash)"),
        "crontab" | "fstab" | "hosts" | "sshd_config" | "ssh_config" | "config" | "authorized_keys" | "known_hosts" => Some("Bourne Again Shell (bash)"),
        _ => None,
    };
    if let Some(n) = by_name {
        if ps.find_syntax_by_name(n).is_some() {
            return n.to_string();
        }
    }
    if let Some((_, ext)) = lower.rsplit_once('.') {
        if let Some(s) = ps.find_syntax_by_extension(ext) {
            return s.name.clone();
        }
        // Configuration formats the default set has no grammar for: closest match.
        let similar = match ext {
            "conf" | "cfg" | "cnf" | "service" | "timer" | "socket" | "env" | "rules" => Some("Bourne Again Shell (bash)"),
            "ini" | "toml" | "properties" | "desktop" => Some("Java Properties"),
            "yml" => Some("YAML"),
            "log" => Some("Plain Text"),
            _ => None,
        };
        if let Some(n) = similar {
            if ps.find_syntax_by_name(n).is_some() {
                return n.to_string();
            }
        }
    }
    let first = text.lines().next().unwrap_or("");
    if let Some(s) = ps.find_syntax_by_first_line(first) {
        return s.name.clone();
    }
    if first.starts_with("#!") && (first.contains("sh") || first.contains("bash")) {
        return "Bourne Again Shell (bash)".into();
    }
    "Plain Text".into()
}

pub struct Editor {
    /// What the tab shows ("nginx.conf on web01").
    pub title: String,
    /// The file on this computer (for remote files: the downloaded copy).
    pub local: PathBuf,
    /// For files from the SSH browser: where to upload on save.
    pub remote: Option<(RemoteHandle, String)>,
    pub text: String,
    saved: String,
    pub lang: String,
    wrap: bool,
    numbers: bool,
    font: f32,
    find: String,
    show_find: bool,
    find_from: usize,
    /// The hit of the search that is marked in the text (byte offsets), while it still fits it.
    hit: Option<(usize, usize)>,
    /// The search field takes the keyboard in the next frame (Ctrl+F).
    focus_find: bool,
    pub status: String,
    /// The status text is an error (shown in red).
    status_err: bool,
    /// Cursor position to jump to after a find.
    goto: Option<(usize, usize)>,
    /// How the file's bytes became text, so saving writes the same kind of bytes.
    encoding: Encoding,
    /// Kept from the last change of the text (see `text_changed`), not worked out every frame:
    /// whether it differs from the saved text, and its number of lines.
    dirty: bool,
    lines: usize,
    /// The cursor place the status line's line and column were worked out for.
    pos_for: Option<usize>,
}

/// Line and column (both from 1, in characters) of the place before character `index`.
pub fn line_col(text: &str, index: usize) -> (usize, usize) {
    let (mut line, mut col) = (1, 1);
    for c in text.chars().take(index) {
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// How many lines the text has for the line numbers: an empty last line counts.
pub fn count_lines(text: &str) -> usize {
    text.lines().count().max(1) + usize::from(text.ends_with('\n'))
}

/// The largest file the editor opens.
const MAX_SIZE: u64 = 20 * 1024 * 1024;

/// The encoding a file was read with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    /// One byte per character (ISO-8859-1). Used for every file that is not valid UTF-8,
    /// because it gives each byte back unchanged on save.
    Latin1,
}

/// Bytes to text without losing any: UTF-8 when it is valid UTF-8, else one character per byte.
pub fn decode(bytes: Vec<u8>) -> (String, Encoding) {
    match String::from_utf8(bytes) {
        Ok(s) => (s, Encoding::Utf8),
        Err(e) => (e.as_bytes().iter().map(|b| *b as char).collect(), Encoding::Latin1),
    }
}

/// Text back to the file's bytes. `Err` names the first character the encoding cannot hold.
pub fn encode(text: &str, enc: Encoding) -> Result<Vec<u8>, char> {
    match enc {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::Latin1 => text.chars().map(|c| u8::try_from(c as u32).map_err(|_| c)).collect(),
    }
}

/// The next place `needle` stands in `text` at or after byte `from`, ignoring case, then from
/// the top. Start and end are byte offsets into `text` itself.
pub fn find_ci(text: &str, needle: &str, from: usize) -> Option<(usize, usize)> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return None;
    }
    let mut from = from.min(text.len());
    while !text.is_char_boundary(from) {
        from += 1;
    }
    // the byte length of the match starting at `rest`, if the needle stands there
    let match_len = |rest: &str| -> Option<usize> {
        let mut n = 0;
        for (i, c) in rest.char_indices() {
            for l in c.to_lowercase() {
                if n == needle.len() || needle[n] != l {
                    return None;
                }
                n += 1;
            }
            if n == needle.len() {
                return Some(i + c.len_utf8());
            }
        }
        None
    };
    let search = |lo: usize, hi: usize| text[lo..hi].char_indices().find_map(|(i, _)| match_len(&text[lo + i..]).map(|len| (lo + i, lo + i + len)));
    search(from, text.len()).or_else(|| search(0, from))
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|b| *b == 0)
}

impl Editor {
    pub fn open(local: &Path, remote: Option<(RemoteHandle, String)>, title: String) -> Result<Editor, String> {
        // asked before reading: a file of gigabytes is refused without loading it
        if std::fs::metadata(local).is_ok_and(|m| m.len() > MAX_SIZE) {
            return Err(t("editor.err.too_large").into());
        }
        let bytes = std::fs::read(local).map_err(|e| tf("editor.err.read", &[("path", &local.display()), ("error", &e)]))?;
        if bytes.len() as u64 > MAX_SIZE {
            return Err(t("editor.err.too_large").into());
        }
        if looks_binary(&bytes) {
            return Err(t("editor.err.binary").into());
        }
        let (text, encoding) = decode(bytes);
        let name = remote.as_ref().map(|(_, r)| r.clone()).unwrap_or_else(|| local.display().to_string());
        let lang = detect(&name, &text);
        Ok(Editor { title, local: local.to_path_buf(), remote, saved: text.clone(), text, lang, wrap: false, numbers: true, font: 15.0, find: String::new(), show_find: false, find_from: 0, hit: None, focus_find: false, status: if encoding == Encoding::Latin1 { t("editor.latin1").into() } else { String::new() }, status_err: false, goto: None, encoding, dirty: false, lines: 1, pos_for: None }.counted())
    }

    /// A new text that belongs to no file yet; the first save asks where it goes.
    pub fn empty(title: String) -> Editor {
        Editor { title, local: PathBuf::new(), remote: None, saved: String::new(), text: String::new(), lang: detect("", ""), wrap: false, numbers: true, font: 15.0, find: String::new(), show_find: false, find_from: 0, hit: None, focus_find: false, status: String::new(), status_err: false, goto: None, encoding: Encoding::Utf8, dirty: false, lines: 1, pos_for: None }.counted()
    }

    /// The text belongs to no file yet.
    pub fn unnamed(&self) -> bool {
        self.remote.is_none() && self.local.as_os_str().is_empty()
    }

    /// Gives a new text its file: the tab is named after it and the language follows its name.
    pub fn set_file(&mut self, file: PathBuf) {
        self.title = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.lang = detect(&file.display().to_string(), &self.text);
        self.local = file;
    }

    /// Replaces a new, untouched text by a file of this computer.
    fn open_here(&mut self) {
        let Some(p) = rfd::FileDialog::new().set_title(t("app.dialog.open_text_file")).pick_file() else { return };
        let title = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        match Editor::open(&p, None, title) {
            Ok(e) => *self = e,
            Err(e) => {
                self.status = e;
                self.status_err = true;
            }
        }
    }

    fn counted(mut self) -> Self {
        self.text_changed();
        self
    }

    /// Discards the changes and reads the file again.
    pub fn reload(&mut self) {
        // as bytes, like opening: a file that is not UTF-8 is read all the same
        if let Ok(bytes) = std::fs::read(&self.local) {
            let (text, encoding) = decode(bytes);
            self.text = text.clone();
            self.saved = text;
            self.encoding = encoding;
            self.status = t("editor.reloaded").into();
            self.status_err = false;
            self.text_changed();
        }
    }

    /// To be called after `text` was changed: brings what is kept about it up to date.
    pub fn text_changed(&mut self) {
        self.dirty = self.text != self.saved;
        self.lines = count_lines(&self.text);
        self.pos_for = None;
        self.hit = None;
    }

    pub fn modified(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self) {
        if self.unnamed() {
            let Some(p) = rfd::FileDialog::new().set_title(t("editor.save_as")).save_file() else { return };
            self.set_file(p);
        }
        self.status_err = false;
        let bytes = match encode(&self.text, self.encoding) {
            Ok(b) => b,
            Err(c) => {
                self.status = tf("editor.err.encoding", &[("char", &c)]);
                self.status_err = true;
                return;
            }
        };
        match std::fs::write(&self.local, bytes) {
            Ok(()) => {
                if let Some((h, path)) = &self.remote {
                    if h.upload(self.local.clone(), path.clone()) {
                        self.saved = self.text.clone();
                        self.status = tf("editor.saved_uploaded", &[("path", &path)]);
                    } else {
                        // still counts as changed: the server does not have it
                        self.status = t("editor.saved_not_uploaded").into();
                        self.status_err = true;
                    }
                } else {
                    self.saved = self.text.clone();
                    self.status = tf("editor.saved", &[("path", &self.local.display())]);
                }
            }
            Err(e) => {
                self.status = tf("editor.err.save", &[("error", &e)]);
                self.status_err = true;
            }
        }
        // the saved text may have caught up with the shown one
        self.text_changed();
    }

    fn find_next(&mut self) {
        if self.find.is_empty() {
            return;
        }
        self.status_err = false;
        match find_ci(&self.text, &self.find, self.find_from) {
            Some((i, end)) => {
                self.hit = Some((i, end));
                self.goto = Some((i, end));
                self.find_from = end;
                let line = self.text[..i].matches('\n').count() + 1;
                self.status = tf("editor.found", &[("line", &line)]);
            }
            None => {
                self.hit = None;
                self.status_err = true;
                self.status = tf("editor.not_found", &[("text", &self.find)]);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, active: bool) {
        let p = theme::pal();
        if active {
            let save = ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::S)));
            if save {
                self.save();
            }
            if ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::F))) {
                self.show_find = true;
                self.focus_find = true;
            }
        }
        // Toolbar.
        egui::Frame::new().fill(p.toolbar).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let label = if self.modified() { t("editor.save_modified") } else { t("editor.save") };
                if theme::primary(ui, label).on_hover_text(t("editor.save_tip")).clicked() {
                    self.save();
                }
                if self.unnamed() {
                    if ui.button(t("editor.open")).on_hover_text(t("app.dialog.open_text_file")).clicked() {
                        self.open_here();
                    }
                } else if ui.button(t("editor.reload")).on_hover_text(t("editor.reload_tip")).clicked() {
                    self.reload();
                }
                if ui.toggle_value(&mut self.show_find, t("editor.find")).on_hover_text("Ctrl+F").changed() { // i18n-ok: a key
                    self.focus_find = self.show_find;
                }
                ui.separator();
                ui.label(t("editor.language"));
                egui::ComboBox::from_id_salt(("lang", self.local.display().to_string())).selected_text(self.lang.clone()).width(190.0).height(420.0).show_ui(ui, |ui| {
                    for l in languages() {
                        ui.selectable_value(&mut self.lang, l.clone(), l);
                    }
                });
                ui.add(egui::Checkbox::new(&mut self.numbers, t("editor.line_numbers")));
                ui.add(egui::Checkbox::new(&mut self.wrap, t("editor.wrap")));
                ui.add(egui::DragValue::new(&mut self.font).range(8.0..=32.0).speed(0.2).prefix(t("editor.font_prefix")));
            });
            if self.show_find {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.find).hint_text(t("editor.find_hint")).margin(egui::Margin::symmetric(8, 4)).desired_width(260.0));
                    if std::mem::take(&mut self.focus_find) {
                        r.request_focus();
                        // what stands in the field is replaced by what is typed next
                        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(self.find.chars().count()))));
                            st.store(ui.ctx(), r.id);
                        }
                    }
                    if r.changed() {
                        // typing searches at once, from the top
                        self.find_from = 0;
                        self.hit = None;
                        self.find_next();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button(t("editor.find_next")).on_hover_text("Enter").clicked() || enter { // i18n-ok: a key
                        self.find_next();
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.show_find = false;
                    }
                });
            } else {
                self.hit = None;
            }
        });

        // Status line at the bottom.
        let status_h = 22.0;
        let full = ui.available_rect_before_wrap();
        let (body, status_rect) = full.split_top_bottom_at_y(full.bottom() - status_h);
        let lines = self.lines;
        let font = egui::FontId::monospace(self.font);
        let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
        let digit_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
        let gutter_w = if self.numbers && !self.wrap { digit_w * (lines.to_string().len().max(3) as f32) + 18.0 } else { 0.0 };
        let dark = theme::is_dark();
        let code_theme = if dark { CodeTheme::dark(self.font) } else { CodeTheme::light(self.font) };
        let lang = self.lang.clone();
        let wrap = self.wrap;
        let bg = if dark { Color32::from_rgb(16, 18, 21) } else { Color32::WHITE };

        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        child.painter().rect_filled(body, 0.0, bg);
        let goto = self.goto.take();
        let text_id = egui::Id::new(("editor_text", self.local.display().to_string()));
        egui::ScrollArea::both().id_salt(("editor_scroll", self.local.display().to_string())).auto_shrink([false, false]).show(&mut child, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if gutter_w > 0.0 {
                    // Line numbers, in the same font and row height as the text.
                    let h = lines as f32 * row_h + 8.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(gutter_w, h.max(body.height())), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 0.0, if dark { Color32::from_rgb(24, 26, 30) } else { Color32::from_rgb(245, 247, 250) });
                    ui.painter().line_segment([rect.right_top(), rect.right_bottom()], egui::Stroke::new(1.0, p.border));
                    let clip = ui.clip_rect();
                    let first = (((clip.top() - rect.top() - 4.0) / row_h).floor().max(0.0)) as usize;
                    let last = ((((clip.bottom() - rect.top()) / row_h).ceil()) as usize + 1).min(lines);
                    for n in first..last {
                        let y = rect.top() + n as f32 * row_h;
                        ui.painter().text(egui::pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_TOP, (n + 1).to_string(), font.clone(), p.weak);
                    }
                }
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let mut job = highlight_with(ui.ctx(), ui.style(), &code_theme, buf.as_str(), &lang, syntect());
                    job.wrap.max_width = if wrap { wrap_width } else { f32::INFINITY };
                    ui.ctx().fonts_mut(|f| f.layout_job(job))
                };
                let width = if wrap { (body.width() - gutter_w - 16.0).max(100.0) } else { (body.width() - gutter_w).max(100.0) };
                let out = egui::TextEdit::multiline(&mut self.text)
                    .id(text_id)
                    .code_editor()
                    .lock_focus(true)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 4 })
                    .desired_width(width)
                    .desired_rows(((body.height() / row_h) as usize).max(4))
                    .layouter(&mut layouter)
                    .show(ui);
                // The hit gets its own mark: the selection of the text is only drawn while the text
                // has the keyboard, and during a search the search field has it.
                if let Some((i, end)) = self.hit.filter(|(i, end)| self.text.is_char_boundary(*i) && self.text.is_char_boundary(*end) && *end <= self.text.len()) {
                    let a = out.galley.pos_from_cursor(egui::text::CCursor::new(self.text[..i].chars().count()));
                    let b = out.galley.pos_from_cursor(egui::text::CCursor::new(self.text[..end].chars().count()));
                    if (a.top() - b.top()).abs() < 1.0 {
                        let mark = egui::Rect::from_min_max(a.left_top(), b.right_bottom()).translate(out.galley_pos.to_vec2());
                        ui.painter().rect_filled(mark, 2.0, Color32::from_rgba_unmultiplied(255, 200, 0, 70));
                        ui.painter().rect_stroke(mark, 2.0, egui::Stroke::new(1.0, Color32::from_rgb(255, 200, 0)), egui::StrokeKind::Outside);
                    }
                }
                if let Some((i, end)) = goto {
                    let mut state = out.state.clone();
                    let ci = self.text[..i].chars().count();
                    let len = self.text[i..end].chars().count();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(ci), egui::text::CCursor::new(ci + len))));
                    state.store(ui.ctx(), text_id);
                    // where the hit really is: also far to the right in a long line, or in a wrapped one
                    let at = out.galley.pos_from_cursor(egui::text::CCursor::new(ci)).translate(out.galley_pos.to_vec2());
                    ui.scroll_to_rect(egui::Rect::from_min_size(at.left_top(), Vec2::new(digit_w * len as f32, row_h)), Some(egui::Align::Center));
                }
                if out.response.changed() {
                    self.text_changed();
                }
                // Line and column for the status line: only when the cursor or the text moved.
                if let Some(r) = out.cursor_range {
                    let ci = r.primary.index.0;
                    if self.pos_for != Some(ci) {
                        self.pos_for = Some(ci);
                        ui.ctx().data_mut(|d| d.insert_temp(text_id.with("pos"), line_col(&self.text, ci)));
                    }
                }
            });
        });

        // Status line.
        let mut st = ui.new_child(egui::UiBuilder::new().max_rect(status_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        st.painter().rect_filled(status_rect, 0.0, p.toolbar);
        st.add_space(10.0);
        let (line, col) = st.ctx().data(|d| d.get_temp::<(usize, usize)>(text_id.with("pos"))).unwrap_or((1, 1));
        let where_ = match &self.remote {
            Some((_, r)) => format!("🔐 {r}"),
            None if self.unnamed() => t("editor.unsaved").to_string(),
            None => self.local.display().to_string(),
        };
        st.label(RichText::new(where_).small().color(p.weak));
        st.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(10.0);
            ui.label(RichText::new(tf("editor.position", &[("line", &line), ("col", &col), ("lang", &self.lang), ("n", &lines)])).small().color(p.weak));
            if !self.status.is_empty() {
                ui.label(RichText::new(&self.status).small().color(if self.status_err { p.danger } else { p.ok }));
            }
        });
        ui.allocate_rect(full, egui::Sense::hover());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_not_utf8_comes_back_byte_for_byte() {
        let latin1 = b"name = M\xfcller\nprice = 5 \x80\n".to_vec();
        let (text, enc) = decode(latin1.clone());
        assert_eq!(enc, Encoding::Latin1);
        assert!(text.contains("Müller"));
        assert_eq!(encode(&text, enc).unwrap(), latin1);
        let edited = text.replace("5", "7");
        assert_eq!(encode(&edited, enc).unwrap(), b"name = M\xfcller\nprice = 7 \x80\n");
    }

    #[test]
    fn reloading_reads_a_file_that_is_not_utf8_too() {
        let dir = std::env::temp_dir().join(format!("oc-editor-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.conf");
        std::fs::write(&p, b"name = M\xfcller\n").unwrap();
        let mut e = Editor::open(&p, None, "a.conf".into()).unwrap();
        assert!(!e.modified());
        e.text.push_str("typed");
        e.text_changed();
        assert!(e.modified());
        e.reload();
        assert_eq!(e.text, "name = Müller\n");
        assert!(!e.modified());
        // and it is still saved as the bytes it was read from
        e.text = e.text.replace("name", "Name");
        e.text_changed();
        e.save();
        assert!(!e.modified(), "saved: no longer marked as changed");
        assert_eq!(std::fs::read(&p).unwrap(), b"Name = M\xfcller\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cursor_position_counts_lines_and_characters() {
        assert_eq!(line_col("", 0), (1, 1));
        assert_eq!(line_col("ab\ncäd", 2), (1, 3));
        assert_eq!(line_col("ab\ncäd", 3), (2, 1));
        assert_eq!(line_col("ab\ncäd", 5), (2, 3));
        // past the end counts as the end
        assert_eq!(line_col("ab\n", 99), (2, 1));
        assert_eq!((count_lines(""), count_lines("a"), count_lines("a\n"), count_lines("a\nb")), (1, 1, 2, 2));
    }

    #[test]
    fn utf8_stays_utf8() {
        let (text, enc) = decode("größe → 3".as_bytes().to_vec());
        assert_eq!((text.as_str(), enc), ("größe → 3", Encoding::Utf8));
        assert_eq!(encode(&text, enc).unwrap(), "größe → 3".as_bytes());
    }

    #[test]
    fn a_character_the_files_encoding_cannot_hold_is_named_not_mangled() {
        assert_eq!(encode("a→b", Encoding::Latin1), Err('→'));
    }

    #[test]
    fn an_empty_editor_has_no_file_until_it_is_given_one_and_then_saves_there() {
        let dir = std::env::temp_dir().join(format!("oc-editor-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut e = Editor::empty("neu".into());
        assert!(e.unnamed() && !e.modified());
        e.text.push_str("#!/bin/bash");
        e.text_changed();
        assert!(e.modified());
        let file = dir.join("lauf.sh");
        e.set_file(file.clone());
        e.save();
        assert!(!e.unnamed() && !e.modified());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "#!/bin/bash");
        assert_eq!(e.title, "lauf.sh");
        assert_eq!(e.lang, "Bourne Again Shell (bash)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hit_is_marked_until_the_text_or_the_search_changes() {
        let dir = std::env::temp_dir().join(format!("oc-editor-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "eins zwei
drei zwei
").unwrap();
        let mut e = Editor::open(&file, None, "a".into()).unwrap();
        e.find = "ZWEI".into();
        e.find_next();
        assert_eq!(e.hit, Some((5, 9)));
        e.find_next();
        assert_eq!(e.hit, Some((15, 19)), "the next one, not the same again");
        e.text.insert(0, 'x');
        e.text_changed();
        assert_eq!(e.hit, None, "the offsets belong to the old text");
        e.find = "nichts".into();
        e.find_next();
        assert_eq!(e.hit, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_ignores_case_and_answers_in_the_texts_own_offsets() {
        assert_eq!(find_ci("Hello World", "world", 0), Some((6, 11)));
        // lowercasing changes the byte length of what stands before the hit
        let text = "İİİ needle";
        let hit = find_ci(text, "NEEDLE", 0).unwrap();
        assert_eq!(&text[hit.0..hit.1], "needle");
        let text = "ẞ x Straße";
        let hit = find_ci(text, "STRASSE", 0);
        assert_eq!(hit, None);
        let hit = find_ci(text, "straße", 0).unwrap();
        assert_eq!(&text[hit.0..hit.1], "Straße");
    }

    #[test]
    fn find_goes_on_after_the_last_hit_and_wraps() {
        let text = "ab ab ab";
        assert_eq!(find_ci(text, "ab", 0), Some((0, 2)));
        assert_eq!(find_ci(text, "ab", 2), Some((3, 5)));
        assert_eq!(find_ci(text, "ab", 7), Some((0, 2)), "wraps to the top");
        assert_eq!(find_ci(text, "zz", 0), None);
        assert_eq!(find_ci("äb", "b", 1), Some((2, 3)), "a start inside a character moves on");
    }

    #[test]
    fn detects_languages() {
        assert_eq!(detect("/etc/script.py", ""), "Python");
        assert_eq!(detect("run", "#!/bin/bash\necho hi"), "Bourne Again Shell (bash)");
        assert_eq!(detect("data.json", "{}"), "JSON");
        assert!(languages().len() > 30);
    }
}

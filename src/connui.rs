//! The connection manager: the kinds of connection on the left, the details on the right.

use egui::{RichText, Vec2};

use crate::app::{Action, App};
use crate::i18n::t;
use crate::session::{Kind, Session};
use crate::store::Store;
use crate::theme;
use crate::ui::choice_label;

/// The groups of the list on the left: the i18n key of the title and its kinds, in list order.
/// WSL only on Windows, or when the session being edited is one (so it still shows as chosen).
pub fn groups(windows: bool, current: Kind) -> Vec<(&'static str, Vec<Kind>)> {
    let terminal = if windows || current == Kind::Wsl { vec![Kind::Ssh, Kind::Shell, Kind::Wsl] } else { vec![Kind::Ssh, Kind::Shell] };
    vec![
        ("conn.group.terminal", terminal),
        ("conn.group.files", vec![Kind::Sftp, Kind::Ftp]),
        ("conn.group.screen", vec![Kind::Rdp, Kind::Vnc]),
        ("conn.group.bookmarks", vec![Kind::Browser, Kind::File]),
    ]
}

/// The name of a kind in the list.
pub fn kind_name(k: Kind) -> String {
    t(match k {
        Kind::Ssh => "conn.kind.ssh",
        Kind::Shell => "conn.kind.shell",
        Kind::Wsl => "conn.kind.wsl",
        Kind::Sftp => "conn.kind.sftp",
        Kind::Ftp => "conn.kind.ftp",
        Kind::Rdp => "conn.kind.rdp",
        Kind::Vnc => "conn.kind.vnc",
        Kind::Browser => "conn.kind.browser",
        Kind::File => "conn.kind.file",
    })
    .to_string()
}

/// Another kind for the session being edited. What was typed stays; the port follows the new
/// kind only while it is still the old kind's default (or not set).
pub fn switch_kind(s: &mut Session, k: Kind) {
    if s.port == s.kind.default_port() || s.port == 0 {
        s.port = k.default_port();
    }
    s.kind = k;
}

/// Sessions that open in a terminal tab and so use the terminal settings: the shells, and the
/// viewers started as an outside program (VNC, and RDP when it is not shown in the app).
pub fn has_terminal(s: &Session) -> bool {
    matches!(s.kind, Kind::Ssh | Kind::Shell | Kind::Wsl | Kind::Vnc) || (s.kind == Kind::Rdp && s.rdp_external)
}

/// The folder to create for what was typed in "new folder": tidied like a session's folder;
/// nothing when no name is left or the folder is there already.
pub fn new_folder(typed: &str, existing: &[String]) -> Option<String> {
    let name = folder_to_save(typed, &[]);
    (!name.is_empty() && !existing.contains(&name)).then_some(name)
}

/// Kinds with network settings (the jump host).
pub fn has_network(k: Kind) -> bool {
    matches!(k, Kind::Ssh | Kind::Sftp)
}

/// Every folder of the session tree once, sorted: empty ones the person created and the parents
/// of nested folders too, named exactly as the sidebar has them.
pub fn folder_choices(store: &Store) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for f in store.folders.iter().chain(store.sessions.iter().map(|s| &s.folder)) {
        let mut p = f.as_str();
        while !p.is_empty() {
            all.push(p.to_string());
            p = p.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
        }
    }
    all.sort();
    all.dedup();
    all
}

/// The folder a session is saved in for what was typed: an existing folder as it is, anything
/// else tidied (no spaces around the parts, no empty parts), so no look-alike folders appear.
pub fn folder_to_save(typed: &str, existing: &[String]) -> String {
    if existing.iter().any(|f| f == typed) {
        return typed.to_string();
    }
    typed.split('/').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

/// What the list of saved credentials says below its entries: the key of the hint, if any.
/// `None` for the names means the vault is locked.
pub fn cred_hint(names: Option<&[String]>) -> Option<&'static str> {
    match names {
        None => Some("ui.editor.unlock_hint"),
        Some([]) => Some("conn.no_credentials"),
        Some(_) => None,
    }
}

/// The password typed in the window, if it is to be used: saved credentials bring their own, and
/// a kind that logs in nowhere has none.
pub fn typed_password<'a>(s: &Session, typed: &'a str) -> Option<&'a str> {
    (s.kind.saves_password() && s.credential.is_empty() && !typed.is_empty()).then_some(typed)
}

/// Height the window needs around its two columns: its place below the top edge, the title,
/// the buttons and the margins.
pub const CHROME_H: f32 = 220.0;

/// Height for the two columns in a viewport of height `h`; both scroll, so the buttons below
/// stay on screen in a low window too.
pub fn body_height(h: f32) -> f32 {
    (h - CHROME_H).max(120.0)
}

// ---------------------------------------------------------------------------
// The window

impl App {
    pub fn session_editor(&mut self, ctx: &egui::Context) {
        let Some(mut ed) = self.editor.take() else { return };
        let creds = self.vault.as_ref().map(|_| self.credential_names());
        let folders = folder_choices(&self.store);
        // the kind the editor was opened with stays in the list (WSL outside Windows)
        let opened_as = ed.orig.as_ref().map(|o| o.kind).unwrap_or(ed.s.kind);
        let mut keep = true;
        let mut save = false;
        let mut start = false;
        let mut unlock = false;
        let known = {
            let e = crate::pwui::entry_for(&ed.s);
            self.vault.as_ref().is_some_and(|v| v.find(&e.protocol, &e.user, &e.server, e.port).is_some())
        };
        let can_unlock = self.vault.is_none() && crate::vault::exists();
        let title = if ed.index.is_some() { t("conn.title_edit") } else { t("conn.title_new") };
        let screen = ctx.content_rect();
        let body = body_height(screen.height());
        // free to move, also most of the way out of the picture; the title stays within reach
        let roam = egui::Rect::from_min_max(screen.min - Vec2::new(700.0, 0.0), screen.max + Vec2::new(700.0, 500.0));
        egui::Window::new(title).id(egui::Id::new("Session settings")).collapsible(false).default_width(860.0).resizable(true).pivot(egui::Align2::CENTER_TOP).default_pos([screen.center().x, 60.0]).constrain_to(roam).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                kind_list(ui, &mut ed.s, body, opened_as);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical().id_salt("conn_form").max_height(body).auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        unlock = form(ui, &mut ed.s, &mut ed.password, known, can_unlock, creds.as_deref(), &folders);
                    });
                });
            });
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary(ui, &format!("  {}  ", t("conn.save_connect"))).clicked() {
                        save = true;
                        start = true;
                    }
                    if ui.button(t("ui.editor.save_only")).clicked() {
                        save = true;
                    }
                    if ui.button(t("conn.connect_only")).clicked() {
                        start = true;
                    }
                    if ui.button(t("common.cancel")).clicked() {
                        keep = false;
                    }
                });
            });
        });
        if unlock && self.vault_dialog.is_none() {
            self.vault_dialog = Some(crate::pwui::VaultDialog::unlock(None));
        }
        if save || start {
            if let Some(pw) = typed_password(&ed.s, &ed.password) {
                // known to this run at once, so connecting does not ask for it again
                self.passwords.insert(crate::app::session_key(&ed.s), pw.to_string());
                if save {
                    self.save_password(&ed.s, pw);
                }
            }
        }
        if save {
            ed.s.folder = folder_to_save(&ed.s.folder, &folders);
            match ed.index {
                Some(i) if i < self.store.sessions.len() => {
                    let current = std::mem::replace(&mut self.store.sessions[i], ed.s.clone());
                    // the grants follow the session the editor was opened with, not whatever sits at the index now
                    let old = ed.orig.clone().unwrap_or(current);
                    self.agents_follow(&old, Some(&ed.s));
                }
                _ => self.store.sessions.push(ed.s.clone()),
            }
            self.dirty = true;
            keep = false;
        }
        if start {
            self.actions.push(Action::Open(ed.s.clone()));
            keep = false;
        }
        if keep {
            self.editor = Some(ed);
        }
    }
}

/// The list of kinds on the left, in groups; a click switches the kind of the edited session.
fn kind_list(ui: &mut egui::Ui, s: &mut Session, max_height: f32, opened_as: Kind) {
    let p = theme::pal();
    egui::Frame::new().fill(p.panel).corner_radius(8.0).inner_margin(egui::Margin::symmetric(6, 8)).show(ui, |ui| egui::ScrollArea::vertical().id_salt("conn_kinds").max_height(max_height - 16.0).show(ui, |ui| ui.vertical(|ui| {
        ui.set_width(196.0);
        for (gi, (key, kinds)) in groups(cfg!(windows), opened_as).into_iter().enumerate() {
            if gi > 0 {
                ui.add_space(6.0);
            }
            ui.label(RichText::new(t(key).to_uppercase()).small().strong().color(p.weak));
            for k in kinds {
                let sel = s.kind == k;
                let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::click());
                let painter = ui.painter();
                if sel {
                    painter.rect_filled(rect, 5.0, p.accent_soft);
                    painter.rect_filled(egui::Rect::from_min_size(rect.left_top() + Vec2::new(0.0, 4.0), Vec2::new(3.0, rect.height() - 8.0)), 1.5, p.accent);
                } else if r.hovered() {
                    painter.rect_filled(rect, 5.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let (label, rgb) = k.badge();
                let badge = theme::kind_badge(&painter, egui::pos2(rect.left() + 10.0, rect.center().y), label, rgb);
                painter.text(egui::pos2(badge.right() + 9.0, rect.center().y), egui::Align2::LEFT_CENTER, kind_name(k), egui::FontId::proportional(13.5), if sel { p.text } else { theme::tint(p.weak, p.text, 0.5) });
                if r.clicked() && !sel {
                    switch_kind(s, k);
                }
            }
        }
    })));
}

/// Width of the label column of the form, the same in every section.
const LABEL_W: f32 = 120.0;

/// The form on the right: what is needed to connect, where it is stored, and the rest folded.
/// `known`: the password manager already holds a password for this connection. Returns whether
/// the person asked to unlock the password manager (`can_unlock`: it is locked).
fn form(ui: &mut egui::Ui, s: &mut Session, password: &mut String, known: bool, can_unlock: bool, creds: Option<&[String]>, folders: &[String]) -> bool {
    let mut unlock = false;
    theme::section(ui, &t("conn.section.connection"));
    ui.add_space(2.0);
    ui.spacing_mut().item_spacing = Vec2::new(10.0, 8.0);
    egui::Grid::new("conn_basic").num_columns(2).min_col_width(LABEL_W).spacing([10.0, 8.0]).show(ui, |ui| match s.kind {
        Kind::Ssh | Kind::Rdp | Kind::Vnc | Kind::Ftp | Kind::Sftp => {
            ui.label(t("ui.editor.host"));
            ui.add(egui::TextEdit::singleline(&mut s.host).desired_width(320.0));
            ui.end_row();
            ui.label(t("ui.editor.user"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.user).desired_width(180.0));
                ui.label(t("ui.port"));
                ui.add(egui::DragValue::new(&mut s.port).range(1..=65535));
            });
            ui.end_row();
            if s.kind.saves_password() {
                ui.label(t("conn.password"));
                if s.credential.is_empty() {
                    let hint = if known { t("conn.password.known") } else { t("conn.password.hint") };
                    ui.add(egui::TextEdit::singleline(password).password(true).hint_text(hint).desired_width(320.0));
                } else {
                    ui.label(RichText::new(t("conn.password.from_credentials")).color(theme::pal().weak));
                }
                ui.end_row();
                ui.label(t("ui.editor.credentials"));
                ui.horizontal(|ui| {
                    let shown = if s.credential.is_empty() { t("ui.editor.none").to_string() } else { s.credential.clone() };
                    egui::ComboBox::from_id_salt("cred").selected_text(shown).width(240.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.credential, String::new(), t("ui.editor.none"));
                        for c in creds.unwrap_or_default() {
                            ui.selectable_value(&mut s.credential, c.clone(), c);
                        }
                        if let Some(key) = cred_hint(creds) {
                            ui.label(t(key));
                        }
                    });
                    if can_unlock && ui.button(t("agents.vault.unlock")).on_hover_text(t("ui.editor.unlock_hint")).clicked() {
                        unlock = true;
                    }
                });
                ui.end_row();
            }
        }
        Kind::Shell => {
            ui.label(t("ui.editor.shell"));
            ui.add(egui::TextEdit::singleline(&mut s.shell).hint_text(t("ui.editor.shell_hint")).desired_width(320.0));
            ui.end_row();
            ui.label(t("ui.editor.workdir"));
            ui.add(egui::TextEdit::singleline(&mut s.workdir).hint_text(t("ui.editor.workdir_hint")).desired_width(320.0));
            ui.end_row();
        }
        Kind::Wsl => {
            ui.label(t("ui.editor.distro"));
            ui.add(egui::TextEdit::singleline(&mut s.shell).hint_text(t("ui.editor.default_hint")).desired_width(320.0));
            ui.end_row();
        }
        Kind::File => {
            ui.label(t("ui.editor.path"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.path).desired_width(320.0));
                if ui.button("📁").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        s.path = p.display().to_string();
                    }
                }
            });
            ui.end_row();
        }
        Kind::Browser => {
            ui.label(t("ui.editor.url"));
            ui.add(egui::TextEdit::singleline(&mut s.path).hint_text("https://").desired_width(320.0)); // i18n-ok
            ui.end_row();
        }
    });
    ui.add_space(10.0);
    theme::section(ui, &t("conn.section.storage"));
    ui.add_space(2.0);
    let hint = s.display_name();
    egui::Grid::new("conn_storage").num_columns(2).min_col_width(LABEL_W).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label(t("conn.name"));
        ui.add(egui::TextEdit::singleline(&mut s.name).hint_text(hint).desired_width(320.0));
        ui.end_row();
        ui.label(t("conn.folder"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut s.folder).hint_text(t("ui.editor.folder_hint")).desired_width(240.0));
            // nothing to choose from: no dropdown that would open empty
            if !folders.is_empty() {
                egui::ComboBox::from_id_salt("conn_folder").selected_text("").width(24.0).show_ui(ui, |ui| {
                    for f in folders {
                        ui.selectable_value(&mut s.folder, f.clone(), f);
                    }
                });
            }
        });
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            let mut custom = s.tab_color.is_some();
            if ui.checkbox(&mut custom, t("ui.editor.tab_color")).changed() {
                s.tab_color = if custom { Some([38, 110, 190]) } else { None };
            }
            if let Some(c) = s.tab_color.as_mut() {
                ui.color_edit_button_srgb(c);
            }
        });
        ui.end_row();
    });
    ui.add_space(8.0);
    egui::CollapsingHeader::new(t("conn.section.advanced")).id_salt("conn_adv").show(ui, |ui| advanced_page(ui, s));
    if has_terminal(s) {
        egui::CollapsingHeader::new(t("conn.section.terminal")).id_salt("conn_term").show(ui, |ui| {
            egui::Grid::new("termset").num_columns(2).show(ui, |ui| {
                ui.label(t("ui.terminal_type"));
                egui::ComboBox::from_id_salt("stt").selected_text(s.term_type.clone()).show_ui(ui, |ui| {
                    for t in ["xterm", "xterm-256color", "vt100", "vt220", "linux", "screen-256color"] {
                        ui.selectable_value(&mut s.term_type, t.to_string(), t);
                    }
                });
                ui.end_row();
                ui.label(t("ui.cursor_type"));
                egui::ComboBox::from_id_salt("scur").selected_text(choice_label(&s.cursor)).show_ui(ui, |ui| {
                    for t in ["Block", "Underline", "Line"] {
                        ui.selectable_value(&mut s.cursor, t.to_string(), choice_label(t));
                    }
                });
                ui.end_row();
                ui.label(t("ui.editor.font_size"));
                ui.add(egui::DragValue::new(&mut s.font_size).range(0.0..=40.0));
                ui.end_row();
            });
            ui.checkbox(&mut s.lock_title, t("ui.editor.lock_title"));
        });
    }
    if has_network(s.kind) {
        egui::CollapsingHeader::new(t("conn.section.network")).id_salt("conn_net").show(ui, |ui| {
            ui.label(t("ui.editor.jump"));
            ui.add(egui::TextEdit::singleline(&mut s.jump_host).hint_text("user@gateway:22").desired_width(300.0)); // i18n-ok
            ui.small(t("ui.editor.jump_note"));
        });
    }
    egui::CollapsingHeader::new(t("conn.section.more")).id_salt("conn_more").show(ui, |ui| {
        egui::Grid::new("conn_more_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            ui.label(t("ui.editor.comments"));
            ui.text_edit_multiline(&mut s.comment);
            ui.end_row();
            ui.label(t("ui.editor.start_in"));
            egui::ComboBox::from_id_salt("startin").selected_text(choice_label(&s.start_in)).show_ui(ui, |ui| {
                for t in ["Normal tab", "Detached tab"] {
                    ui.selectable_value(&mut s.start_in, t.to_string(), choice_label(t));
                }
            });
            ui.end_row();
        });
    });
    unlock
}

fn advanced_page(ui: &mut egui::Ui, s: &mut Session) {
    match s.kind {
        Kind::Ssh => {
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.x11, t("ui.adv.x11"));
                ui.checkbox(&mut s.compression, t("ui.adv.compression"));
                ui.checkbox(&mut s.sftp_browser, t("ui.adv.sftp"));
            });
            ui.add_enabled(s.command.trim().is_empty(), egui::Checkbox::new(&mut s.show_dir, t("ui.adv.show_dir")))
                .on_hover_text(t("ui.adv.show_dir_tip"))
                .on_disabled_hover_text(t("ui.adv.show_dir_off"));
            ui.horizontal(|ui| {
                ui.label(t("ui.adv.command"));
                ui.add(egui::TextEdit::singleline(&mut s.command).desired_width(320.0));
                ui.checkbox(&mut s.keep_open, t("ui.adv.keep_open"));
            });
            ui.horizontal(|ui| {
                ui.label(t("ui.adv.key"));
                ui.add(egui::TextEdit::singleline(&mut s.private_key).desired_width(320.0));
                if ui.button("📁").clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_directory(dirs::home_dir().unwrap_or_default().join(".ssh")).pick_file() {
                        s.private_key = p.display().to_string();
                    }
                }
            });
        }
        Kind::Rdp => {
            ui.horizontal(|ui| {
                ui.label(t("ui.adv.rdp_where"));
                ui.radio_value(&mut s.rdp_external, false, t("ui.adv.rdp_in_app"));
                ui.radio_value(&mut s.rdp_external, true, t("ui.adv.rdp_external"));
            });
            ui.horizontal(|ui| {
                ui.label(t("ui.adv.resolution"));
                egui::ComboBox::from_id_salt("res").selected_text(choice_label(&s.resolution)).show_ui(ui, |ui| {
                    for r in ["Fit to terminal", "800x600", "1024x768", "1280x720", "1280x1024", "1600x900", "1920x1080"] {
                        ui.selectable_value(&mut s.resolution, r.to_string(), choice_label(r));
                    }
                });
            });
            if s.rdp_external {
                ui.horizontal(|ui| {
                    ui.label(t("ui.adv.extra"));
                    ui.add(egui::TextEdit::singleline(&mut s.extra).hint_text("/sound /drive:home,/home/me").desired_width(320.0)); // i18n-ok
                });
                ui.small(t("ui.adv.rdp"));
            } else {
                ui.small(t("ui.adv.rdp_in_app_hint"));
            }
        }
        Kind::Vnc => {
            ui.checkbox(&mut s.view_only, t("ui.adv.view_only"));
            ui.horizontal(|ui| {
                ui.label(t("ui.adv.extra"));
                ui.add(egui::TextEdit::singleline(&mut s.extra).desired_width(320.0));
            });
            ui.small(t("ui.adv.vnc"));
        }
        Kind::Ftp | Kind::Sftp => crate::ftp::forms::session_options(ui, s),
        Kind::Shell | Kind::Wsl => {
            ui.label(t("ui.adv.startup"));
            ui.text_edit_multiline(&mut s.startup);
        }
        Kind::File | Kind::Browser => {
            ui.label(t("ui.adv.open_default"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_list_every_kind_once_in_the_agreed_order() {
        let g = groups(true, Kind::Ssh);
        let keys: Vec<&str> = g.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, ["conn.group.terminal", "conn.group.files", "conn.group.screen", "conn.group.bookmarks"]);
        let kinds: Vec<Kind> = g.iter().flat_map(|(_, v)| v.clone()).collect();
        assert_eq!(kinds, [Kind::Ssh, Kind::Shell, Kind::Wsl, Kind::Sftp, Kind::Ftp, Kind::Rdp, Kind::Vnc, Kind::Browser, Kind::File]);
        assert_eq!(kinds.len(), Kind::ALL.len());
    }

    #[test]
    fn wsl_is_left_out_outside_windows() {
        assert!(!groups(false, Kind::Ssh).iter().any(|(_, v)| v.contains(&Kind::Wsl)));
    }

    #[test]
    fn switching_keeps_what_was_typed_and_a_custom_port() {
        let mut s = Session { kind: Kind::Ssh, host: "srv".into(), user: "me".into(), name: "n".into(), folder: "A/B".into(), port: 22, ..Default::default() };
        switch_kind(&mut s, Kind::Rdp);
        assert_eq!((s.kind, s.port, s.host.as_str(), s.user.as_str(), s.name.as_str(), s.folder.as_str()), (Kind::Rdp, 3389, "srv", "me", "n", "A/B"));
        s.port = 2222;
        switch_kind(&mut s, Kind::Ssh);
        assert_eq!(s.port, 2222);
        s.port = 0;
        switch_kind(&mut s, Kind::Ftp);
        assert_eq!(s.port, 21);
    }

    #[test]
    fn sections_per_kind() {
        let of = |kind| Session { kind, ..Default::default() };
        assert!(has_terminal(&of(Kind::Ssh)) && has_terminal(&of(Kind::Shell)) && has_terminal(&of(Kind::Wsl)));
        assert!(!has_terminal(&of(Kind::Ftp)) && !has_terminal(&of(Kind::Browser)) && !has_terminal(&of(Kind::File)));
        // VNC and RDP in an outside program run in a terminal tab and use its settings
        assert!(has_terminal(&of(Kind::Vnc)));
        assert!(has_terminal(&Session { kind: Kind::Rdp, rdp_external: true, ..Default::default() }));
        assert!(!has_terminal(&Session { kind: Kind::Rdp, rdp_external: false, ..Default::default() }));
        assert!(has_network(Kind::Ssh) && has_network(Kind::Sftp) && !has_network(Kind::Ftp));
    }

    #[test]
    fn folder_choices_are_unique_sorted_and_include_empty_folders() {
        let mut st = Store::default();
        st.folders = vec!["Leer".into(), "A".into()];
        st.sessions = vec![Session { folder: "A/B".into(), ..Default::default() }, Session { folder: "A".into(), ..Default::default() }, Session::default()];
        assert_eq!(folder_choices(&st), ["A", "A/B", "Leer"]);
    }

    #[test]
    fn folder_choices_include_parent_folders() {
        let mut st = Store::default();
        st.sessions = vec![Session { folder: "Arbeit/Server/Web".into(), ..Default::default() }];
        st.folders = vec!["Kunden".into()];
        assert_eq!(folder_choices(&st), ["Arbeit", "Arbeit/Server", "Arbeit/Server/Web", "Kunden"]);
    }

    #[test]
    fn folder_choices_name_the_folders_as_the_sidebar_has_them() {
        // an old folder with a space at the end is its own folder in the sidebar: picking it
        // must put the session there, not into a second folder that looks the same
        let mut st = Store::default();
        st.sessions = vec![Session { folder: "Kunden ".into(), ..Default::default() }];
        assert_eq!(folder_choices(&st), ["Kunden "]);
    }

    #[test]
    fn a_typed_folder_is_tidied_unless_it_names_an_existing_one() {
        let have = vec!["Kunden ".to_string(), "A/B".to_string()];
        assert_eq!(folder_to_save(" Work / Server ", &have), "Work/Server");
        assert_eq!(folder_to_save("A//B/", &have), "A/B");
        assert_eq!(folder_to_save("/", &have), "");
        assert_eq!(folder_to_save("Kunden ", &have), "Kunden ", "an existing folder is taken as it is");
    }

    #[test]
    fn the_list_keeps_wsl_while_a_wsl_session_is_edited() {
        // decided by the session the editor was opened with, so a click on another kind
        // does not take the way back away
        assert!(groups(false, Kind::Wsl).iter().any(|(_, v)| v.contains(&Kind::Wsl)));
    }

    #[test]
    fn a_wsl_session_keeps_its_entry_outside_windows() {
        let kinds: Vec<Kind> = groups(false, Kind::Wsl).into_iter().flat_map(|(_, v)| v).collect();
        assert_eq!(kinds.iter().filter(|k| **k == Kind::Wsl).count(), 1);
        assert_eq!(groups(true, Kind::Wsl).into_iter().flat_map(|(_, v)| v).filter(|k| *k == Kind::Wsl).count(), 1);
    }

    #[test]
    fn a_new_folder_is_tidied_and_not_made_twice() {
        let have = vec!["Business".to_string(), "Business/Web".to_string()];
        assert_eq!(new_folder("Business/ Kunden ", &have), Some("Business/Kunden".to_string()));
        assert_eq!(new_folder("Business/", &have), None, "only the parent that is already there");
        assert_eq!(new_folder(" Business / Web/", &have), None);
        assert_eq!(new_folder(" / ", &have), None);
    }

    #[test]
    fn a_typed_password_counts_unless_saved_credentials_are_chosen() {
        let mut s = Session { kind: Kind::Ssh, ..Session::default() };
        assert_eq!(typed_password(&s, "geheim"), Some("geheim"));
        assert_eq!(typed_password(&s, ""), None);
        s.credential = "admin".into();
        assert_eq!(typed_password(&s, "geheim"), None, "the chosen credentials bring their own password");
        let shell = Session { kind: Kind::Shell, ..Session::default() };
        assert_eq!(typed_password(&shell, "geheim"), None, "a local shell has no password to keep");
    }

    #[test]
    fn the_credential_hint_tells_a_locked_vault_from_an_empty_one() {
        assert_eq!(cred_hint(None), Some("ui.editor.unlock_hint"));
        assert_eq!(cred_hint(Some(&[])), Some("conn.no_credentials"));
        assert_eq!(cred_hint(Some(&["a".to_string()])), None);
    }

    #[test]
    fn the_body_leaves_room_for_the_buttons_in_a_low_window() {
        for h in [360.0, 420.0, 520.0, 650.0, 1080.0] {
            assert!(body_height(h) + CHROME_H <= h, "{h}");
        }
        assert!(body_height(100.0) >= 100.0, "still usable when tiny");
        assert_eq!(body_height(1000.0), 1000.0 - CHROME_H);
    }

    #[test]
    fn every_kind_has_a_name() {
        for k in Kind::ALL {
            assert!(!kind_name(k).trim().is_empty(), "{k:?}");
        }
    }
}

//! Password manager: master password dialogs, "save this password?" prompt, the manager window
//! (saved passwords and credentials) and how saved passwords are used to log in.

use egui::{Color32, RichText};

use crate::app::{Action, App, TabKind, session_key};
use crate::i18n::{t, tf};
use crate::session::Session;
use crate::vault::{self, Credential, PwEntry, Vault};

/// Export / import steps of the password manager.
#[derive(PartialEq, Clone, Copy)]
pub enum PwAction {
    ExportVault,
    ConfirmCsv,
    Csv,
    Import,
    /// The question before the master password is given up.
    ConfirmNoMaster,
}

#[derive(PartialEq, Clone, Copy)]
pub enum VaultMode {
    Unlock,
    Create,
    Change,
}

pub struct VaultDialog {
    pub mode: VaultMode,
    pub pw1: String,
    pub pw2: String,
    pub error: String,
    /// Start this session after the vault is unlocked (or the dialog is cancelled).
    pub open_after: Option<Session>,
    /// Save this password once the vault is open.
    pub save_after: Option<PwEntry>,
    /// Opening (or creating) without a master password was tried for this window already.
    auto_tried: bool,
    /// When to ask for the master password from now on, once the new one is set.
    prompt_after: Option<String>,
}

impl VaultDialog {
    pub fn unlock(open_after: Option<Session>) -> Self {
        VaultDialog { mode: VaultMode::Unlock, pw1: String::new(), pw2: String::new(), error: String::new(), open_after, save_after: None, auto_tried: false, prompt_after: None }
    }
    pub fn create(save_after: Option<PwEntry>) -> Self {
        VaultDialog { mode: VaultMode::Create, pw1: String::new(), pw2: String::new(), error: String::new(), open_after: None, save_after, auto_tried: false, prompt_after: None }
    }
}

pub(crate) fn entry_key(e: &PwEntry) -> String {
    format!("{}@{}:{}", e.user, e.server, e.port)
}

pub(crate) fn entry_for(s: &Session) -> PwEntry {
    PwEntry { protocol: s.kind.label().to_string(), user: s.user.clone(), server: s.host.clone(), port: s.port, password: String::new() }
}

impl App {
    /// A vault without a master password is opened without a question. True if the vault is open.
    pub fn auto_unlock(&mut self) -> bool {
        if self.vault.is_some() {
            return true;
        }
        match Vault::open_without_master() {
            Some(Ok(v)) => {
                self.vault = Some(v);
                self.vault_declined = false;
                self.load_vault_passwords();
                true
            }
            _ => false,
        }
    }

    /// Whether the person does without a master password: the open vault says so, and before
    /// there is a vault the setting does.
    fn master_off(&self) -> bool {
        match &self.vault {
            Some(v) => v.without_master(),
            None => !vault::exists() && self.store.settings.master_prompt == "never", // i18n-ok: stored setting value
        }
    }

    /// Without a master password the window that would ask for one has nothing to ask: the
    /// vault is opened, or a new one is created, right away. True if that settled the window.
    fn dialog_without_master(&mut self, d: &mut VaultDialog) -> bool {
        if d.auto_tried {
            return false;
        }
        d.auto_tried = true;
        match d.mode {
            VaultMode::Unlock => {
                if !self.auto_unlock() {
                    return false;
                }
                if let Some(e) = d.save_after.take() {
                    self.store_entry(e);
                }
                if let Some(s) = d.open_after.take() {
                    self.actions.push(Action::Open(s));
                }
                true
            }
            VaultMode::Create if self.master_off() => {
                let Ok(mut v) = Vault::create_without_master() else { return false };
                if let Some(e) = &d.save_after {
                    v.put(e.clone());
                }
                if v.save().is_err() {
                    return false;
                }
                d.save_after = None;
                self.vault = Some(v);
                self.load_vault_passwords();
                self.log(t("pw.log.created").into());
                true
            }
            _ => false,
        }
    }

    /// Copy every saved password into the passwords known to this run.
    pub(crate) fn load_vault_passwords(&mut self) {
        if let Some(v) = &self.vault {
            for e in &v.data.passwords {
                self.passwords.insert(entry_key(e), e.password.clone());
            }
            if let Some(c) = v.data.credentials.iter().find(|c| c.name == "AI API key") {
                if self.ai_key.is_empty() {
                    self.ai_key = c.password.clone();
                }
            }
        }
    }

    /// Use the session's saved credentials (user name and password) when it names some.
    pub fn apply_credential(&mut self, mut s: Session) -> Session {
        if s.credential.is_empty() {
            return s;
        }
        if let Some(c) = self.vault.as_ref().and_then(|v| v.credential(&s.credential)).cloned() {
            s.user = c.user.clone();
            if !c.password.is_empty() {
                self.passwords.insert(session_key(&s), c.password);
            }
        }
        s
    }

    /// A password worked for a session: save it as the settings say.
    pub fn offer_save(&mut self, s: &Session, password: &str) {
        if self.screenshot.is_some() || password.is_empty() || !s.credential.is_empty() {
            return;
        }
        let mut e = entry_for(s);
        e.password = password.to_string();
        if let Some(v) = &self.vault {
            if v.find(&e.protocol, &e.user, &e.server, e.port).map(|x| x.password == e.password).unwrap_or(false) {
                return;
            }
        }
        match self.store.settings.save_passwords.as_str() {
            "Never" => {}
            "Always" => self.store_entry(e),
            _ => {
                if self.save_prompt.is_none() {
                    self.save_prompt = Some((e, false));
                }
            }
        }
    }

    /// The person asked to keep this password in the vault (it opens the vault first if needed).
    pub fn save_password(&mut self, s: &Session, password: &str) {
        if self.screenshot.is_some() || password.is_empty() {
            return;
        }
        let mut e = entry_for(s);
        e.password = password.to_string();
        if let Some(v) = &self.vault {
            if v.find(&e.protocol, &e.user, &e.server, e.port).map(|x| x.password == e.password).unwrap_or(false) {
                return;
            }
        }
        self.store_entry(e);
    }

    fn store_entry(&mut self, e: PwEntry) {
        if let Some(v) = self.vault.as_mut() {
            let who = format!("{}@{}", e.user, e.server);
            v.put(e);
            match v.save() {
                Ok(()) => self.log(tf("pw.log.saved_in_vault", &[("who", &who)])),
                Err(err) => self.win.error = Some(tf("pw.error.vault_save_failed", &[("err", &err)])),
            }
        } else if vault::exists() {
            let mut d = VaultDialog::unlock(None);
            d.save_after = Some(e);
            self.vault_dialog = Some(d);
        } else {
            self.vault_dialog = Some(VaultDialog::create(Some(e)));
        }
    }

    /// Passwords typed at a terminal login prompt: once the prompt is gone and no
    /// "denied" message showed up, the login worked and the password may be saved.
    pub fn vault_step(&mut self) {
        let mut ready = Vec::new();
        let mut keep = Vec::new();
        for (id, s, pw, t) in std::mem::take(&mut self.pending_pw) {
            if t.elapsed().as_millis() < 2500 {
                keep.push((id, s, pw, t));
                continue;
            }
            let Some(tab) = self.tabs.iter().find(|x| x.id == id) else { continue };
            let TabKind::Term(term) = &tab.kind else { continue };
            if term.exited.is_some() {
                continue;
            }
            // the last lines that hold anything; a screen's worth is plenty to look in
            let lines = term.tail_text(60);
            let tail: String = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(4).cloned().collect::<Vec<_>>().join("\n").to_lowercase();
            let failed = tail.contains("denied") || tail.contains("incorrect") || tail.contains("failed") || term.at_secret_prompt();
            if !failed {
                ready.push((s, pw));
            }
        }
        self.pending_pw = keep;
        for (s, pw) in ready {
            self.offer_save(&s, &pw);
        }
    }

    fn pw_actions(&mut self, ctx: &egui::Context) {
        let Some(a) = self.pw_action.take() else { return };
        match a {
            PwAction::ExportVault => {
                if let Some(v) = &self.vault {
                    let _ = v.save();
                }
                if !vault::exists() {
                    self.win.error = Some(t("pw.error.no_vault").into());
                    return;
                }
                if let Some(p) = rfd::FileDialog::new().add_filter(t("pw.file.vault_filter"), &["vault"]).set_file_name(format!("passwords-{}.vault", crate::backup::stamp())).save_file() {
                    self.win.error = Some(match std::fs::copy(vault::path(), &p) {
                        Ok(_) => tf("pw.export.saved", &[("path", &p.display())]),
                        Err(e) => tf("pw.error.save_failed", &[("err", &e)]),
                    });
                }
            }
            PwAction::ConfirmCsv => {
                let mut answer = None;
                if crate::theme::escape(ctx) {
                    answer = Some(false);
                }
                crate::theme::modal(egui::Id::new("csv_warn")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    crate::theme::ask_header(ui, "⚠", crate::theme::pal().warn, t("pw.csv.title"), "");
                    ui.add(egui::Label::new(t("pw.csv.warning")).wrap());
                    match crate::theme::ask_buttons(ui, &[(t("common.cancel"), crate::theme::Btn::Plain), (t("pw.csv.export"), crate::theme::Btn::Danger)]) {
                        Some(1) => answer = Some(true),
                        Some(_) => answer = Some(false),
                        None => {}
                    }
                });
                match answer {
                    Some(true) => self.pw_action = Some(PwAction::Csv),
                    Some(false) => {}
                    None => self.pw_action = Some(PwAction::ConfirmCsv),
                }
            }
            PwAction::ConfirmNoMaster => {
                let mut answer = None;
                if crate::theme::escape(ctx) {
                    answer = Some(false);
                }
                crate::theme::modal(egui::Id::new("no_master_warn")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    crate::theme::ask_header(ui, "⚠", crate::theme::pal().warn, t("pw.nomaster.title"), "");
                    ui.add(egui::Label::new(t("pw.nomaster.warning")).wrap());
                    match crate::theme::ask_buttons(ui, &[(t("common.cancel"), crate::theme::Btn::Plain), (t("pw.nomaster.confirm"), crate::theme::Btn::Danger)]) {
                        Some(1) => answer = Some(true),
                        Some(_) => answer = Some(false),
                        None => {}
                    }
                });
                match answer {
                    Some(true) => {
                        let done = match self.vault.as_mut() {
                            Some(v) => v.remove_master().map_err(|e| tf("pw.error.vault_save_failed", &[("err", &e)])),
                            None if vault::exists() => Err(t("pw.nomaster.unlock_first").to_string()),
                            None => Ok(()),
                        };
                        match done {
                            Ok(()) => {
                                self.store.settings.master_prompt = "never".into(); // i18n-ok: stored setting value
                                self.dirty = true;
                                self.log(t("pw.log.master_removed").into());
                            }
                            Err(e) => self.win.error = Some(e),
                        }
                    }
                    Some(false) => {}
                    None => self.pw_action = Some(PwAction::ConfirmNoMaster),
                }
            }
            PwAction::Csv => {
                let Some(v) = &self.vault else { return };
                let text = crate::backup::vault_csv(&v.data);
                if let Some(p) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).set_file_name("passwords.csv").save_file() {
                    self.win.error = Some(match std::fs::write(&p, text) {
                        Ok(()) => tf("pw.csv.exported", &[("path", &p.display())]),
                        Err(e) => tf("pw.error.save_failed", &[("err", &e)]),
                    });
                }
            }
            PwAction::Import => {
                let Some(p) = rfd::FileDialog::new().add_filter(t("pw.file.vault_filter"), &["vault"]).pick_file() else { return };
                let ok = std::fs::read_to_string(&p).map(|t| t.contains("\"kdf\"") && t.contains("\"data\"")).unwrap_or(false);
                if !ok {
                    self.win.error = Some(t("pw.import.not_backup").into());
                    return;
                }
                let target = vault::path();
                if target.is_file() {
                    let _ = std::fs::copy(&target, target.with_extension("vault.bak"));
                }
                if let Some(d) = target.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                match std::fs::copy(&p, &target) {
                    Ok(_) => {
                        self.vault = None;
                        self.passwords.clear();
                        self.vault_declined = false;
                        self.vault_dialog = Some(VaultDialog::unlock(None));
                        self.log(tf("pw.log.imported", &[("path", &p.display())]));
                    }
                    Err(e) => self.win.error = Some(tf("pw.error.import_failed", &[("err", &e)])),
                }
            }
        }
    }

    /// The full-window unlock screen at start: nothing of the app shows until the master
    /// password is entered (or the person chooses to go on without saved passwords).
    pub fn lock_screen_ui(&mut self, ui: &mut egui::Ui) {
        let p = crate::theme::pal();
        let dark = crate::theme::is_dark();
        let rect = ui.max_rect();
        // Soft vertical gradient background.
        let (top, bottom) = if dark { (Color32::from_rgb(16, 22, 34), Color32::from_rgb(8, 10, 14)) } else { (Color32::from_rgb(226, 236, 250), Color32::from_rgb(246, 248, 252)) };
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.left_top(), top);
        mesh.colored_vertex(rect.right_top(), top);
        mesh.colored_vertex(rect.left_bottom(), bottom);
        mesh.colored_vertex(rect.right_bottom(), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        ui.painter().add(egui::Shape::mesh(mesh));
        if self.store.settings.home_animation {
            crate::homeart::show(ui, rect, bottom, self.screenshot.is_some());
        }

        let card_w = 400.0;
        let card = egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 30.0), egui::vec2(card_w, 420.0));
        let mut unlock = false;
        let mut skip = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(card), |ui| {
            egui::Frame::new()
                .fill(if dark { Color32::from_rgb(28, 31, 37) } else { Color32::WHITE })
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(16)
                .inner_margin(egui::Margin::symmetric(36, 32))
                .shadow(egui::Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(if dark { 170 } else { 50 }) })
                .show(ui, |ui| {
                    ui.set_width(card_w - 72.0);
                    ui.vertical_centered(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(72.0, 72.0), egui::Sense::hover());
                        crate::theme::logo(ui.painter(), r, 16.0, "🔑", egui::FontId::proportional(30.0));
                        ui.add_space(14.0);
                        ui.label(RichText::new(t("app.name")).size(24.0).strong().color(p.text));
                        ui.add_space(2.0);
                        ui.label(RichText::new(t("pw.lock.locked")).color(p.weak));
                        ui.label(RichText::new(t("pw.lock.enter")).color(p.weak));
                        ui.add_space(22.0);
                    });
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.lock_pw)
                            .password(true)
                            .hint_text(t("pw.master_password_hint"))
                            .font(egui::FontId::proportional(16.0))
                            .margin(egui::Margin::symmetric(12, 9))
                            .desired_width(f32::INFINITY),
                    );
                    if !r.has_focus() && self.lock_error.is_empty() && self.lock_pw.is_empty() {
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        unlock = true;
                    }
                    ui.add_space(8.0);
                    if !self.lock_error.is_empty() {
                        ui.label(RichText::new(format!("⚠ {}", self.lock_error)).color(p.danger));
                        ui.add_space(6.0);
                    }
                    let fill = p.primary;
                    if ui.add_sized([ui.available_width(), 40.0], egui::Button::new(RichText::new(t("pw.lock.unlock")).size(16.0).strong().color(Color32::WHITE)).fill(fill).stroke(egui::Stroke::NONE)).clicked() {
                        unlock = true;
                    }
                    ui.add_space(14.0);
                    ui.vertical_centered(|ui| {
                        if ui.add(egui::Label::new(RichText::new(t("pw.lock.skip")).color(p.accent)).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            skip = true;
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(t("pw.lock.later")).small().color(p.weak));
                    });
                });
        });
        if unlock && !self.lock_pw.is_empty() {
            match Vault::open(&self.lock_pw) {
                Ok(v) => {
                    self.vault = Some(v);
                    self.load_vault_passwords();
                    self.lock_screen = false;
                    self.lock_error.clear();
                    self.log(t("pw.log.unlocked").into());
                }
                Err(e) => self.lock_error = e,
            }
            self.lock_pw.clear();
        }
        if skip {
            self.lock_screen = false;
            self.vault_declined = true;
            self.lock_pw.clear();
        }
    }

    pub fn password_windows(&mut self, ctx: &egui::Context) {
        self.pw_actions(ctx);
        self.vault_dialog_ui(ctx);
        self.save_prompt_ui(ctx);
        self.manager_ui(ctx);
        self.credential_editor(ctx);
    }

    fn vault_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.vault_dialog.take() else { return };
        if self.dialog_without_master(&mut d) {
            return;
        }
        let mut done = false;
        let mut cancel = false;
        let title = match d.mode {
            VaultMode::Unlock => t("pw.dialog.unlock_title"),
            VaultMode::Create => t("pw.dialog.create_title"),
            VaultMode::Change => t("pw.dialog.change_title"),
        };
        if crate::theme::escape(ctx) {
            cancel = true;
        }
        crate::theme::modal(egui::Id::new("vault_dialog")).show(ctx, |ui| {
            use crate::theme::Btn;
            let p = crate::theme::pal();
            ui.set_width(420.0);
            // a password field as in the other question windows: full width, a little taller
            fn field<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
                egui::TextEdit::singleline(text).password(true).hint_text(hint.to_string()).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8))
            }
            let enter;
            let cta = match d.mode {
                VaultMode::Unlock => {
                    crate::theme::ask_header(ui, "🔑", p.accent, title, t("pw.dialog.unlock_text"));
                    if let Some(s) = &d.open_after {
                        crate::theme::ask_box(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(tf("pw.dialog.needed_for", &[("name", &s.display_name())])).color(p.weak)).wrap());
                        });
                        ui.add_space(10.0);
                    }
                    let r = ui.add(field(&mut d.pw1, t("pw.master_password_hint")));
                    r.request_focus();
                    // the field takes the focus back every frame, so lost_focus() never fires: read Enter directly,
                    // as the other question windows do
                    enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && !d.pw1.is_empty();
                    t("pw.lock.unlock")
                }
                VaultMode::Create | VaultMode::Change => {
                    crate::theme::ask_header(ui, "🔑", p.accent, title, "");
                    ui.add(egui::Label::new(RichText::new(t("pw.dialog.create_text")).color(p.weak)).wrap());
                    ui.add_space(10.0);
                    crate::theme::ask_box(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(t("pw.dialog.important")).color(p.warn)).wrap());
                    });
                    ui.add_space(12.0);
                    ui.label(RichText::new(t("pw.dialog.pw1")).small().color(p.weak));
                    let r1 = ui.add(field(&mut d.pw1, ""));
                    if ui.memory(|m| m.focused().is_none()) && d.pw1.is_empty() && d.pw2.is_empty() {
                        r1.request_focus();
                    }
                    ui.add_space(6.0);
                    let st = vault::strength(&d.pw1);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("pw.strength.label")).small().color(p.weak));
                        let (txt, col) = match st {
                            0 => ("", Color32::GRAY),
                            1 => (t("pw.strength.weak"), Color32::from_rgb(210, 50, 40)),
                            2 => (t("pw.strength.fair"), Color32::from_rgb(230, 150, 20)),
                            3 => (t("pw.strength.good"), Color32::from_rgb(120, 180, 40)),
                            _ => (t("pw.strength.strong"), Color32::from_rgb(40, 170, 80)),
                        };
                        ui.add(egui::ProgressBar::new(st as f32 / 4.0).desired_width(140.0).desired_height(6.0).fill(col));
                        ui.label(RichText::new(txt).small().color(col));
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new(t("pw.dialog.pw2")).small().color(p.weak));
                    let r2 = ui.add(field(&mut d.pw2, ""));
                    enter = r2.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if d.mode == VaultMode::Change { t("pw.dialog.change_title") } else { t("pw.manager.set_master") }
                }
            };
            if !d.error.is_empty() {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(format!("⚠ {}", d.error)).color(p.danger)).wrap());
            }
            match crate::theme::ask_buttons(ui, &[(t("common.cancel"), Btn::Plain), (cta, Btn::Primary)]) {
                Some(0) => cancel = true,
                Some(_) => done = true,
                None => done = enter,
            }
        });
        if cancel {
            if d.mode == VaultMode::Unlock {
                self.vault_declined = true;
            }
            if let Some(s) = d.open_after.take() {
                self.actions.push(Action::Open(s));
            }
            return;
        }
        if done {
            match d.mode {
                VaultMode::Unlock => match Vault::open(&d.pw1) {
                    Ok(v) => {
                        self.vault = Some(v);
                        self.vault_declined = false;
                        self.load_vault_passwords();
                        self.log(t("pw.log.unlocked").into());
                        if let Some(e) = d.save_after.take() {
                            self.store_entry(e);
                        }
                        if let Some(s) = d.open_after.take() {
                            self.actions.push(Action::Open(s));
                        }
                        return;
                    }
                    Err(e) => {
                        d.error = e;
                        d.pw1.clear();
                    }
                },
                VaultMode::Create | VaultMode::Change => {
                    if d.pw1.chars().count() < 6 {
                        d.error = t("pw.error.too_short").into();
                    } else if d.pw1 != d.pw2 {
                        d.error = t("pw.error.mismatch").into();
                    } else if d.mode == VaultMode::Change {
                        if let Some(v) = self.vault.as_mut() {
                            match v.change_master(&d.pw1) {
                                Ok(()) => {
                                    if let Some(p) = d.prompt_after.take() {
                                        self.store.settings.master_prompt = p;
                                        self.dirty = true;
                                    }
                                    self.log(t("pw.log.master_changed").into());
                                    return;
                                }
                                Err(e) => d.error = tf("pw.error.vault_save_failed", &[("err", &e)]),
                            }
                        }
                    } else {
                        match Vault::create(&d.pw1) {
                            Ok(mut v) => {
                                if let Some(e) = d.save_after.take() {
                                    v.put(e);
                                }
                                match v.save() {
                                    Ok(()) => {
                                        self.vault = Some(v);
                                        self.load_vault_passwords();
                                        self.log(t("pw.log.created").into());
                                        return;
                                    }
                                    Err(e) => d.error = tf("pw.error.vault_save_failed", &[("err", &e)]),
                                }
                            }
                            Err(e) => d.error = e,
                        }
                    }
                }
            }
        }
        self.vault_dialog = Some(d);
    }

    fn save_prompt_ui(&mut self, ctx: &egui::Context) {
        if self.vault_dialog.is_some() {
            return;
        }
        let Some((e, mut dont_ask)) = self.save_prompt.take() else { return };
        let mut answer: Option<bool> = None;
        egui::Window::new(t("pw.save.title")).id(egui::Id::new("Save password")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(RichText::new(t("pw.save.question")).strong());
            ui.label(format!("{} {}@{}", e.protocol, if e.user.is_empty() { t("pw.save.default_user") } else { &e.user }, e.server));
            ui.small(t("pw.save.info"));
            ui.checkbox(&mut dont_ask, t("pw.save.dont_ask")); // i18n-ok: key, not a literal
            ui.horizontal(|ui| {
                if ui.button(t("common.yes")).clicked() {
                    answer = Some(true);
                }
                if ui.button(t("common.no")).clicked() {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(yes) => {
                if dont_ask {
                    self.store.settings.save_passwords = if yes { "Always".into() } else { "Never".into() };
                    self.dirty = true;
                }
                if yes {
                    self.store_entry(e);
                }
            }
            None => self.save_prompt = Some((e, dont_ask)),
        }
    }

    fn manager_ui(&mut self, ctx: &egui::Context) {
        if !self.win.passwords {
            return;
        }
        let mut open = true;
        let mut changed_vault = false;
        egui::Window::new(t("pw.manager.title")).id(egui::Id::new("Passwords settings")).collapsible(false).open(&mut open).default_width(620.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(t("pw.manager.save_sessions"));
                let p = &mut self.store.settings.save_passwords;
                for (o, label) in [("Always", t("pw.manager.always")), ("Never", t("pw.manager.never")), ("Ask", t("pw.manager.ask"))] {
                    if ui.radio(p == o, label).clicked() {
                        *p = o.to_string();
                        self.dirty = true;
                    }
                }
            });
            let off = self.master_off();
            let locked = self.vault.is_none() && vault::exists();
            let mut pick: Option<&str> = None;
            ui.horizontal_wrapped(|ui| {
                ui.label(t("pw.manager.prompt"));
                let p = &self.store.settings.master_prompt;
                if ui.radio(!off && p != "needed", t("pw.manager.prompt_startup")).clicked() { // i18n-ok: stored setting value
                    pick = Some("startup"); // i18n-ok: stored setting value
                }
                if ui.radio(!off && p == "needed", t("pw.manager.prompt_needed")).clicked() { // i18n-ok: stored setting value
                    pick = Some("needed"); // i18n-ok: stored setting value
                }
                // giving up the master password re-seals the vault: it must be open for that
                let never = ui.add_enabled(!locked, egui::RadioButton::new(off, t("pw.manager.prompt_never"))).on_hover_text(t("pw.manager.prompt_never_tip")).on_disabled_hover_text(t("pw.nomaster.unlock_first"));
                if never.clicked() && !off {
                    pick = Some("never"); // i18n-ok: stored setting value
                }
            });
            if off {
                ui.label(RichText::new(format!("⚠ {}", t("pw.nomaster.note"))).small().color(crate::theme::pal().warn));
            }
            match pick {
                Some("never") => self.pw_action = Some(PwAction::ConfirmNoMaster), // i18n-ok: stored setting value
                // back to a master password: it is set first, the setting follows when that worked
                Some(p) if self.vault.as_ref().is_some_and(|v| v.without_master()) => {
                    let mut d = VaultDialog::create(None);
                    d.mode = VaultMode::Change;
                    d.prompt_after = Some(p.to_string());
                    self.vault_dialog = Some(d);
                }
                Some(p) => {
                    self.store.settings.master_prompt = p.to_string();
                    self.dirty = true;
                }
                None => {}
            }
            ui.separator();
            if self.vault.is_none() {
                if vault::exists() {
                    ui.label(t("pw.manager.locked"));
                    if ui.button(t("pw.manager.unlock")).clicked() {
                        self.vault_dialog = Some(VaultDialog::unlock(None));
                    }
                } else {
                    ui.label(t("pw.manager.no_vault"));
                    ui.horizontal(|ui| {
                        if crate::theme::primary(ui, t("pw.manager.set_master")).clicked() {
                            self.vault_dialog = Some(VaultDialog::create(None));
                        }
                        if ui.button(t("pw.manager.import")).clicked() {
                            self.pw_action = Some(PwAction::Import);
                        }
                    });
                }
                return;
            }
            ui.horizontal(|ui| {
                if ui.selectable_label(self.pw_tab == 0, t("pw.manager.tab_passwords")).clicked() { // i18n-ok: key, not a literal
                    self.pw_tab = 0;
                    self.pw_selected = None;
                }
                if ui.selectable_label(self.pw_tab == 1, t("pw.manager.tab_credentials")).clicked() { // i18n-ok: key, not a literal
                    self.pw_tab = 1;
                    self.pw_selected = None;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // without a master password there is nothing to lock: it would open again by itself
                    if !off && ui.button(t("pw.manager.lock")).on_hover_text(t("pw.manager.lock_tip")).clicked() {
                        self.vault = None;
                        self.passwords.clear();
                    }
                    if ui.button(t("pw.manager.master_settings")).clicked() {
                        let mut d = VaultDialog::create(None);
                        d.mode = VaultMode::Change;
                        self.vault_dialog = Some(d);
                    }
                    ui.toggle_value(&mut self.pw_show, t("pw.manager.show"));
                });
            });
            let Some(v) = self.vault.as_mut() else { return };
            let show = self.pw_show;
            let hide = |p: &str| if show { p.to_string() } else { "•".repeat(p.chars().count().clamp(4, 12)) };
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_height(220.0);
                egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                    egui::Grid::new("pwgrid").striped(true).num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                        if self.pw_tab == 0 {
                            for h in [t("pw.col.protocol"), t("pw.col.user"), t("pw.col.server"), t("pw.col.password")] {
                                ui.strong(h);
                            }
                            ui.end_row();
                            for (i, e) in v.data.passwords.iter().enumerate() {
                                let r = ui.selectable_label(self.pw_selected == Some(i), &e.protocol);
                                if r.clicked() {
                                    self.pw_selected = Some(i);
                                }
                                r.context_menu(|ui| {
                                    if ui.button(t("pw.copy.user")).clicked() {
                                        ctx.copy_text(e.user.clone());
                                        ui.close();
                                    }
                                    if ui.button(t("pw.copy.server")).clicked() {
                                        ctx.copy_text(e.server.clone());
                                        ui.close();
                                    }
                                    if ui.button(t("pw.copy.password")).clicked() {
                                        ctx.copy_text(e.password.clone());
                                        ui.close();
                                    }
                                });
                                ui.label(&e.user);
                                ui.label(if e.port == 0 || e.port == 22 { e.server.clone() } else { format!("{}:{}", e.server, e.port) });
                                ui.monospace(hide(&e.password));
                                ui.end_row();
                            }
                        } else {
                            for h in [t("pw.col.name"), t("pw.col.user"), t("pw.col.password")] {
                                ui.strong(h);
                            }
                            ui.end_row();
                            for (i, c) in v.data.credentials.iter().enumerate() {
                                let r = ui.selectable_label(self.pw_selected == Some(i), &c.name);
                                if r.clicked() {
                                    self.pw_selected = Some(i);
                                }
                                if r.double_clicked() {
                                    self.cred_edit = Some((Some(i), c.clone()));
                                }
                                r.context_menu(|ui| {
                                    if ui.button(t("pw.copy.user")).clicked() {
                                        ctx.copy_text(c.user.clone());
                                        ui.close();
                                    }
                                    if ui.button(t("pw.copy.password")).clicked() {
                                        ctx.copy_text(c.password.clone());
                                        ui.close();
                                    }
                                });
                                ui.label(&c.user);
                                ui.monospace(hide(&c.password));
                                ui.end_row();
                            }
                        }
                    });
                });
            });
            ui.horizontal(|ui| {
                if self.pw_tab == 1 {
                    if ui.button(t("pw.manager.new")).clicked() {
                        self.cred_edit = Some((None, Credential::default()));
                    }
                    if ui.add_enabled(self.pw_selected.is_some(), egui::Button::new(t("pw.manager.edit"))).clicked() {
                        if let Some(c) = self.pw_selected.and_then(|i| v.data.credentials.get(i)) {
                            self.cred_edit = Some((self.pw_selected, c.clone()));
                        }
                    }
                }
                if ui.add_enabled(self.pw_selected.is_some(), egui::Button::new(t("pw.manager.delete_selected"))).clicked() {
                    if let Some(i) = self.pw_selected.take() {
                        if self.pw_tab == 0 {
                            if i < v.data.passwords.len() {
                                let e = v.data.passwords.remove(i);
                                self.passwords.remove(&entry_key(&e));
                            }
                        } else if i < v.data.credentials.len() {
                            v.data.credentials.remove(i);
                        }
                        changed_vault = true;
                    }
                }
                if ui.button(t("pw.manager.delete_all")).clicked() {
                    if self.pw_tab == 0 {
                        for e in v.data.passwords.drain(..) {
                            self.passwords.remove(&entry_key(&e));
                        }
                    } else {
                        v.data.credentials.clear();
                    }
                    self.pw_selected = None;
                    changed_vault = true;
                }
            });
            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("pw.manager.export")).strong());
                if ui.button(t("pw.manager.export_vault")).on_hover_text(t("pw.manager.export_vault_tip")).clicked() {
                    self.pw_action = Some(PwAction::ExportVault);
                }
                if ui.button(t("pw.manager.export_csv")).on_hover_text(t("pw.manager.export_csv_tip")).clicked() {
                    self.pw_action = Some(PwAction::ConfirmCsv);
                }
                if ui.button(t("pw.manager.import")).on_hover_text(t("pw.manager.import_tip")).clicked() {
                    self.pw_action = Some(PwAction::Import);
                }
            });
            ui.small(t("pw.manager.footer"));
        });
        if changed_vault {
            if let Some(v) = &self.vault {
                if let Err(e) = v.save() {
                    self.win.error = Some(tf("pw.error.vault_save_failed", &[("err", &e)]));
                }
            }
        }
        self.win.passwords = open;
    }

    fn credential_editor(&mut self, ctx: &egui::Context) {
        let Some((idx, mut c)) = self.cred_edit.take() else { return };
        let mut keep = true;
        let mut save = false;
        egui::Window::new(t("pw.cred.title")).id(egui::Id::new("Credentials")).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("cred").num_columns(2).show(ui, |ui| {
                ui.label(t("pw.cred.name"));
                ui.text_edit_singleline(&mut c.name);
                ui.end_row();
                ui.label(t("pw.cred.user"));
                ui.text_edit_singleline(&mut c.user);
                ui.end_row();
                ui.label(t("pw.cred.password"));
                ui.add(egui::TextEdit::singleline(&mut c.password).password(!self.pw_show));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.button(t("common.ok")).clicked() && !c.name.trim().is_empty() {
                    save = true;
                }
                if ui.button(t("common.cancel")).clicked() {
                    keep = false;
                }
            });
        });
        if save {
            if let Some(v) = self.vault.as_mut() {
                match idx {
                    Some(i) if i < v.data.credentials.len() => v.data.credentials[i] = c.clone(),
                    _ => {
                        v.data.credentials.retain(|x| x.name != c.name);
                        v.data.credentials.push(c.clone());
                    }
                }
                if let Err(e) = v.save() {
                    self.win.error = Some(tf("pw.error.vault_save_failed", &[("err", &e)]));
                }
            }
            keep = false;
        }
        if keep {
            self.cred_edit = Some((idx, c));
        }
    }

    /// Names of the saved credentials (empty while the vault is locked).
    pub fn credential_names(&self) -> Vec<String> {
        self.vault.as_ref().map(|v| v.data.credentials.iter().map(|c| c.name.clone()).collect()).unwrap_or_default()
    }

}

impl App {
    /// Escape closes the small dialog windows (cancel), one per press, the latest kind first.
    pub fn escape_closes_window(&mut self, ctx: &egui::Context) {
        let any = self.win.error.is_some()
            || self.save_prompt.is_some()
            || self.win.rename_tab.is_some()
            || self.win.new_folder.is_some()
            || self.win.tab_color.is_some()
            || self.win.folder_color.is_some()
            || self.win.macro_name.is_some()
            || self.cred_edit.is_some()
            || self.tunnel_edit.is_some()
            || self.editor.is_some();
        if !any || !crate::theme::escape(ctx) {
            return;
        }
        if self.win.error.is_some() {
            self.win.error = None;
        } else if self.save_prompt.is_some() {
            self.save_prompt = None;
        } else if self.win.rename_tab.is_some() {
            self.win.rename_tab = None;
        } else if self.win.new_folder.is_some() {
            self.win.new_folder = None;
        } else if self.win.tab_color.is_some() {
            self.win.tab_color = None;
        } else if self.win.folder_color.is_some() {
            self.win.folder_color = None;
        } else if self.win.macro_name.is_some() {
            self.win.macro_name = None;
        } else if self.cred_edit.is_some() {
            self.cred_edit = None;
        } else if self.tunnel_edit.is_some() {
            self.tunnel_edit = None;
        } else if self.editor.is_some() {
            self.editor = None;
        }
    }
}

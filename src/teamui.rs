//! Team connections in the app: the settings area, and the sync that keeps the team file
//! written (the sharing computer) and taken over (the others). Reading and writing the file
//! happens on threads of their own: the place may be a network drive that answers slowly.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};

use crate::app::App;
use crate::i18n::{t, tf};
use crate::settingsui::group;
use crate::team::{self, Contents, OpenError, Share, Subscription, TeamState};
use crate::theme;
use crate::vault::{Credential, Vault};

/// How often the sharing computer looks whether something changed, and the others read the file.
const WRITE_EVERY: Duration = Duration::from_secs(15);
const READ_EVERY: Duration = Duration::from_secs(300);
/// The ending of a team file.
const ENDING: &str = "octeam";

/// What the person asked for in the settings; carried out by `team_step`.
pub enum Req {
    Share { name: String, path: String, password: String, all: bool, folders: Vec<String> },
    StopShare,
    Add { path: String, password: String },
    Remove(String),
    NewPassword { id: String, password: String },
    SyncNow,
}

#[derive(Default)]
pub struct TeamUi {
    /// The tab shown: false = share, true = take over.
    take_tab: bool,
    // the form "share connections"
    loaded: bool,
    name: String,
    path: String,
    pw1: String,
    pw2: String,
    all: bool,
    folders: Vec<String>,
    share_error: String,
    // the form "take over"
    add_path: String,
    add_pw: String,
    add_error: String,
    /// A new team password typed for a subscription whose stored one no longer fits.
    new_pw: HashMap<String, String>,
    reqs: Vec<Req>,
    next_write: Option<Instant>,
    next_read: Option<Instant>,
    had_vault: bool,
    /// The fingerprint being written, and the result of the write.
    writing: Option<Receiver<Result<String, String>>>,
    /// The texts of the subscribed files being read: (team id, text or error).
    reading: Option<Receiver<Vec<(String, Result<String, String>)>>>,
    /// The file text last looked at per team (its fingerprint): the same text is not opened again.
    seen: HashMap<String, String>,
}

fn text_mark(text: &str) -> String {
    use sha2::Digest;
    crate::vault::hex(&sha2::Sha256::digest(text.as_bytes())[..16])
}

fn put_credential(v: &mut Vault, id: &str, team_name: &str, password: &str) {
    let name = team::credential_name(id);
    v.data.credentials.retain(|c| c.name != name);
    v.data.credentials.push(Credential { name, user: team_name.to_string(), password: password.to_string() });
}

fn team_password(v: &Vault, id: &str) -> Option<String> {
    v.credential(&team::credential_name(id)).map(|c| c.password.clone())
}

/// The file a typed place means: a folder gets a file named after the team in it.
fn team_file(path: &str, name: &str) -> String {
    let p = std::path::Path::new(path.trim());
    if p.is_dir() { p.join(format!("{}.{ENDING}", team::top_folder(name))).display().to_string() } else { path.trim().to_string() }
}

fn open_error(e: &OpenError) -> String {
    match e {
        OpenError::Damaged => t("team.err.damaged").into(),
        OpenError::WrongPassword => t("team.err.password").into(),
        OpenError::OtherTeam => t("team.err.other_team").into(),
    }
}

impl App {
    /// Called every frame: carries out what the settings asked for and keeps the team files in sync.
    pub fn team_step(&mut self) {
        let reqs = std::mem::take(&mut self.team_ui.reqs);
        if !reqs.is_empty() && self.vault.is_none() {
            // everything here needs the vault: the team password lives there, the passwords go there
            self.team_ui.share_error = t("team.err.vault").into();
            self.team_ui.add_error = t("team.err.vault").into();
            if self.vault_dialog.is_none() {
                self.vault_dialog = Some(if crate::vault::exists() { crate::pwui::VaultDialog::unlock(None) } else { crate::pwui::VaultDialog::create(None) });
            }
        } else {
            for r in reqs {
                self.team_request(r);
            }
        }
        if self.vault.is_none() || self.screenshot.is_some() {
            self.team_ui.had_vault = false;
            return;
        }
        if !self.team_ui.had_vault {
            // the vault was just opened: write and read right away
            self.team_ui.had_vault = true;
            self.team_ui.next_write = None;
            self.team_ui.next_read = None;
            if let Some(s) = self.store.team.share.as_mut() {
                s.written.clear();
            }
        }
        self.team_write();
        self.team_read();
    }

    fn team_request(&mut self, r: Req) {
        let Some(v) = self.vault.as_mut() else { return };
        match r {
            Req::Share { name, path, password, all, folders } => {
                let old = self.store.team.share.clone();
                let id = old.as_ref().map(|s| s.id.clone()).unwrap_or_else(team::new_id);
                if !password.is_empty() || old.is_none() {
                    put_credential(v, &id, &name, &password);
                    if let Err(e) = v.save() {
                        self.team_ui.share_error = tf("pw.error.vault_save_failed", &[("err", &e)]);
                        return;
                    }
                }
                let path = team_file(&path, &name);
                self.team_ui.path = path.clone();
                self.store.team.share = Some(Share { name, id, path, all, folders, written: String::new() });
                self.team_ui.share_error.clear();
                self.team_ui.next_write = None;
                self.team_ui.pw1.clear();
                self.team_ui.pw2.clear();
                self.dirty = true;
            }
            Req::StopShare => {
                if let Some(s) = self.store.team.share.take() {
                    let name = team::credential_name(&s.id);
                    v.data.credentials.retain(|c| c.name != name);
                    let _ = v.save();
                    self.log(tf("team.log.stopped", &[("path", &s.path)]));
                }
                self.team_ui.share_error.clear();
                self.dirty = true;
            }
            Req::Add { path, password } => {
                let path = path.trim().to_string();
                let text = match std::fs::read_to_string(&path) {
                    Ok(x) => x,
                    Err(e) => {
                        self.team_ui.add_error = tf("team.err.read", &[("error", &e)]);
                        return;
                    }
                };
                let (name, c) = match team::open(&text, &password, None) {
                    Ok(x) => x,
                    Err(e) => {
                        self.team_ui.add_error = open_error(&e);
                        return;
                    }
                };
                if self.store.team.share.as_ref().is_some_and(|s| s.id == c.team) {
                    self.team_ui.add_error = t("team.err.own").into();
                    return;
                }
                if self.store.team.subs.iter().any(|s| s.id == c.team) {
                    self.team_ui.add_error = t("team.err.twice").into();
                    return;
                }
                put_credential(v, &c.team, &name, &password);
                self.store.team.subs.push(Subscription { id: c.team.clone(), name, path, ..Subscription::default() });
                self.team_ui.seen.insert(c.team.clone(), text_mark(&text));
                self.team_ui.add_error.clear();
                self.team_ui.add_path.clear();
                self.team_ui.add_pw.clear();
                self.team_take(&c);
            }
            Req::Remove(id) => {
                // nothing of the team stays: taking over "nothing" removes its sessions, folders and passwords
                self.team_take(&Contents { team: id.clone(), ..Contents::default() });
                if let Some(v) = self.vault.as_mut() {
                    let name = team::credential_name(&id);
                    v.data.credentials.retain(|c| c.name != name);
                    let _ = v.save();
                }
                self.store.team.subs.retain(|s| s.id != id);
                self.team_ui.seen.remove(&id);
                self.dirty = true;
            }
            Req::NewPassword { id, password } => {
                let name = self.store.team.subs.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
                put_credential(v, &id, &name, &password);
                let _ = v.save();
                if let Some(s) = self.store.team.subs.iter_mut().find(|s| s.id == id) {
                    s.wrong_password = false;
                    s.error.clear();
                }
                self.team_ui.seen.remove(&id);
                self.team_ui.next_read = None;
            }
            Req::SyncNow => {
                self.team_ui.seen.clear();
                self.team_ui.next_read = None;
                self.team_ui.next_write = None;
                if let Some(s) = self.store.team.share.as_mut() {
                    s.written.clear();
                }
            }
        }
    }

    /// Takes the contents of a team's file over and stores the result.
    fn team_take(&mut self, c: &Contents) {
        let Some(v) = self.vault.as_mut() else { return };
        let Some(sub) = self.store.team.subs.iter().position(|s| s.id == c.team) else { return };
        let mut s = self.store.team.subs[sub].clone();
        let gone = team::apply(&mut self.store, v, &mut s, c);
        s.last_sync = chrono::Utc::now().timestamp();
        s.error.clear();
        s.wrong_password = false;
        let saved = v.save();
        self.log(tf("team.log.synced", &[("name", &s.name), ("n", &c.sessions.len())]));
        self.store.team.subs[sub] = s;
        if let Err(e) = saved {
            self.win.error = Some(tf("pw.error.vault_save_failed", &[("err", &e)]));
        }
        // the access keys of agents name sessions: the ones that are gone are no longer granted
        for old in gone {
            self.agents_follow(&old, None);
        }
        self.load_vault_passwords();
        self.marks.clear();
        self.dirty = true;
    }

    /// The sharing computer: writes the team file when what it shares has changed.
    fn team_write(&mut self) {
        if let Some(rx) = &self.team_ui.writing {
            match rx.try_recv() {
                Ok(Ok(mark)) => {
                    if let Some(s) = self.store.team.share.as_mut() {
                        s.written = mark;
                    }
                    self.team_ui.share_error.clear();
                    self.team_ui.writing = None;
                    self.dirty = true;
                }
                Ok(Err(e)) => {
                    self.team_ui.share_error = tf("team.err.write", &[("error", &e)]);
                    self.team_ui.writing = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.team_ui.writing = None,
            }
        }
        let now = Instant::now();
        if self.team_ui.next_write.is_some_and(|at| now < at) {
            return;
        }
        self.team_ui.next_write = Some(now + WRITE_EVERY);
        let (Some(share), Some(v)) = (self.store.team.share.as_ref(), self.vault.as_ref()) else { return };
        let Some(password) = team_password(v, &share.id) else {
            self.team_ui.share_error = t("team.err.no_password").into();
            return;
        };
        let c = team::collect(&self.store, v, share);
        let mark = team::fingerprint(&c);
        if mark == share.written {
            return;
        }
        let text = match team::seal(&c, &share.name, &password) {
            Ok(x) => x,
            Err(e) => {
                self.team_ui.share_error = tf("team.err.write", &[("error", &e)]);
                return;
            }
        };
        let path = std::path::PathBuf::from(&share.path);
        let (tx, rx) = channel();
        self.team_ui.writing = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::store::write_whole(&path, &text, false).map(|_| mark));
        });
    }

    /// The other computers: read the team files and take over what changed.
    fn team_read(&mut self) {
        if let Some(rx) = &self.team_ui.reading {
            match rx.try_recv() {
                Ok(read) => {
                    self.team_ui.reading = None;
                    for (id, text) in read {
                        self.team_read_one(&id, text);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.team_ui.reading = None,
            }
        }
        let now = Instant::now();
        if self.store.team.subs.is_empty() || self.team_ui.next_read.is_some_and(|at| now < at) {
            return;
        }
        self.team_ui.next_read = Some(now + READ_EVERY);
        let files: Vec<(String, String)> = self.store.team.subs.iter().map(|s| (s.id.clone(), s.path.clone())).collect();
        let (tx, rx) = channel();
        self.team_ui.reading = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(files.into_iter().map(|(id, path)| (id, std::fs::read_to_string(&path).map_err(|e| e.to_string()))).collect());
        });
    }

    fn team_read_one(&mut self, id: &str, text: Result<String, String>) {
        let Some(at) = self.store.team.subs.iter().position(|s| s.id == id) else { return };
        let text = match text {
            Ok(x) => x,
            Err(e) => {
                // not reachable: what was taken over last stays
                self.store.team.subs[at].error = tf("team.err.read", &[("error", &e)]);
                return;
            }
        };
        let mark = text_mark(&text);
        if self.team_ui.seen.get(id) == Some(&mark) {
            self.store.team.subs[at].error.clear();
            return;
        }
        let Some(password) = self.vault.as_ref().and_then(|v| team_password(v, id)) else {
            self.store.team.subs[at].wrong_password = true;
            self.store.team.subs[at].error = t("team.err.password").into();
            return;
        };
        match team::open(&text, &password, Some(id)) {
            Ok((name, c)) => {
                self.team_ui.seen.insert(id.to_string(), mark);
                let sub = &mut self.store.team.subs[at];
                let renamed = sub.name != name;
                sub.name = name;
                sub.error.clear();
                sub.wrong_password = false;
                if renamed || sub.stamp != team::fingerprint(&c) {
                    self.team_take(&c);
                } else {
                    sub.last_sync = chrono::Utc::now().timestamp();
                }
            }
            Err(e) => {
                let sub = &mut self.store.team.subs[at];
                sub.wrong_password = e == OpenError::WrongPassword;
                sub.error = open_error(&e);
            }
        }
    }
}

fn field(ui: &mut egui::Ui, value: &mut String, hint: &str, password: bool, width: f32) {
    ui.add(egui::TextEdit::singleline(value).password(password).hint_text(hint).margin(egui::Margin::symmetric(8, 4)).desired_width(width));
}

/// The folders of the session tree a person can choose to share: every folder path that is the
/// person's own, parents included.
pub fn own_folders(sessions: &[crate::session::Session], folders: &[String], team: &TeamState) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    let paths = sessions.iter().filter(|s| s.team.is_empty()).map(|s| s.folder.as_str()).chain(folders.iter().map(|f| f.as_str()));
    for f in paths {
        let mut path = String::new();
        for part in f.split('/').filter(|p| !p.is_empty()) {
            path = if path.is_empty() { part.to_string() } else { format!("{path}/{part}") };
            if !team.owns_folder(&path) && !all.contains(&path) {
                all.push(path.clone());
            }
        }
    }
    all.sort();
    all
}

/// The settings area "Team". Returns how many of its groups the search found.
pub fn settings(ui: &mut egui::Ui, q: &str, tu: &mut TeamUi, team: &TeamState, choices: &[String], vault_open: bool) -> usize {
    let p = theme::pal();
    if !tu.loaded {
        tu.loaded = true;
        if let Some(s) = &team.share {
            (tu.name, tu.path, tu.all, tu.folders) = (s.name.clone(), s.path.clone(), s.all, s.folders.clone());
        } else {
            tu.all = false;
        }
    }
    let sharing = team.share.is_some();
    let mut found = 0;
    // two tabs; a search looks through both
    let searching = !q.trim().is_empty();
    if !searching {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            for (take, label) in [(false, t("team.share.title")), (true, t("team.subs.title"))] {
                let on = tu.take_tab == take;
                let text = RichText::new(label).size(14.0).color(if on { p.text } else { p.weak });
                let r = ui.add(egui::Button::new(if on { text.strong() } else { text }).frame(false).min_size(egui::vec2(0.0, 28.0)));
                if on {
                    ui.painter().hline(r.rect.x_range(), r.rect.bottom(), egui::Stroke::new(2.0, p.accent));
                }
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    tu.take_tab = take;
                }
                ui.add_space(14.0);
            }
        });
    }
    if searching || !tu.take_tab {
    found += group(ui, q, t("team.share.title"), |r| {
        r.block(t("team.share.warning"), |ui| {
            ui.add(egui::Label::new(RichText::new(format!("⚠ {}", t("team.share.warning"))).color(p.warn)).wrap());
        });
        r.row(t("team.name"), t("team.name_hint"), |ui| field(ui, &mut tu.name, "", false, 230.0));
        r.row(t("team.path"), t("team.path_hint"), |ui| {
            if ui.button("📁").on_hover_text(t("team.path_choose")).clicked() {
                let name = format!("{}.{ENDING}", team::top_folder(&tu.name));
                if let Some(f) = rfd::FileDialog::new().add_filter(t("team.file_filter"), &[ENDING]).set_file_name(name).save_file() {
                    tu.path = f.display().to_string();
                }
            }
            field(ui, &mut tu.path, "", false, 200.0);
        });
        r.row(t("team.scope"), "", |ui| {
            ui.radio_value(&mut tu.all, false, t("team.scope_folders"));
            ui.radio_value(&mut tu.all, true, t("team.scope_all"));
        });
        if !tu.all {
            r.block(t("team.scope_folders"), |ui| {
                if choices.is_empty() {
                    ui.label(RichText::new(t("team.no_folders")).color(p.weak));
                }
                for f in choices {
                    let depth = f.matches('/').count();
                    // a folder under a chosen one is shared with it
                    let by_parent = tu.folders.iter().any(|c| f.strip_prefix(c.as_str()).is_some_and(|rest| rest.starts_with('/')));
                    let mut on = by_parent || tu.folders.contains(f);
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 18.0);
                        let name = f.rsplit('/').next().unwrap_or(f);
                        if ui.add_enabled(!by_parent, egui::Checkbox::new(&mut on, format!("📁 {name}"))).changed() {
                            if on {
                                tu.folders.push(f.clone());
                            } else {
                                tu.folders.retain(|c| c != f);
                            }
                        }
                    });
                }
            });
        }
        let pw_hint = if sharing { t("team.pw_keep") } else { "" };
        r.row(t("team.password"), t("team.password_hint"), |ui| field(ui, &mut tu.pw1, pw_hint, true, 230.0));
        r.row(t("team.password2"), "", |ui| field(ui, &mut tu.pw2, pw_hint, true, 230.0));
        r.block(t("team.share.title"), |ui| {
            ui.horizontal(|ui| {
                let label = if sharing { t("team.share.save") } else { t("team.share.start") };
                if theme::primary(ui, label).clicked() {
                    let needs_pw = !sharing || !tu.pw1.is_empty() || !tu.pw2.is_empty();
                    tu.share_error = if tu.name.trim().is_empty() {
                        t("team.err.name").into()
                    } else if tu.path.trim().is_empty() {
                        t("team.err.path").into()
                    } else if !tu.all && tu.folders.is_empty() {
                        t("team.err.folders").into()
                    } else if needs_pw && tu.pw1.chars().count() < 8 {
                        t("team.err.short").into()
                    } else if needs_pw && tu.pw1 != tu.pw2 {
                        t("pw.error.mismatch").into()
                    } else {
                        tu.reqs.push(Req::Share { name: tu.name.trim().to_string(), path: tu.path.clone(), password: tu.pw1.clone(), all: tu.all, folders: tu.folders.clone() });
                        String::new()
                    };
                }
                if sharing && ui.button(t("team.share.stop")).on_hover_text(t("team.share.stop_tip")).clicked() {
                    tu.reqs.push(Req::StopShare);
                }
            });
            if !tu.share_error.is_empty() {
                ui.label(RichText::new(format!("⚠ {}", tu.share_error)).color(p.danger));
            } else if let Some(s) = &team.share {
                let state = if s.written.is_empty() { t("team.share.pending") } else { t("team.share.active") };
                ui.label(RichText::new(format!("{state}  {}", s.path)).small().color(p.weak));
            }
            if !vault_open {
                ui.label(RichText::new(t("team.err.vault")).small().color(p.weak));
            }
        });
    }) as usize;
    }

    if searching || tu.take_tab {
    found += group(ui, q, t("team.subs.title"), |r| {
        r.block(t("team.subs.title"), |ui| {
            ui.add(egui::Label::new(RichText::new(t("team.subs.note")).color(p.weak)).wrap());
            for s in &team.subs {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("👥 {}", s.name)).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(t("team.subs.remove")).on_hover_text(t("team.subs.remove_tip")).clicked() {
                            tu.reqs.push(Req::Remove(s.id.clone()));
                        }
                    });
                });
                ui.label(RichText::new(&s.path).small().color(p.weak));
                if s.last_sync > 0 {
                    let when = chrono::DateTime::from_timestamp(s.last_sync, 0).map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
                    ui.label(RichText::new(tf("team.subs.last", &[("when", &when)])).small().color(p.weak));
                }
                if !s.error.is_empty() {
                    ui.label(RichText::new(format!("⚠ {}", s.error)).small().color(p.danger));
                }
                if s.wrong_password {
                    ui.horizontal(|ui| {
                        let pw = tu.new_pw.entry(s.id.clone()).or_default();
                        field(ui, pw, t("team.password"), true, 200.0);
                        if ui.button(t("team.subs.new_password")).clicked() && !pw.is_empty() {
                            let password = std::mem::take(pw);
                            tu.reqs.push(Req::NewPassword { id: s.id.clone(), password });
                        }
                    });
                }
            }
        });
        r.row(t("team.file"), t("team.file_hint"), |ui| {
            if ui.button("📁").on_hover_text(t("team.path_choose")).clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter(t("team.file_filter"), &[ENDING]).pick_file() {
                    tu.add_path = f.display().to_string();
                }
            }
            field(ui, &mut tu.add_path, "", false, 200.0);
        });
        r.row(t("team.password"), "", |ui| field(ui, &mut tu.add_pw, "", true, 230.0));
        r.block(t("team.subs.add"), |ui| {
            ui.horizontal(|ui| {
                if theme::primary(ui, t("team.subs.add")).clicked() {
                    if tu.add_path.trim().is_empty() || tu.add_pw.is_empty() {
                        tu.add_error = t("team.err.add_empty").into();
                    } else {
                        tu.reqs.push(Req::Add { path: tu.add_path.clone(), password: tu.add_pw.clone() });
                    }
                }
                if (!team.subs.is_empty() || team.share.is_some()) && ui.button(t("team.sync_now")).clicked() {
                    tu.reqs.push(Req::SyncNow);
                }
            });
            if !tu.add_error.is_empty() {
                ui.label(RichText::new(format!("⚠ {}", tu.add_error)).color(p.danger));
            }
        });
    }) as usize;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;

    #[test]
    fn the_folders_to_choose_from_are_the_own_ones_with_their_parents() {
        let own = Session { folder: "Kunden/Wien".into(), ..Session::default() };
        let taken = Session { folder: "Büro/Server".into(), team: "t1".into(), ..Session::default() };
        let team = TeamState { subs: vec![Subscription { id: "t1".into(), name: "Büro".into(), ..Subscription::default() }], ..TeamState::default() };
        let got = own_folders(&[own, taken], &["Leer".to_string(), "Büro/Leer".to_string()], &team);
        assert_eq!(got, ["Kunden", "Kunden/Wien", "Leer"]);
    }

    #[test]
    fn a_folder_as_the_place_gets_a_file_named_after_the_team() {
        let dir = std::env::temp_dir();
        let got = team_file(&dir.display().to_string(), "Büro/Wien");
        assert!(got.ends_with("Büro-Wien.octeam"), "{got}");
        assert_eq!(team_file(" X:/team/office.octeam ", "Büro"), "X:/team/office.octeam");
    }
}

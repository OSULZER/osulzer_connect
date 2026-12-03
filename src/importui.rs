//! Taking over servers from OSULZER FTP and FileZilla: the one-time question at start, the
//! menu actions, and the passwords that wait for the password vault.

use crate::app::App;
use crate::i18n::{t, tf};
use crate::import;
use crate::pwui::VaultDialog;
use crate::vault::{self, PwEntry};
use eframe::egui;

/// Where an import comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    OsuFtp,
    FileZilla,
}

/// An imported password and whether its server was a session already (then it only fills a gap).
pub type Pending = (PwEntry, bool);

/// The passwords to put into the vault now: all of them once it is open, none before.
pub fn take_for_vault(pending: &mut Vec<Pending>, vault_open: bool) -> Vec<Pending> {
    if vault_open { std::mem::take(pending) } else { Vec::new() }
}

/// What actually goes into the vault: new servers' passwords, and known servers' passwords only
/// where the vault has none for them (`has` = the vault has an entry).
pub fn to_store(pending: Vec<Pending>, has: impl Fn(&PwEntry) -> bool) -> Vec<PwEntry> {
    pending.into_iter().filter(|(e, known)| !*known || !has(e)).map(|(e, _)| e).collect()
}

/// Puts imported passwords into the open vault and into the passwords this run knows (the vault
/// was read when it was unlocked, before these arrived), so tabs opened now log in with them.
pub fn put_imported(v: &mut vault::Vault, known: &mut std::collections::HashMap<String, String>, store: Vec<PwEntry>) -> usize {
    let n = store.len();
    for e in store {
        known.insert(crate::pwui::entry_key(&e), e.password.clone());
        v.put(e);
    }
    n
}

fn read(src: Source, path: &std::path::Path) -> Result<Vec<(crate::session::Session, Option<String>)>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| tf("import.err.read", &[("error", &e)]))?;
    match src {
        Source::OsuFtp => import::read_osu_ftp(&text),
        Source::FileZilla => import::read_filezilla(&text),
    }
}

impl App {
    /// Takes over the servers of OSULZER FTP or FileZilla (found by itself, or picked by the person).
    pub fn import_from(&mut self, src: Source) {
        let found = match src {
            Source::OsuFtp => import::osu_ftp_store_path(),
            Source::FileZilla => import::filezilla_path(),
        };
        let path = found.or_else(|| {
            let (name, ext) = match src {
                Source::OsuFtp => ("store.json", "json"),
                Source::FileZilla => ("sitemanager.xml", "xml"),
            };
            rfd::FileDialog::new().add_filter(name, &[ext]).pick_file()
        });
        let Some(path) = path else { return };
        let found = match read(src, &path) {
            Ok(f) => f,
            Err(e) => {
                self.win.error = Some(e);
                return;
            }
        };
        let r = import::merge(&self.store.sessions, found);
        let (n, skipped, duplicates) = (r.sessions.len(), r.skipped, r.duplicates);
        let new = r.passwords.into_iter().map(|p| (p, false));
        let known = r.known_passwords.into_iter().map(|p| (p, true));
        for ((s, pw), is_known) in new.chain(known) {
            let mut e = crate::pwui::entry_for(&s);
            e.password = pw;
            self.pending_vault.push((e, is_known));
        }
        self.store.sessions.extend(r.sessions);
        self.dirty = true;
        if src == Source::OsuFtp {
            self.store.settings.osu_ftp_import = "done".into();
        }
        let mut msg = tf("import.done", &[("n", &n), ("skipped", &skipped), ("path", &path.display())]);
        if duplicates > 0 {
            msg.push(' ');
            msg.push_str(&tf("import.duplicates", &[("n", &duplicates)]));
        }
        self.log(msg.clone());
        self.win.error = Some(msg);
        // the passwords go into the vault: open or create it first
        if !self.pending_vault.is_empty() && self.vault.is_none() && self.vault_dialog.is_none() && self.screenshot.is_none() {
            self.vault_dialog = Some(if vault::exists() { VaultDialog::unlock(None) } else { VaultDialog::create(None) });
        }
    }

    /// Imported passwords waiting for the vault: stored (one save) as soon as it is open.
    pub fn flush_pending_vault(&mut self) {
        // the vault window was closed without opening the vault: say so, drop them (a new
        // import brings them again, for the servers the vault has no password for)
        if self.vault.is_none() && self.vault_dialog.is_none() && !self.pending_vault.is_empty() {
            let n = self.pending_vault.len();
            self.pending_vault.clear();
            self.win.error = Some(tf("import.vault_skipped", &[("n", &n)]));
            return;
        }
        let taken = take_for_vault(&mut self.pending_vault, self.vault.is_some());
        if taken.is_empty() {
            return;
        }
        if let Some(v) = self.vault.as_mut() {
            let store = to_store(taken, |e| v.find(&e.protocol, &e.user, &e.server, e.port).is_some());
            if store.is_empty() {
                return;
            }
            let n = put_imported(v, &mut self.passwords, store);
            match v.save() {
                Ok(()) => self.log(tf("import.log.vault", &[("n", &n)])),
                Err(err) => self.win.error = Some(tf("pw.error.vault_save_failed", &[("err", &err)])),
            }
        }
    }

    /// At start: OSULZER FTP's servers were never taken over → ask once (unless "never").
    pub fn check_osu_ftp_once(&mut self) {
        if !self.store.settings.osu_ftp_import.is_empty() || self.screenshot.is_some() {
            return;
        }
        let Some(path) = import::osu_ftp_store_path() else { return };
        if let Ok(found) = read(Source::OsuFtp, &path) {
            let r = import::merge(&self.store.sessions, found);
            if r.sessions.is_empty() {
                self.store.settings.osu_ftp_import = "done".into();
                self.dirty = true;
            } else {
                self.win.import_prompt = Some((r.sessions.len(), r.skipped));
            }
        }
    }

    /// The one-time question: take over OSULZER FTP's servers?
    pub fn import_prompt(&mut self, ctx: &egui::Context) {
        let Some((n, skipped)) = self.win.import_prompt else { return };
        let mut answer: Option<&str> = None;
        crate::theme::modal(egui::Id::new("osu_ftp_import")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(t("import.prompt.title"));
            ui.add_space(4.0);
            ui.label(tf("import.prompt.text", &[("n", &n)]));
            if skipped > 0 {
                ui.label(egui::RichText::new(tf("import.prompt.known", &[("n", &skipped)])).small().weak());
            }
            ui.label(egui::RichText::new(t("import.prompt.vault")).small().weak());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if crate::theme::primary(ui, t("import.prompt.yes")).clicked() {
                    answer = Some("yes");
                }
                if ui.button(t("import.prompt.later")).clicked() {
                    answer = Some("later");
                }
                if ui.button(t("import.prompt.never")).clicked() {
                    answer = Some("never");
                }
            });
        });
        match answer {
            Some("yes") => {
                self.win.import_prompt = None;
                self.import_from(Source::OsuFtp);
            }
            Some("never") => {
                self.win.import_prompt = None;
                self.store.settings.osu_ftp_import = "never".into();
                self.dirty = true;
            }
            Some(_) => self.win.import_prompt = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(user: &str) -> PwEntry {
        PwEntry { user: user.into(), ..Default::default() }
    }

    #[test]
    fn imported_passwords_are_known_to_this_run_at_once() {
        // the vault was unlocked before the import was stored: the tabs opened now must find them
        let mut v = crate::vault::Vault::create("correct horse").unwrap();
        let mut known = std::collections::HashMap::new();
        let e = PwEntry { protocol: "FTP".into(), user: "bob".into(), server: "ftp.example.com".into(), port: 21, password: "geheim".into() };
        let s = crate::session::Session { kind: crate::session::Kind::Ftp, user: "bob".into(), host: "ftp.example.com".into(), port: 21, ..Default::default() };
        assert_eq!(put_imported(&mut v, &mut known, vec![e]), 1);
        assert_eq!(known.get(&crate::app::session_key(&s)).map(String::as_str), Some("geheim"));
        assert_eq!(v.find("FTP", "bob", "ftp.example.com", 21).map(|x| x.password.as_str()), Some("geheim"));
    }

    #[test]
    fn pending_passwords_wait_for_the_vault() {
        let mut pending = vec![(entry("a"), false), (entry("b"), false)];
        assert!(take_for_vault(&mut pending, false).is_empty());
        assert_eq!(pending.len(), 2);
        let taken = take_for_vault(&mut pending, true);
        assert_eq!(taken.len(), 2);
        assert!(pending.is_empty());
    }

    #[test]
    fn passwords_of_known_servers_only_fill_gaps() {
        let pending = vec![(entry("new"), false), (entry("known-with-entry"), true), (entry("known-without"), true)];
        let stored = to_store(pending, |e| e.user == "known-with-entry");
        let users: Vec<&str> = stored.iter().map(|e| e.user.as_str()).collect();
        assert_eq!(users, vec!["new", "known-without"]);
    }
}

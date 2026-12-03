//! Taking over servers from FileZilla: the menu action, and the passwords that wait for the
//! password vault.

use crate::app::App;
use crate::i18n::tf;
use crate::import;
use crate::pwui::VaultDialog;
use crate::vault::{self, PwEntry};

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

impl App {
    /// Takes over FileZilla's servers (its file is found by itself, or picked by the person).
    pub fn import_filezilla(&mut self) {
        let path = import::filezilla_path().or_else(|| rfd::FileDialog::new().add_filter("sitemanager.xml", &["xml"]).pick_file());
        let Some(path) = path else { return };
        let found = std::fs::read_to_string(&path).map_err(|e| tf("import.err.read", &[("error", &e)])).and_then(|text| import::read_filezilla(&text));
        let found = match found {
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

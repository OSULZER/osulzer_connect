//! Settings page "Agents": managing access keys (list, new key with its token shown once, rights,
//! servers, local folders, on/off, delete, the log) and keeping their sealed passwords up to date.

use crate::agent::grant::{AgentKey, Agents, Right, ServerGrant, ServerRef, Servers, new_secret};
use crate::agent::secrets;
use crate::app::{App, VaultDialog};
use crate::i18n::{t, tf};
use crate::session::{Kind, Session};
use crate::vault::Vault;
use egui::RichText;
use std::path::Path;
use std::time::{Duration, Instant};

/// What a new or changed key needs from the password vault.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VaultNeed {
    /// Nothing: no password is needed, or the vault is open.
    Ready,
    /// A vault exists but is locked: ask for the master password first.
    Unlock,
    /// There is no vault: say so and offer to create one (key file servers still work).
    NoVault,
}

pub fn vault_need(vault_exists: bool, unlocked: bool, needs_passwords: bool) -> VaultNeed {
    if !needs_passwords || unlocked {
        VaultNeed::Ready
    } else if vault_exists {
        VaultNeed::Unlock
    } else {
        VaultNeed::NoVault
    }
}

/// What a new key needs: as soon as a vault exists it must be open, or the key's data key would be lost and the
/// key could never be re-sealed.
pub fn new_key_need(vault_exists: bool, unlocked: bool, needs_passwords: bool) -> VaultNeed {
    vault_need(vault_exists, unlocked, needs_passwords || vault_exists)
}

/// Changing a key needs the open vault whenever one exists (a narrowed key must lose the removed passwords now).
pub fn save_needs_unlock(vault_exists: bool, unlocked: bool) -> bool {
    vault_exists && !unlocked
}

/// The edited key replaces the stored one (the secret's hash stays). A key that is gone is an error: nothing is
/// brought back.
pub fn apply_edit(agents: &mut Agents, key: AgentKey) -> Result<(), String> {
    match agents.keys.iter_mut().find(|k| k.id == key.id) {
        Some(k) => {
            let hash = k.hash.clone();
            *k = key;
            k.hash = hash;
        }
        None => return Err(t("agents.err.key_gone").to_string()),
    }
    Ok(())
}

/// Remember a key's data key in the vault and save it; when saving fails the data key is not kept in memory.
pub fn store_data_key(vault: &mut Vault, id: u64, data_key: &[u8; 32], servers: &Servers, save: impl FnOnce(&Vault) -> Result<(), String>) -> Result<(), String> {
    secrets::put_data_key(vault, id, data_key, servers);
    let r = save(vault);
    if r.is_err() {
        secrets::drop_data_key(vault, id);
    }
    r
}

/// True for a key made without the vault while the vault is open (it can never get passwords).
pub fn lacks_data_key(vault: Option<&Vault>, id: u64) -> bool {
    vault.is_some_and(|v| secrets::data_key_of(v, id).is_none())
}

/// True for a key whose data key the open vault holds without its servers (kept by an earlier version): it gets no
/// passwords until the person saves it once.
pub fn lacks_kept_servers(vault: Option<&Vault>, id: u64) -> bool {
    vault.is_some_and(|v| secrets::data_key_of(v, id).is_some() && secrets::vault_servers(v, id).is_none())
}

/// The key as its editor shows it: with the open vault, the servers the vault keeps for it (what is really sealed;
/// `agents.json` may have been changed by another program).
pub fn editor_key(mut key: AgentKey, vault: Option<&Vault>) -> AgentKey {
    if let Some(s) = vault.and_then(|v| secrets::vault_servers(v, key.id)) {
        key.servers = s.clone();
    }
    key
}

/// Opening a key's editor: whenever a vault exists it must be open first (a named credential's user and the kept
/// servers come from it). True if the master password is asked for first.
pub fn open_edit(st: &mut AgentsUi, key: AgentKey, vault_exists: bool, vault: Option<&Vault>) -> bool {
    if save_needs_unlock(vault_exists, vault.is_some()) {
        st.edit = None;
        st.pending = Some(Pending::WaitEdit(key.id));
        return true;
    }
    st.edit = Some(editor_key(key, vault));
    false
}


/// The session as the key's login will use it: a named credential supplies the user. The flag says whether that
/// could be resolved (it cannot while the vault is locked).
fn effective(s: &Session, vault: Option<&Vault>) -> (Session, bool) {
    if s.credential.is_empty() {
        return (s.clone(), true);
    }
    match vault.and_then(|v| v.credential(&s.credential)) {
        Some(c) => {
            let mut e = s.clone();
            e.user = c.user.clone();
            (e, true)
        }
        None => (s.clone(), false),
    }
}

/// A server the key can be given.
/// The grants of a key that belong to no session any more (the session was deleted, or its address or user
/// changed in a way the grant did not follow): their places in the list.
pub fn stale_grants(list: &[ServerGrant], picks: &[Pick]) -> Vec<usize> {
    list.iter().enumerate().filter(|(_, g)| !picks.iter().any(|p| p.server.same(&g.server))).map(|(i, _)| i).collect()
}

/// After reading the keys: a failure is shown, and its message goes when reading works again. Any other
/// message stays.
fn load_result(error: &mut Option<String>, load_failed: &mut bool, read: Result<(), String>) {
    match read {
        Ok(()) if *load_failed => {
            *error = None;
            *load_failed = false;
        }
        Ok(()) => {}
        Err(e) => {
            *error = Some(e);
            *load_failed = true;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pick {
    pub server: ServerRef,
    pub label: String,
}

/// The sessions a key can be given: only FTP, SFTP and SSH ones, in the order of the session tree.
pub fn server_picker(sessions: &[Session], vault: Option<&Vault>, default_login: &str) -> Vec<Pick> {
    sessions
        .iter()
        .filter(|s| s.kind.serves_files())
        .map(|s| {
            let (eff, _) = effective(s, vault);
            let name = s.display_name();
            let path = if s.folder.is_empty() { name } else { format!("{}/{}", s.folder, name) };
            Pick { server: ServerRef::of(&eff, default_login), label: format!("{path} ({})", s.kind.label()) }
        })
        .collect()
}

fn granted(key: &AgentKey, s: &Session) -> bool {
    match &key.servers {
        Servers::All => true,
        Servers::Only(list) => list.iter().any(|g| g.server.folder == s.folder && g.server.name == s.name),
    }
}

/// True if a server the key may use logs in with a stored password (not anonymous, not a key file).
pub fn needs_password(key: &AgentKey, sessions: &[Session]) -> bool {
    sessions.iter().filter(|s| s.kind.serves_files() && granted(key, s)).any(|s| {
        let anonymous = s.anonymous && s.kind == Kind::Ftp;
        let key_file = s.kind != Kind::Ftp && !s.private_key.trim().is_empty();
        !anonymous && !key_file
    })
}

/// True if some file server would log in with a stored password (a new key is offered a vault for it).
pub fn any_needs_password(sessions: &[Session]) -> bool {
    let mut probe = AgentKey::new(0, "", "");
    probe.servers = Servers::All;
    needs_password(&probe, sessions)
}

/// The grants matching a session loosely (by folder, name and where it points, whatever the user): used while a
/// named credential cannot be read because the vault is locked.
fn loose(g: &ServerRef, r: &ServerRef) -> bool {
    g.folder == r.folder && g.name == r.name && g.protocol == r.protocol && g.host.eq_ignore_ascii_case(&r.host) && g.port == r.port
}

/// What a renamed, moved or deleted session means for the grants naming it. `exact` = the session's login could be
/// resolved (else grants are matched loosely, whatever the user).
#[derive(Clone, Debug)]
pub enum Follow {
    Rename { old: ServerRef, new: ServerRef, exact: bool },
    Drop { server: ServerRef, exact: bool },
}

impl Follow {
    /// A rename only when nothing but the folder or name changed; None = the grants stay as they are.
    pub fn of(old: &Session, new: Option<&Session>, vault: Option<&Vault>, default_login: &str) -> Option<Follow> {
        let (eo, exact) = effective(old, vault);
        let ro = ServerRef::of(&eo, default_login);
        let Some(new) = new else { return Some(Follow::Drop { server: ro, exact }) };
        let (en, _) = effective(new, vault);
        let rn = ServerRef::of(&en, default_login);
        if (ro.folder == rn.folder && ro.name == rn.name) || ro.protocol != rn.protocol || ro.host != rn.host || ro.port != rn.port || ro.user != rn.user {
            return None;
        }
        Some(Follow::Rename { old: ro, new: rn, exact })
    }
    /// Applies it to server lists (of `agents.json` or of the vault). True if anything changed.
    pub fn apply<'a>(&self, lists: impl Iterator<Item = &'a mut Servers>) -> bool {
        let mut changed = false;
        for servers in lists {
            match self {
                Follow::Rename { old, new, exact: true } => changed |= servers.follow_rename(old, new),
                Follow::Drop { server, exact: true } => changed |= servers.drop_server(server),
                Follow::Rename { old, new, exact: false } => {
                    let Servers::Only(list) = servers else { continue };
                    for g in list.iter_mut().filter(|g| loose(&g.server, old)) {
                        g.server.folder = new.folder.clone();
                        g.server.name = new.name.clone();
                        changed = true;
                    }
                }
                Follow::Drop { server, exact: false } => {
                    let Servers::Only(list) = servers else { continue };
                    let before = list.len();
                    list.retain(|g| !loose(&g.server, server));
                    changed |= list.len() != before;
                }
            }
        }
        changed
    }
}

/// A session was renamed or moved (and nothing else changed): the grants follow it. True if anything changed.
#[cfg(test)]
pub fn rename_grants(agents: &mut Agents, old: &Session, new: &Session, vault: Option<&Vault>, default_login: &str) -> bool {
    Follow::of(old, Some(new), vault, default_login).is_some_and(|f| f.apply(agents.keys.iter_mut().map(|k| &mut k.servers)))
}

/// A session was deleted: its grants go. True if anything changed.
#[cfg(test)]
pub fn drop_grants(agents: &mut Agents, s: &Session, vault: Option<&Vault>, default_login: &str) -> bool {
    Follow::of(s, None, vault, default_login).is_some_and(|f| f.apply(agents.keys.iter_mut().map(|k| &mut k.servers)))
}

/// The same for the servers the vault keeps.
pub fn follow_in_vault(vault: &mut Vault, f: &Follow) -> bool {
    f.apply(vault.data.agent_keys.iter_mut().filter_map(|e| e.servers.as_mut()))
}

/// Delete a key: its entry in `agents.json`, its sealed passwords and (when the vault is at hand) its data key.
/// The caller saves the vault. Without the vault the data key stays until the next unlock drops it.
pub fn delete_key_in(dir: &Path, agents: &mut Agents, vault: Option<&mut Vault>, id: u64) -> Result<(), String> {
    // the sealed passwords go first: when that fails the key is still listed and can be deleted
    // again, instead of leaving passwords behind that nothing would ever remove
    secrets::remove_in(dir, id)?;
    agents.keys.retain(|k| k.id != id);
    agents.save_in(dir)?;
    if let Some(v) = vault {
        secrets::drop_data_key(v, id);
    }
    Ok(())
}

/// Data keys in the vault whose access key no longer exists.
pub fn orphan_ids(vault: &Vault, agents: &Agents) -> Vec<u64> {
    vault.data.agent_keys.iter().map(|e| e.id).filter(|id| !agents.keys.iter().any(|k| k.id == *id)).collect()
}

/// Changes whenever something the sealed passwords depend on changes: the file sessions and the vault's passwords.
fn fingerprint(sessions: &[Session], vault: &Vault, default_login: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    default_login.hash(&mut h);
    for s in sessions.iter().filter(|s| s.kind.serves_files()) {
        (&s.folder, &s.name, s.kind.label(), &s.host, s.port, &s.user, &s.credential, s.anonymous, &s.private_key, &s.ftp_security).hash(&mut h);
    }
    for e in &vault.data.passwords {
        (&e.protocol, &e.user, &e.server, e.port, &e.password).hash(&mut h);
    }
    for c in &vault.data.credentials {
        (&c.name, &c.user, &c.password).hash(&mut h);
    }
    for e in &vault.data.agent_keys {
        (e.id, serde_json::to_string(&e.servers).unwrap_or_default()).hash(&mut h);
    }
    h.finish()
}

/// Seal the passwords of all keys anew when something they depend on changed since the last time this worked.
/// `last` is the fingerprint of that time: kept only after success, so a failed attempt is tried again. True if
/// it sealed.
pub fn reseal_if_changed(dir: &Path, agents: &Agents, sessions: &[Session], vault: &Vault, default_login: &str, last: &mut Option<u64>) -> Result<bool, String> {
    let fp = fingerprint(sessions, vault, default_login);
    if *last == Some(fp) {
        return Ok(false);
    }
    secrets::refresh_all_in(dir, agents, sessions, vault, default_login)?;
    *last = Some(fp);
    Ok(true)
}

/// A key just made: its token is shown once.
pub struct Fresh {
    pub name: String,
    pub token: String,
}

/// A new key waits for the vault.
pub enum Pending {
    /// No vault exists: the hint with its choices is shown.
    AskNoVault(String),
    /// The master password (or a new vault) is being asked for.
    WaitVault(String),
    /// An edited key waits for the master password before it is saved.
    WaitSave(AgentKey),
    /// A key waits for the master password before its editor opens.
    WaitEdit(u64),
}

pub enum Event {
    New(String),
    CreateVault,
    UnlockVault,
    ContinueWithout,
    CancelNew,
    Save(AgentKey),
    Edit(u64),
    Toggle(u64, bool),
    Delete(u64),
    OpenLog,
}

pub struct AgentsUi {
    pub keys: Agents,
    loaded: Option<Instant>,
    /// The message shown is about the keys file not being readable (it goes when reading works again).
    load_failed: bool,
    /// Screenshots: made-up keys, nothing is read from or written to disk.
    pub demo: bool,
    pub new_name: String,
    pub edit: Option<AgentKey>,
    pub fresh: Option<Fresh>,
    pub confirm_delete: Option<u64>,
    pub pending: Option<Pending>,
    pub error: Option<String>,
    queue: Vec<Event>,
    fingerprint: Option<u64>,
    checked: Option<Instant>,
    /// Sessions renamed or deleted while the vault was locked: applied to the servers it keeps once it is open.
    follow_later: Vec<Follow>,
    /// The last error of sealing anew, shown once (it is tried again every couple of seconds).
    last_error: Option<String>,
}

impl Default for AgentsUi {
    fn default() -> Self {
        AgentsUi { keys: Agents::default(), loaded: None, load_failed: false, demo: false, new_name: String::new(), edit: None, fresh: None, confirm_delete: None, pending: None, error: None, queue: vec![], fingerprint: None, checked: None, follow_later: vec![], last_error: None }
    }
}

impl AgentsUi {
    /// Read the keys again now and then (they are shown with when they were last used).
    fn reload_if_due(&mut self) {
        if self.demo || self.loaded.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.loaded = Some(Instant::now());
        let read = Agents::try_load().map(|a| self.keys = a);
        load_result(&mut self.error, &mut self.load_failed, read);
    }
    /// The token and everything half-done are dropped (window closed, lock screen).
    pub fn forget_secrets(&mut self) {
        self.fresh = None;
        self.edit = None;
        self.pending = None;
        self.confirm_delete = None;
        self.queue.clear();
    }
    /// An error of sealing anew goes to the window once, not again on every new attempt.
    fn sync_error(&mut self, win_error: &mut Option<String>, e: String) {
        if self.last_error.as_ref() != Some(&e) {
            *win_error = Some(e.clone());
            self.last_error = Some(e);
        }
    }
    fn reload_now(&mut self) {
        self.loaded = None;
        self.reload_if_due();
    }
    /// Two made-up keys and, for the "new key" screenshot, a made-up token (the setup texts are made from it).
    pub fn demo(&mut self, with_fresh: bool) {
        self.demo = true;
        let now = chrono::Local::now();
        let mut a = AgentKey::new(1, "Claude Code", "demo-1");
        a.rights = [Right::Read, Right::Upload].into_iter().collect();
        let demo_server = |name: &str| ServerGrant {
            server: ServerRef { folder: "web".into(), name: name.into(), protocol: "sftp".into(), host: format!("{name}.example.com"), port: 22, user: "deploy".into() },
            start_path: "/var/www".into(),
        };
        a.servers = Servers::Only(vec![demo_server("shop"), demo_server("blog")]);
        a.last_used = Some(now - chrono::Duration::hours(3));
        a.created = now - chrono::Duration::days(12);
        let mut b = AgentKey::new(2, "Nightly backup", "demo-2");
        b.enabled = false;
        b.rights = Right::ALL.into_iter().collect();
        b.created = now - chrono::Duration::days(40);
        self.keys = Agents { keys: vec![a, b], next_id: 3 };
        if with_fresh {
            // as right after "New key": the token once, and the editor of the key (no server yet)
            let fresh = AgentKey::new(3, "Deploy", "demo-3");
            self.keys.keys.push(fresh.clone());
            self.fresh = Some(Fresh { name: "Deploy".into(), token: "oconn_DEMO-not-a-real-key-0123456789abcdefghijklmn".into() });
            self.edit = Some(fresh);
        }
    }
}

/// What the page needs to know about the app.
pub struct Env<'a> {
    pub sessions: &'a [Session],
    pub vault: Option<&'a Vault>,
    pub vault_exists: bool,
    pub default_login: &'a str,
}

fn copy_button(ui: &mut egui::Ui, text: &str) {
    if ui.small_button(t("agents.copy")).clicked() {
        ui.ctx().copy_text(text.to_string());
    }
}

/// The page. Clicks become events the app handles after the frame.
pub fn page(ui: &mut egui::Ui, st: &mut AgentsUi, env: &Env) {
    st.reload_if_due();
    egui::ScrollArea::vertical().id_salt("agents_page").max_height(700.0).min_scrolled_height(480.0).auto_shrink([false, true]).show(ui, |ui| body(ui, st, env));
}

fn body(ui: &mut egui::Ui, st: &mut AgentsUi, env: &Env) {
    let p = crate::theme::pal();
    crate::theme::section(ui, t("agents.page"));
    ui.add(egui::Label::new(RichText::new(t("agents.intro")).small().weak()).wrap());
    ui.add_space(6.0);
    if let Some(e) = &st.error {
        ui.add(egui::Label::new(RichText::new(e).color(p.danger)).wrap());
        ui.add_space(4.0);
    }
    // a new key waits for the vault: no vault exists
    if let Some(Pending::AskNoVault(_)) = &st.pending {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(t("agents.vault.none_title"));
            ui.add(egui::Label::new(t("agents.vault.none_hint")).wrap());
            ui.horizontal_wrapped(|ui| {
                if crate::theme::primary(ui, t("agents.vault.create")).clicked() {
                    st.queue.push(Event::CreateVault);
                }
                if ui.button(t("agents.vault.continue")).clicked() {
                    st.queue.push(Event::ContinueWithout);
                }
                if ui.button(t("common.cancel")).clicked() {
                    st.queue.push(Event::CancelNew);
                }
            });
        });
        ui.add_space(6.0);
    }
    if st.fresh.is_some() {
        fresh_box(ui, st);
        ui.add_space(6.0);
    }
    if st.edit.is_some() {
        editor(ui, st, env);
        return;
    }
    list(ui, st, env);
}

/// The token (once) and the three setup texts.
fn fresh_box(ui: &mut egui::Ui, st: &mut AgentsUi) {
    let Some(f) = &st.fresh else { return };
    let (name, token) = (f.name.clone(), f.token.clone());
    let mut done = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.strong(tf("agents.fresh_title", &[("name", &name)]));
        ui.add(egui::Label::new(RichText::new(t("agents.fresh_once")).small().weak()).wrap());
        ui.add(egui::Label::new(RichText::new(t("agents.fresh_next")).small().color(crate::theme::pal().warn)).wrap());
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(&token).monospace().size(12.0)).wrap());
        });
        ui.horizontal(|ui| {
            if crate::theme::primary(ui, t("agents.copy_token")).clicked() {
                ui.ctx().copy_text(token.clone());
            }
        });
        let exe = std::env::current_exe().unwrap_or_default();
        let snippets = crate::agent::mcp_snippets(&exe, &token);
        for (label, text) in [t("agents.snippet.code"), t("agents.snippet.desktop"), t("agents.snippet.terminal")].into_iter().zip(snippets) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).strong());
                copy_button(ui, &text);
            });
            ui.add(egui::Label::new(RichText::new(text).monospace().size(11.0)).wrap());
        }
        ui.add_space(6.0);
        if ui.button(t("agents.fresh_done")).clicked() {
            done = true;
        }
    });
    if done {
        st.fresh = None;
    }
}

fn rights_text(k: &AgentKey) -> String {
    k.rights.iter().map(|r| r.label()).collect::<Vec<_>>().join(", ")
}

fn servers_text(k: &AgentKey) -> String {
    match &k.servers {
        Servers::All => t("agents.servers_all").to_string(),
        Servers::Only(list) if list.is_empty() => t("agents.servers_none").to_string(),
        Servers::Only(list) => tf("agents.servers_n", &[("n", &list.len())]),
    }
}

fn list(ui: &mut egui::Ui, st: &mut AgentsUi, env: &Env) {
    let p = crate::theme::pal();
    let mut toggle = None;
    let mut delete = None;
    let mut edit = None;
    for k in &st.keys.keys {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&k.name).strong());
                let (txt, col) = if k.enabled { (t("agents.on"), p.ok) } else { (t("agents.off"), p.weak) };
                ui.label(RichText::new(txt).small().color(col));
            });
            // the servers in the warning colour while there is none
            let none = k.servers == Servers::Only(vec![]);
            let mut job = egui::text::LayoutJob::default();
            let font = egui::TextStyle::Small.resolve(ui.style());
            job.append(&format!("{} · ", rights_text(k)), 0.0, egui::TextFormat { font_id: font.clone(), color: p.text, ..Default::default() });
            job.append(&servers_text(k), 0.0, egui::TextFormat { font_id: font, color: if none { p.warn } else { p.text }, ..Default::default() });
            ui.add(egui::Label::new(job).wrap());
            if lacks_data_key(env.vault, k.id) {
                ui.add(egui::Label::new(RichText::new(t("agents.no_data_key")).small().color(p.warn)).wrap());
            } else if lacks_kept_servers(env.vault, k.id) {
                ui.add(egui::Label::new(RichText::new(t("agents.servers_unsaved")).small().color(p.warn)).wrap());
            }
            let used = k.last_used.as_ref().map(|d| crate::i18n::fmt_datetime(d, false)).unwrap_or_else(|| t("agents.never_used").to_string());
            ui.label(RichText::new(tf("agents.created_used", &[("created", &crate::i18n::fmt_datetime(&k.created, false)), ("used", &used)])).small().weak());
            ui.horizontal(|ui| {
                let mut on = k.enabled;
                if ui.checkbox(&mut on, t("agents.enabled")).changed() {
                    toggle = Some((k.id, on));
                }
                if ui.small_button(t("agents.edit")).clicked() {
                    edit = Some(k.id);
                }
                if st.confirm_delete == Some(k.id) {
                    if ui.small_button(t("agents.delete_confirm")).clicked() {
                        delete = Some(k.id);
                    }
                } else if ui.small_button(t("agents.delete")).clicked() {
                    st.confirm_delete = Some(k.id);
                }
            });
        });
    }
    if let Some(id) = edit {
        st.queue.push(Event::Edit(id));
    }
    if let Some((id, on)) = toggle {
        st.queue.push(Event::Toggle(id, on));
    }
    if let Some(id) = delete {
        st.confirm_delete = None;
        st.queue.push(Event::Delete(id));
    }
    if st.keys.keys.is_empty() {
        ui.label(RichText::new(t("agents.none")).weak());
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.new_name).hint_text(t("agents.new_name_hint")).desired_width(200.0).margin(egui::Margin::symmetric(8, 4)));
        if crate::theme::primary(ui, t("agents.new")).clicked() {
            st.queue.push(Event::New(st.new_name.trim().to_string()));
            st.new_name.clear();
        }
        if ui.button(t("agents.open_log")).clicked() {
            st.queue.push(Event::OpenLog);
        }
    });
    ui.add_space(4.0);
    ui.add(egui::Label::new(RichText::new(t("agents.vault_note")).small().weak()).wrap());
}

fn editor(ui: &mut egui::Ui, st: &mut AgentsUi, env: &Env) {
    let p = crate::theme::pal();
    let picks = server_picker(env.sessions, env.vault, env.default_login);
    let mut save = false;
    let mut cancel = false;
    let mut dir_error = None;
    let Some(k) = st.edit.as_mut() else { return };
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(t("agents.name"));
            ui.add(egui::TextEdit::singleline(&mut k.name).margin(egui::Margin::symmetric(8, 4)));
        });
        ui.add_space(4.0);
        ui.strong(t("agents.rights"));
        for r in Right::ALL {
            let mut on = k.rights.contains(&r);
            if ui.checkbox(&mut on, r.label()).changed() {
                if on {
                    k.rights.insert(r);
                } else {
                    k.rights.remove(&r);
                }
            }
        }
        ui.add_space(4.0);
        ui.strong(t("agents.servers"));
        let mut all = matches!(k.servers, Servers::All);
        if ui.checkbox(&mut all, t("agents.servers_all")).changed() {
            k.servers = if all { Servers::All } else { Servers::Only(vec![]) };
        }
        if let Servers::Only(list) = &mut k.servers {
            if list.is_empty() {
                ui.add(egui::Label::new(RichText::new(t("agents.servers_pick_hint")).color(p.warn)).wrap());
            }
            if picks.is_empty() {
                ui.label(RichText::new(t("agents.no_file_sessions")).small().weak());
            }
            // grants that belong to no session any more: shown, so they can be taken away
            let stale = stale_grants(list, &picks);
            if !stale.is_empty() {
                ui.add(egui::Label::new(RichText::new(t("agents.stale_hint")).small().color(p.warn)).wrap());
                let mut remove = None;
                for i in stale {
                    let s = &list[i].server;
                    ui.horizontal(|ui| {
                        let name = if s.folder.is_empty() { s.name.clone() } else { format!("{}/{}", s.folder, s.name) };
                        ui.label(RichText::new(format!("{name}  ·  {}://{}@{}:{}", s.protocol, s.user, s.host, s.port)).small().weak());
                        if ui.small_button(t("agents.stale_remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    list.remove(i);
                }
            }
            for pick in &picks {
                let pos = list.iter().position(|g| g.server.same(&pick.server));
                let mut on = pos.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut on, &pick.label).changed() {
                        match pos {
                            Some(i) if !on => {
                                list.remove(i);
                            }
                            None if on => list.push(ServerGrant { server: pick.server.clone(), start_path: String::new() }),
                            _ => {}
                        }
                    }
                    if let Some(g) = list.iter_mut().find(|g| g.server.same(&pick.server)) {
                        ui.label(RichText::new(t("agents.start_path")).small());
                        ui.add(egui::TextEdit::singleline(&mut g.start_path).hint_text("/").desired_width(130.0));
                    }
                });
            }
        }
        ui.add_space(4.0);
        ui.strong(t("agents.local_dirs"));
        ui.add(egui::Label::new(RichText::new(t("agents.local_dirs_hint")).small().weak()).wrap());
        let mut remove = None;
        for (i, d) in k.local_dirs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(d.display().to_string()).monospace().size(11.5)).wrap());
                if ui.small_button(t("agents.remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            k.local_dirs.remove(i);
        }
        if ui.button(t("agents.add_dir")).clicked() {
            if let Some(d) = rfd::FileDialog::new().set_title(t("agents.add_dir")).pick_folder() {
                if d.is_absolute() && d.is_dir() {
                    if !k.local_dirs.contains(&d) {
                        k.local_dirs.push(d);
                    }
                } else {
                    dir_error = Some(t("agents.dir_must_be_absolute").to_string());
                }
            }
        }
        // the vault: passwords of the chosen servers come from it
        if needs_password(k, env.sessions) {
            match vault_need(env.vault_exists, env.vault.is_some(), true) {
                VaultNeed::Ready => {}
                VaultNeed::Unlock => {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(t("agents.vault.locked_hint")).small().color(p.warn)).wrap());
                    if ui.small_button(t("agents.vault.unlock")).clicked() {
                        st.queue.push(Event::UnlockVault);
                    }
                }
                VaultNeed::NoVault => {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(t("agents.vault.none_hint")).small().color(p.warn)).wrap());
                    if ui.small_button(t("agents.vault.create")).clicked() {
                        st.queue.push(Event::CreateVault);
                    }
                }
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if crate::theme::primary(ui, t("agents.save")).clicked() {
                save = true;
            }
            if ui.button(t("common.cancel")).clicked() {
                cancel = true;
            }
        });
    });
    if dir_error.is_some() {
        st.error = dir_error;
    }
    if save {
        if let Some(k) = st.edit.take() {
            st.queue.push(Event::Save(k));
        }
    } else if cancel {
        st.edit = None;
    }
}

impl App {
    /// Once per frame: the clicks of the page, a new key waiting for the vault, and the sealed passwords.
    pub fn agents_step(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        if !self.win.settings {
            // the token never outlives the window it was shown in
            self.agents_ui.forget_secrets();
        }
        for ev in std::mem::take(&mut self.agents_ui.queue) {
            self.agents_event(ev);
        }
        self.agents_pending();
        self.agents_sync();
    }

    fn agents_event(&mut self, ev: Event) {
        match ev {
            Event::New(name) => {
                self.agents_ui.error = None;
                match new_key_need(crate::vault::exists(), self.vault.is_some(), any_needs_password(&self.store.sessions)) {
                    VaultNeed::Ready => self.agents_create(name),
                    VaultNeed::Unlock => {
                        self.agents_ui.pending = Some(Pending::WaitVault(name));
                        self.vault_dialog = Some(VaultDialog::unlock(None));
                    }
                    VaultNeed::NoVault => self.agents_ui.pending = Some(Pending::AskNoVault(name)),
                }
            }
            Event::CreateVault => {
                if let Some(Pending::AskNoVault(n)) = self.agents_ui.pending.take() {
                    self.agents_ui.pending = Some(Pending::WaitVault(n));
                }
                self.vault_dialog = Some(VaultDialog::create(None));
            }
            Event::UnlockVault => self.vault_dialog = Some(VaultDialog::unlock(None)),
            Event::ContinueWithout => {
                if let Some(Pending::AskNoVault(n)) = self.agents_ui.pending.take() {
                    self.agents_create(n);
                }
            }
            Event::CancelNew => self.agents_ui.pending = None,
            Event::Save(key) => {
                self.agents_ui.error = None;
                if save_needs_unlock(crate::vault::exists(), self.vault.is_some()) {
                    self.agents_ui.pending = Some(Pending::WaitSave(key));
                    self.vault_dialog = Some(VaultDialog::unlock(None));
                } else {
                    self.agents_save(key);
                }
            }
            Event::Edit(id) => {
                self.agents_ui.error = None;
                self.agents_ui.reload_now();
                match self.agents_ui.keys.keys.iter().find(|k| k.id == id).cloned() {
                    Some(k) => {
                        if open_edit(&mut self.agents_ui, k, crate::vault::exists(), self.vault.as_ref()) {
                            self.vault_dialog = Some(VaultDialog::unlock(None));
                        }
                    }
                    None => self.agents_ui.error = Some(t("agents.err.key_gone").to_string()),
                }
            }
            Event::Toggle(id, on) => {
                self.agents_modify(|a| {
                    if let Some(k) = a.keys.iter_mut().find(|k| k.id == id) {
                        k.enabled = on;
                    }
                    Ok(())
                });
            }
            Event::Delete(id) => self.agents_delete(id),
            Event::OpenLog => {
                let p = crate::agent::audit::path();
                if !p.exists() {
                    let _ = std::fs::write(&p, "");
                }
                if let Err(e) = crate::session::open_with_desktop(&p.display().to_string()) {
                    self.win.error = Some(e);
                }
            }
        }
    }

    /// Read `agents.json` anew, change it and save it; the page shows the result.
    fn agents_modify(&mut self, f: impl FnOnce(&mut Agents) -> Result<(), String>) -> bool {
        match Agents::try_load() {
            Ok(mut a) => {
                if let Err(e) = f(&mut a) {
                    // nothing is written
                    self.agents_ui.error = Some(e);
                    return false;
                }
                match a.save() {
                    Ok(()) => {
                        self.agents_ui.error = None;
                        self.agents_ui.reload_now();
                        true
                    }
                    Err(e) => {
                        self.agents_ui.error = Some(e);
                        false
                    }
                }
            }
            Err(e) => {
                self.agents_ui.error = Some(e);
                false
            }
        }
    }

    /// A new key waiting for the vault goes on once the dialog is gone.
    fn agents_pending(&mut self) {
        if self.vault_dialog.is_some() {
            return;
        }
        match self.agents_ui.pending.take() {
            Some(Pending::WaitVault(name)) => {
                if self.vault.is_some() {
                    self.agents_create(name);
                } else {
                    self.agents_ui.error = Some(t("agents.err.vault_cancelled").to_string());
                }
            }
            Some(Pending::WaitSave(key)) => {
                if self.vault.is_some() {
                    self.agents_save(key);
                } else {
                    // nothing was changed: the editor stays open
                    self.agents_ui.error = Some(t("agents.err.save_cancelled").to_string());
                    self.agents_ui.edit = Some(key);
                }
            }
            Some(Pending::WaitEdit(id)) => {
                if self.vault.is_some() {
                    self.agents_ui.queue.push(Event::Edit(id));
                } else {
                    self.agents_ui.error = Some(t("agents.err.edit_cancelled").to_string());
                }
            }
            other => self.agents_ui.pending = other,
        }
    }

    /// Make the key: the token is shown once, the data key goes into the vault, the passwords are sealed.
    fn agents_create(&mut self, name: String) {
        let name = if name.is_empty() { t("agents.default_name").to_string() } else { name };
        match self.agents_create_inner(&name) {
            Ok((key, token)) => {
                self.agents_ui.fresh = Some(Fresh { name, token });
                self.agents_ui.edit = Some(editor_key(key, self.vault.as_ref()));
                self.agents_ui.error = None;
                self.agents_ui.reload_now();
            }
            Err(e) => self.agents_ui.error = Some(tf("agents.err.failed", &[("err", &e)])),
        }
    }

    fn agents_create_inner(&mut self, name: &str) -> Result<(AgentKey, String), String> {
        let token = new_secret();
        let mut agents = Agents::try_load()?;
        let key = agents.add(name, &token);
        let data_key = secrets::new_data_key();
        // the vault keeps the new key's servers (none yet) next to its data key
        if let Some(v) = self.vault.as_mut() {
            store_data_key(v, key.id, &data_key, &key.servers, |v| v.save())?;
        }
        let logins = match &self.vault {
            Some(v) => secrets::collect(&key, &self.store.sessions, v, &self.store.settings.default_login),
            None => vec![],
        };
        let sealed = secrets::write_for(&key, &data_key, Some(&token), logins).and_then(|()| agents.save());
        if let Err(e) = sealed {
            // take back what was made so far
            let _ = secrets::remove(key.id);
            if let Some(v) = self.vault.as_mut() {
                secrets::drop_data_key(v, key.id);
                let _ = v.save();
            }
            return Err(e);
        }
        Ok((key, token))
    }

    /// The edited key is saved: in `agents.json`, and its servers in the vault (the only list passwords are sealed
    /// for); its passwords are sealed anew at once.
    fn agents_save(&mut self, key: AgentKey) {
        let saved = key.clone();
        if !self.agents_modify(|a| apply_edit(a, key)) {
            return;
        }
        if let Some(v) = self.vault.as_mut() {
            if secrets::put_servers(v, saved.id, &saved.servers) {
                if let Err(e) = v.save() {
                    self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
                }
            }
        }
        self.agents_reseal(&saved);
    }

    fn agents_reseal(&mut self, key: &AgentKey) {
        let Some(v) = &self.vault else { return };
        let Some(dk) = secrets::data_key_of(v, key.id) else { return };
        let logins = secrets::collect(key, &self.store.sessions, v, &self.store.settings.default_login);
        if let Err(e) = secrets::write_for(key, &dk, None, logins) {
            self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
        }
    }

    fn agents_delete(&mut self, id: u64) {
        let mut agents = match Agents::try_load() {
            Ok(a) => a,
            Err(e) => {
                self.agents_ui.error = Some(e);
                return;
            }
        };
        let r = delete_key_in(&crate::store::config_dir(), &mut agents, self.vault.as_mut(), id);
        if let (Ok(()), Some(v)) = (&r, &self.vault) {
            if let Err(e) = v.save() {
                self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
            }
        }
        self.agents_ui.error = r.err().map(|e| tf("agents.err.failed", &[("err", &e)]));
        self.agents_ui.reload_now();
    }

    /// A session was renamed, moved or deleted (`new` = None): the grants follow, or go.
    pub fn agents_follow(&mut self, old: &Session, new: Option<&Session>) {
        if self.screenshot.is_some() || !old.kind.serves_files() {
            return;
        }
        let Some(f) = Follow::of(old, new, self.vault.as_ref(), &self.store.settings.default_login) else { return };
        // the servers the vault keeps follow as well: now, or once the vault is open again
        match self.vault.as_mut() {
            Some(v) => {
                if follow_in_vault(v, &f) {
                    if let Err(e) = v.save() {
                        self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
                    }
                }
            }
            None => self.agents_ui.follow_later.push(f.clone()),
        }
        let Ok(mut agents) = Agents::try_load() else { return };
        if f.apply(agents.keys.iter_mut().map(|k| &mut k.servers)) {
            if let Err(e) = agents.save() {
                self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
            } else {
                self.agents_ui.reload_now();
            }
        }
    }

    /// While the vault is open: seal the passwords anew after the vault is unlocked and whenever sessions, saved
    /// passwords or the default login changed (checked every couple of seconds), and drop data keys of deleted keys.
    fn agents_sync(&mut self) {
        let Some(v) = self.vault.as_mut() else {
            self.agents_ui.fingerprint = None;
            return;
        };
        if self.agents_ui.checked.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.agents_ui.checked = Some(Instant::now());
        // sessions renamed or deleted while the vault was locked: the servers it keeps follow now
        let mut changed = false;
        for f in std::mem::take(&mut self.agents_ui.follow_later) {
            changed |= follow_in_vault(v, &f);
        }
        if changed {
            if let Err(e) = v.save() {
                self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
            }
        }
        let first = self.agents_ui.fingerprint.is_none();
        let agents = match Agents::try_load() {
            Ok(a) => a,
            Err(e) => {
                self.agents_ui.sync_error(&mut self.win.error, tf("agents.err.failed", &[("err", &e)]));
                return;
            }
        };
        // file transfers of agents still queued follow the keys as they are now
        self.ftp.set_agent_keys(&agents.keys);
        if first {
            // keys deleted while the vault was locked
            let orphans = orphan_ids(v, &agents);
            for id in &orphans {
                secrets::drop_data_key(v, *id);
            }
            if !orphans.is_empty() {
                if let Err(e) = v.save() {
                    self.win.error = Some(tf("agents.err.failed", &[("err", &e)]));
                }
            }
        }
        let v = &*v;
        let dir = crate::store::config_dir();
        match reseal_if_changed(&dir, &agents, &self.store.sessions, v, &self.store.settings.default_login, &mut self.agents_ui.fingerprint) {
            Ok(_) => self.agents_ui.last_error = None,
            Err(e) => self.agents_ui.sync_error(&mut self.win.error, tf("agents.err.refresh", &[("err", &e)])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_for_servers_that_are_gone_are_found() {
        let sref = |name: &str, host: &str| ServerRef { folder: String::new(), name: name.into(), protocol: "sftp".into(), host: host.into(), port: 22, user: "u".into() };
        let grant = |name: &str, host: &str| ServerGrant { server: sref(name, host), start_path: String::new() };
        let picks = vec![Pick { server: sref("Shop", "shop.example"), label: "Shop".into() }];
        let list = vec![grant("Alt", "old.example"), grant("Shop", "shop.example"), grant("Shop", "moved.example")];
        // the session was deleted, or its host changed: the grant no longer belongs to any session
        assert_eq!(stale_grants(&list, &picks), [0, 2]);
        assert!(stale_grants(&list[1..2], &picks).is_empty());
        assert_eq!(stale_grants(&list, &[]), [0, 1, 2]);
    }

    #[test]
    fn a_failed_reading_of_the_keys_is_shown_until_reading_works_again() {
        let (mut error, mut failed) = (None, false);
        load_result(&mut error, &mut failed, Err("damaged".into()));
        assert_eq!((error.as_deref(), failed), (Some("damaged"), true));
        load_result(&mut error, &mut failed, Ok(()));
        assert_eq!((error.as_deref(), failed), (None, false));
        // another message (a failed save) is not wiped by the next good reading
        error = Some("could not save".into());
        load_result(&mut error, &mut failed, Ok(()));
        assert_eq!(error.as_deref(), Some("could not save"));
    }
    use crate::agent::grant::hash_secret;
    use std::path::PathBuf;

    fn tempdir() -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("oconn-agentui-{nanos}-{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sess(kind: Kind, folder: &str, name: &str) -> Session {
        Session { name: name.into(), folder: folder.into(), kind, host: format!("{name}.example"), port: 0, user: "u".into(), ..Session::default() }
    }

    #[test]
    fn server_picker_lists_only_file_sessions() {
        let sessions = vec![sess(Kind::Ftp, "web", "a"), sess(Kind::Sftp, "", "b"), sess(Kind::Ssh, "web/x", "c"), sess(Kind::Rdp, "", "d"), sess(Kind::Shell, "", "f")];
        let picks = server_picker(&sessions, None, "me");
        let names: Vec<&str> = picks.iter().map(|p| p.server.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(picks[0].server.protocol, "ftp");
        // an SSH session is reached by SFTP, port 0 becomes the default
        assert_eq!((picks[2].server.protocol.as_str(), picks[2].server.port, picks[2].server.folder.as_str()), ("sftp", 22, "web/x"));
        assert!(picks[2].label.starts_with("web/x/c"));
    }

    #[test]
    fn new_key_needs_unlocked_vault_for_passwords() {
        // nothing needs a password: always ready
        assert_eq!(vault_need(false, false, false), VaultNeed::Ready);
        assert_eq!(vault_need(true, false, false), VaultNeed::Ready);
        // without a vault: the hint (and the offer to create one)
        assert_eq!(vault_need(false, false, true), VaultNeed::NoVault);
        // a locked vault: ask for the master password
        assert_eq!(vault_need(true, false, true), VaultNeed::Unlock);
        // unlocked: go on
        assert_eq!(vault_need(true, true, true), VaultNeed::Ready);
        // which servers need a password at all
        let mut key_file = sess(Kind::Sftp, "", "k");
        key_file.private_key = "id_ed25519".into();
        let mut anon = sess(Kind::Ftp, "", "anon");
        anon.anonymous = true;
        let plain = sess(Kind::Ssh, "", "p");
        let mut key = AgentKey::new(1, "k", "x");
        key.servers = Servers::All;
        assert!(!needs_password(&key, &[key_file.clone(), anon.clone()]));
        assert!(needs_password(&key, &[key_file, anon, plain.clone()]));
        let mut only = AgentKey::new(1, "k", "x");
        only.servers = Servers::Only(vec![]);
        assert!(!needs_password(&only, &[plain]));
    }

    #[test]
    fn a_new_key_opens_no_password_until_servers_are_granted() {
        let s = sess(Kind::Sftp, "web", "a");
        let mut vault = Vault::create("master").unwrap();
        let mut e = crate::pwui::entry_for(&s);
        e.password = "pw-secret-1".into();
        vault.put(e);
        // as agents_create_inner does it: the vault keeps the new key's servers, then the logins are collected
        let mut agents = Agents::default();
        let key = agents.add("new", &new_secret());
        secrets::put_data_key(&mut vault, key.id, &secrets::new_data_key(), &key.servers);
        assert!(secrets::collect(&key, std::slice::from_ref(&s), &vault, "me").is_empty());
        // the page still offers a vault before the key is made when some server would need a password
        assert!(any_needs_password(std::slice::from_ref(&s)));
        let mut key_file = sess(Kind::Sftp, "", "k");
        key_file.private_key = "id_ed25519".into();
        assert!(!any_needs_password(&[key_file]));
    }

    #[test]
    fn a_key_opens_for_editing_only_with_the_open_vault() {
        let mut key = AgentKey::new(4, "k", "x");
        key.servers = Servers::All;
        // a vault exists but is locked: the master password first, no editor
        let mut st = AgentsUi::default();
        assert!(open_edit(&mut st, key.clone(), true, None));
        assert!(st.edit.is_none());
        assert!(matches!(st.pending, Some(Pending::WaitEdit(4))));
        // no vault at all: the editor opens at once
        let mut st = AgentsUi::default();
        assert!(!open_edit(&mut st, key.clone(), false, None));
        assert_eq!(st.edit.as_ref().map(|k| k.id), Some(4));
        // the open vault: the editor shows the servers the vault keeps, not what agents.json says
        let mut v = Vault::create("master").unwrap();
        secrets::put_data_key(&mut v, 4, &secrets::new_data_key(), &Servers::Only(vec![]));
        let mut st = AgentsUi::default();
        assert!(!open_edit(&mut st, key, true, Some(&v)));
        assert_eq!(st.edit.as_ref().map(|k| k.servers.clone()), Some(Servers::Only(vec![])));
    }

    #[test]
    fn a_failed_reseal_is_tried_again_and_the_default_login_counts() {
        let dir = tempdir();
        let s = Session { user: String::new(), ..sess(Kind::Sftp, "web", "a") };
        let mut vault = Vault::create("master").unwrap();
        let mut agents = Agents::default();
        agents.add("k", "oconn_x");
        agents.keys[0].servers = Servers::All;
        secrets::put_data_key(&mut vault, agents.keys[0].id, &secrets::new_data_key(), &Servers::All);
        let mut last = None;
        // damaged sealed file: the attempt fails and is not taken as done
        std::fs::write(dir.join("agent-secrets.json"), "{damaged").unwrap();
        assert!(reseal_if_changed(&dir, &agents, std::slice::from_ref(&s), &vault, "me", &mut last).is_err());
        assert_eq!(last, None);
        std::fs::remove_file(dir.join("agent-secrets.json")).unwrap();
        assert_eq!(reseal_if_changed(&dir, &agents, std::slice::from_ref(&s), &vault, "me", &mut last), Ok(true));
        assert_eq!(reseal_if_changed(&dir, &agents, std::slice::from_ref(&s), &vault, "me", &mut last), Ok(false));
        // a session without a user logs in as the default login: changing it seals anew
        assert_eq!(reseal_if_changed(&dir, &agents, std::slice::from_ref(&s), &vault, "other", &mut last), Ok(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_servers_kept_in_the_vault_follow_saves_and_renames() {
        let (a, b) = (sess(Kind::Sftp, "web", "a"), sess(Kind::Sftp, "web", "b"));
        let mut vault = Vault::create("master").unwrap();
        for (s, pw) in [(&a, "pw-a"), (&b, "pw-b")] {
            let mut e = crate::pwui::entry_for(s);
            e.password = pw.into();
            vault.put(e);
        }
        let mut key = AgentKey::new(1, "k", "x");
        secrets::put_data_key(&mut vault, key.id, &secrets::new_data_key(), &key.servers);
        // the person grants a in the editor and saves
        key.servers = Servers::Only(vec![ServerGrant { server: ServerRef::of(&a, "me"), start_path: String::new() }]);
        assert!(secrets::put_servers(&mut vault, key.id, &key.servers));
        let both = [a.clone(), b.clone()];
        assert_eq!(secrets::collect(&key, &both, &vault, "me").len(), 1);
        // a has its name changed: agents.json and the vault both follow, the password stays sealed
        let mut moved = a.clone();
        moved.name = "a2".into();
        let f = Follow::of(&a, Some(&moved), Some(&vault), "me").unwrap();
        assert!(f.apply(std::iter::once(&mut key.servers)));
        assert!(follow_in_vault(&mut vault, &f));
        assert_eq!(secrets::collect(&key, &[moved.clone(), b.clone()], &vault, "me").len(), 1);
        // without a kept entry (key made without the vault) nothing is stored
        assert!(!secrets::put_servers(&mut vault, 99, &Servers::All));
    }

    #[test]
    fn deleting_key_removes_its_secrets() {
        let dir = tempdir();
        let s = sess(Kind::Sftp, "web", "a");
        let mut vault = Vault::create("master").unwrap();
        let mut e = crate::pwui::entry_for(&s);
        e.password = "pw-secret-1".into();
        vault.put(e);
        let mut agents = Agents::default();
        let token = new_secret();
        agents.add("one", &token);
        let other_token = new_secret();
        agents.add("two", &other_token);
        for k in agents.keys.iter_mut() {
            k.servers = Servers::All;
        }
        let (key, other) = (agents.keys[0].clone(), agents.keys[1].clone());
        for (k, tok) in [(&key, &token), (&other, &other_token)] {
            let dk = secrets::new_data_key();
            secrets::put_data_key(&mut vault, k.id, &dk, &k.servers);
            secrets::write_for_in(&dir, k, &dk, Some(tok), secrets::collect(k, std::slice::from_ref(&s), &vault, "me")).unwrap();
        }
        agents.save_in(&dir).unwrap();
        assert_eq!(secrets::logins_for_in(&dir, &key, &token).unwrap().len(), 1);

        // the sealed passwords cannot be removed right now: the key stays, nothing is half deleted
        let sealed = std::fs::read_to_string(dir.join("agent-secrets.json")).unwrap();
        std::fs::write(dir.join("agent-secrets.json"), "{ kaputt").unwrap();
        assert!(delete_key_in(&dir, &mut agents, Some(&mut vault), key.id).is_err());
        assert_eq!(agents.keys.len(), 2);
        assert_eq!(Agents::try_load_in(&dir).unwrap().keys.len(), 2);
        assert!(secrets::data_key_of(&vault, key.id).is_some());
        std::fs::write(dir.join("agent-secrets.json"), sealed).unwrap();

        delete_key_in(&dir, &mut agents, Some(&mut vault), key.id).unwrap();
        let loaded = Agents::try_load_in(&dir).unwrap();
        assert_eq!(loaded.keys.iter().map(|k| k.id).collect::<Vec<_>>(), [other.id]);
        assert_eq!(secrets::logins_for_in(&dir, &key, &token).unwrap_err(), secrets::NO_ENTRY);
        assert!(secrets::data_key_of(&vault, key.id).is_none());
        // the other key keeps everything
        assert_eq!(secrets::logins_for_in(&dir, &other, &other_token).unwrap().len(), 1);
        assert!(secrets::data_key_of(&vault, other.id).is_some());
        // deleted while the vault was locked: its data key is found as an orphan on the next unlock
        let mut v2 = Vault::create("master").unwrap();
        secrets::put_data_key(&mut v2, key.id, &secrets::new_data_key(), &Servers::All);
        secrets::put_data_key(&mut v2, other.id, &secrets::new_data_key(), &Servers::All);
        assert_eq!(orphan_ids(&v2, &loaded), [key.id]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renaming_a_session_moves_its_grants() {
        let old = sess(Kind::Sftp, "web", "a");
        let mut moved = old.clone();
        moved.folder = "work".into();
        moved.name = "b".into();
        let mut agents = Agents::default();
        let k = agents.add("k", "oconn_x");
        agents.keys[0].servers = Servers::Only(vec![ServerGrant { server: ServerRef::of(&old, "me"), start_path: "/x".into() }]);
        assert!(rename_grants(&mut agents, &old, &moved, None, "me"));
        let Servers::Only(list) = &agents.keys[0].servers else { panic!() };
        assert_eq!((list[0].server.folder.as_str(), list[0].server.name.as_str(), list[0].start_path.as_str()), ("work", "b", "/x"));
        assert_eq!(agents.keys[0].hash, hash_secret("oconn_x"));
        assert_eq!(k.id, agents.keys[0].id);
        // pointing somewhere else is not a rename: the grant stays and no longer matches
        let mut other_host = moved.clone();
        other_host.name = "c".into();
        other_host.host = "elsewhere.example".into();
        assert!(!rename_grants(&mut agents, &moved, &other_host, None, "me"));
        // a deleted session takes its grants along
        assert!(drop_grants(&mut agents, &moved, None, "me"));
        let Servers::Only(list) = &agents.keys[0].servers else { panic!() };
        assert!(list.is_empty());
        // a session with a named credential while the vault is locked is matched loosely
        let mut cred = sess(Kind::Sftp, "web", "z");
        cred.credential = "cred".into();
        let mut granted = cred.clone();
        granted.user = "real".into();
        agents.keys[0].servers = Servers::Only(vec![ServerGrant { server: ServerRef::of(&granted, "me"), start_path: String::new() }]);
        let mut cred2 = cred.clone();
        cred2.name = "z2".into();
        assert!(rename_grants(&mut agents, &cred, &cred2, None, "me"));
        assert!(drop_grants(&mut agents, &cred2, None, "me"));
    }

    #[test]
    fn a_new_key_needs_the_open_vault_whenever_one_exists() {
        // a vault exists but is locked: unlock first, even when no session needs a password right now
        assert_eq!(new_key_need(true, false, false), VaultNeed::Unlock);
        assert_eq!(new_key_need(true, true, false), VaultNeed::Ready);
        assert_eq!(new_key_need(false, false, false), VaultNeed::Ready);
        assert_eq!(new_key_need(false, false, true), VaultNeed::NoVault);
    }

    #[test]
    fn saving_a_key_needs_the_open_vault_whenever_one_exists() {
        assert!(save_needs_unlock(true, false));
        assert!(!save_needs_unlock(true, true));
        assert!(!save_needs_unlock(false, false));
    }

    #[test]
    fn saving_a_key_that_was_deleted_meanwhile_writes_nothing() {
        let mut agents = Agents::default();
        let k = agents.add("one", "oconn_x");
        let mut edited = k.clone();
        edited.name = "renamed".into();
        edited.hash = "forged".into();
        apply_edit(&mut agents, edited.clone()).unwrap();
        assert_eq!(agents.keys[0].name, "renamed");
        assert_eq!(agents.keys[0].hash, hash_secret("oconn_x"));
        agents.keys.clear();
        assert!(apply_edit(&mut agents, edited).is_err());
        assert!(agents.keys.is_empty());
    }

    #[test]
    fn the_editor_remembers_the_session_it_opened_with() {
        let s = sess(Kind::Sftp, "web", "a");
        let ed = crate::app::Editor::open(Some(3), s.clone());
        assert_eq!(ed.orig.as_ref().map(|o| (o.folder.as_str(), o.name.as_str())), Some(("web", "a")));
        assert!(crate::app::Editor::open(None, s).orig.is_none());
    }

    #[test]
    fn the_token_is_dropped_with_everything_half_done() {
        let mut st = AgentsUi::default();
        st.fresh = Some(Fresh { name: "k".into(), token: "oconn_secret".into() });
        st.pending = Some(Pending::WaitVault("k".into()));
        st.edit = Some(AgentKey::new(1, "k", "x"));
        st.forget_secrets();
        assert!(st.fresh.is_none() && st.pending.is_none() && st.edit.is_none());
    }

    #[test]
    fn a_failed_vault_save_does_not_keep_the_data_key() {
        let mut v = Vault::create("master").unwrap();
        let dk = secrets::new_data_key();
        assert!(store_data_key(&mut v, 7, &dk, &Servers::All, |_| Err("disk full".into())).is_err());
        assert!(secrets::data_key_of(&v, 7).is_none());
        store_data_key(&mut v, 7, &dk, &Servers::All, |_| Ok(())).unwrap();
        assert!(secrets::data_key_of(&v, 7).is_some());
    }

    #[test]
    fn keys_without_data_key_are_flagged_only_while_the_vault_is_open() {
        let mut v = Vault::create("master").unwrap();
        assert!(lacks_data_key(Some(&v), 5));
        secrets::put_data_key(&mut v, 5, &secrets::new_data_key(), &Servers::All);
        assert!(!lacks_data_key(Some(&v), 5));
        assert!(!lacks_data_key(None, 5));
        // kept by an earlier version without its servers: flagged until saved once
        assert!(!lacks_kept_servers(Some(&v), 5));
        v.data.agent_keys[0].servers = None;
        assert!(lacks_kept_servers(Some(&v), 5));
        assert!(!lacks_kept_servers(None, 5));
    }
}

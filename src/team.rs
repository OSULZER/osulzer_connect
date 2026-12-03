//! Team connections: one computer shares session folders, the others take them over.
//!
//! The sharing computer writes one file to a place all of them reach (a network drive, a cloud
//! folder). The file holds only ciphertext under the team password: the folders, their sessions
//! and the passwords of those sessions. A computer that takes the file over gets ordinary
//! sessions (marked with the team's id) under a folder named after the team, and the passwords
//! in its own vault. Every sync replaces what came from that team and touches nothing else.

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit};
use serde::{Deserialize, Serialize};

use crate::session::Session;
use crate::store::Store;
use crate::vault::{Credential, PwEntry, Vault, hex, unhex};

/// What this computer shares with the team.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Share {
    pub name: String,
    /// A random id, so a file of another team at the same place is told apart.
    pub id: String,
    /// The team file.
    pub path: String,
    /// Everything, or only `folders` (with their sub-folders).
    pub all: bool,
    pub folders: Vec<String>,
    /// The fingerprint of what was last written (nothing is written while it stays the same).
    pub written: String,
}

/// A team file this computer takes over.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub path: String,
    /// The folders the last sync created here.
    pub folders: Vec<String>,
    /// The vault passwords the last sync brought (as `pwui::entry_key`).
    pub pw_keys: Vec<String>,
    /// The fingerprint of the contents last taken over.
    pub stamp: String,
    /// When that was (seconds since 1970).
    pub last_sync: i64,
    /// Why the last try failed (not stored).
    #[serde(skip)]
    pub error: String,
    /// The stored team password no longer opens the file (not stored).
    #[serde(skip)]
    pub wrong_password: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct TeamState {
    pub share: Option<Share>,
    pub subs: Vec<Subscription>,
}

/// What a team file carries, readable only with the team password.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Contents {
    pub team: String,
    /// Folder paths and their colours.
    pub folders: Vec<(String, Option<[u8; 3]>)>,
    pub sessions: Vec<Session>,
    pub passwords: Vec<PwEntry>,
    pub credentials: Vec<Credential>,
}

/// The readable head of a team file.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
struct TeamFile {
    format: u32,
    team: String,
    name: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
    nonce: String,
    data: String,
}

#[derive(Debug, PartialEq)]
pub enum OpenError {
    /// Not a team file, or cut off.
    Damaged,
    WrongPassword,
    /// A file of another team than the one subscribed to.
    OtherTeam,
}

/// The name under which a team's password is kept in the vault's credentials.
pub fn credential_name(id: &str) -> String {
    format!("Team {id}")
}

pub fn new_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    hex(&b)
}

/// The top folder the sessions of a team hang under on the computers that take them over.
pub fn top_folder(name: &str) -> String {
    let n = name.replace('/', "-");
    let n = n.trim();
    if n.is_empty() { "Team".into() } else { n.to_string() }
}

fn under(folder: &str, top: &str) -> bool {
    folder == top || folder.strip_prefix(top).is_some_and(|rest| rest.starts_with('/'))
}

impl Share {
    /// Whether sessions of this folder are shared.
    pub fn covers(&self, folder: &str) -> bool {
        self.all || self.folders.iter().any(|f| under(folder, f))
    }
}

impl TeamState {
    /// Whether a folder of the session tree belongs to a team this computer takes over.
    pub fn owns_folder(&self, folder: &str) -> bool {
        self.subs.iter().any(|s| under(folder, &top_folder(&s.name)))
    }
}

/// What this computer shares right now: the sessions of the shared folders that are its own
/// (nothing taken over from another team is passed on), with their passwords from the vault.
pub fn collect(store: &Store, vault: &Vault, share: &Share) -> Contents {
    let sessions: Vec<Session> = store.sessions.iter().filter(|s| s.team.is_empty() && share.covers(&s.folder)).cloned().collect();
    let mut folders: Vec<String> = store.folders.iter().filter(|f| share.covers(f) && !store.team.owns_folder(f)).cloned().collect();
    for s in &sessions {
        // every folder on the way down, so colours of parent folders come along
        let mut path = String::new();
        for part in s.folder.split('/').filter(|p| !p.is_empty()) {
            path = if path.is_empty() { part.to_string() } else { format!("{path}/{part}") };
            if share.covers(&path) && !folders.contains(&path) {
                folders.push(path.clone());
            }
        }
    }
    folders.sort();
    let mut passwords: Vec<PwEntry> = vec![];
    let mut credentials: Vec<Credential> = vec![];
    for s in &sessions {
        if let Some(e) = vault.find(s.kind.label(), &s.user, &s.host, s.port) {
            if !passwords.contains(e) {
                passwords.push(e.clone());
            }
        }
        if let Some(c) = vault.credential(&s.credential) {
            if !credentials.contains(c) {
                credentials.push(c.clone());
            }
        }
    }
    let folders = folders.into_iter().map(|f| (f.clone(), store.folder_colors.get(&f).copied())).collect();
    Contents { team: share.id.clone(), folders, sessions, passwords, credentials }
}

/// A short value that changes when the contents change.
pub fn fingerprint(c: &Contents) -> String {
    use sha2::Digest;
    let text = serde_json::to_vec(c).unwrap_or_default();
    hex(&sha2::Sha256::digest(&text)[..16])
}

/// The text of a team file: the contents under the team password.
pub fn seal(c: &Contents, name: &str, password: &str) -> Result<String, String> {
    let mut salt = [0u8; 16];
    let mut n = [0u8; 12];
    getrandom::getrandom(&mut salt).map_err(|e| e.to_string())?;
    getrandom::getrandom(&mut n).map_err(|e| e.to_string())?;
    let (m, t, p) = crate::vault::COSTS;
    let key = zeroize::Zeroizing::new(crate::vault::derive(password, &salt, m, t, p)?);
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(|e| e.to_string())?;
    let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).map_err(|_| "nonce".to_string())?;
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(c).map_err(|e| e.to_string())?);
    let ct = cipher.encrypt(&nonce, plain.as_slice()).map_err(|_| "encrypt".to_string())?;
    let f = TeamFile { format: 1, team: c.team.clone(), name: name.to_string(), m_cost: m, t_cost: t, p_cost: p, salt: hex(&salt), nonce: hex(&n), data: hex(&ct) };
    serde_json::to_string_pretty(&f).map_err(|e| e.to_string())
}

/// The team's id and name as the file states them, without the password.
#[cfg(test)]
pub fn head(text: &str) -> Option<(String, String)> {
    let f: TeamFile = serde_json::from_str(text).ok()?;
    (f.format == 1 && !f.team.is_empty() && !f.data.is_empty()).then_some((f.team, f.name))
}

/// Opens a team file. `expect`: the team subscribed to (None when it is added).
pub fn open(text: &str, password: &str, expect: Option<&str>) -> Result<(String, Contents), OpenError> {
    let f: TeamFile = serde_json::from_str(text).map_err(|_| OpenError::Damaged)?;
    if f.format != 1 || f.team.is_empty() || f.m_cost > crate::vault::MAX_M_COST {
        return Err(OpenError::Damaged);
    }
    if expect.is_some_and(|id| id != f.team) {
        return Err(OpenError::OtherTeam);
    }
    let bytes = |s: &str| unhex(s).map_err(|_| OpenError::Damaged);
    let key = zeroize::Zeroizing::new(crate::vault::derive(password, &bytes(&f.salt)?, f.m_cost, f.t_cost, f.p_cost).map_err(|_| OpenError::Damaged)?);
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(|_| OpenError::Damaged)?;
    let n = bytes(&f.nonce)?;
    let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).map_err(|_| OpenError::Damaged)?;
    let plain = zeroize::Zeroizing::new(cipher.decrypt(&nonce, bytes(&f.data)?.as_ref()).map_err(|_| OpenError::WrongPassword)?);
    let c: Contents = serde_json::from_slice(&plain).map_err(|_| OpenError::Damaged)?;
    // the readable head is not protected: the id inside is the one that counts
    if c.team != f.team {
        return Err(OpenError::Damaged);
    }
    Ok((f.name, c))
}

fn same_place(a: &Session, b: &Session) -> bool {
    a.kind == b.kind && a.name == b.name && a.folder == b.folder && a.host == b.host && a.user == b.user && a.port == b.port
}

/// Takes the contents of a team file over: what the last sync brought from this team is replaced,
/// nothing else is touched. Returns the team sessions that are gone now (for the access keys
/// that named them).
pub fn apply(store: &mut Store, vault: &mut Vault, sub: &mut Subscription, c: &Contents) -> Vec<Session> {
    let top = top_folder(&sub.name);
    let (old, own): (Vec<Session>, Vec<Session>) = std::mem::take(&mut store.sessions).into_iter().partition(|s| s.team == sub.id);
    store.sessions = own;
    for f in &sub.folders {
        store.folders.retain(|x| x != f);
        store.folder_colors.remove(f);
    }
    let place = |f: &str| if f.is_empty() { top.clone() } else { format!("{top}/{f}") };
    let mut folders = vec![];
    if !c.sessions.is_empty() || !c.folders.is_empty() {
        folders.push(top.clone());
    }
    for (f, color) in &c.folders {
        let path = place(f);
        if let Some(rgb) = color {
            store.folder_colors.insert(path.clone(), *rgb);
        }
        folders.push(path);
    }
    for f in &folders {
        if !store.folders.contains(f) {
            store.folders.push(f.clone());
        }
    }
    let new: Vec<Session> = c.sessions.iter().map(|s| Session { folder: place(&s.folder), team: sub.id.clone(), ..s.clone() }).collect();
    let gone: Vec<Session> = old.into_iter().filter(|o| !new.iter().any(|n| same_place(o, n))).collect();
    store.sessions.extend(new);

    let key = crate::pwui::entry_key;
    let keys: Vec<String> = c.passwords.iter().map(key).collect();
    for e in &c.passwords {
        vault.put(e.clone());
    }
    // a password the team no longer shares goes, unless a session of this computer's own uses it
    let own_keys: Vec<String> = store.sessions.iter().filter(|s| s.team.is_empty()).map(|s| key(&crate::pwui::entry_for(s))).collect();
    for stale in sub.pw_keys.iter().filter(|k| !keys.contains(k) && !own_keys.contains(k)) {
        vault.data.passwords.retain(|e| &key(e) != stale);
    }
    for cr in &c.credentials {
        vault.data.credentials.retain(|x| x.name != cr.name);
        vault.data.credentials.push(cr.clone());
    }
    sub.folders = folders;
    sub.pw_keys = keys;
    sub.stamp = fingerprint(c);
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Kind;

    fn sess(folder: &str, name: &str) -> Session {
        Session { name: name.into(), folder: folder.into(), kind: Kind::Ftp, host: format!("{name}.example.com"), port: 21, user: "web".into(), ..Session::default() }
    }

    fn pw(s: &Session, password: &str) -> PwEntry {
        PwEntry { password: password.into(), ..crate::pwui::entry_for(s) }
    }

    fn source() -> (Store, Vault) {
        let mut store = Store::default();
        store.sessions = vec![sess("Kunden", "a"), sess("Kunden/Wien", "b"), sess("Privat", "c"), sess("", "d")];
        store.folders = vec!["Kunden/Leer".into(), "Privat/Leer".into()];
        store.folder_colors.insert("Kunden".into(), [1, 2, 3]);
        let mut vault = Vault::create_without_master().unwrap();
        vault.put(pw(&store.sessions[0], "geheim-a"));
        vault.put(pw(&store.sessions[2], "geheim-c"));
        (store, vault)
    }

    #[test]
    fn only_the_chosen_folders_and_their_sub_folders_are_shared() {
        let (store, vault) = source();
        let share = Share { id: "t1".into(), folders: vec!["Kunden".into()], ..Share::default() };
        assert!(share.covers("Kunden") && share.covers("Kunden/Wien") && !share.covers("Kundenstamm") && !share.covers(""));
        let c = collect(&store, &vault, &share);
        let names: Vec<&str> = c.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(c.passwords.len(), 1, "only the passwords of shared sessions");
        assert_eq!(c.passwords[0].password, "geheim-a");
        let folders: Vec<&str> = c.folders.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(folders, ["Kunden", "Kunden/Leer", "Kunden/Wien"]);
        assert_eq!(c.folders[0].1, Some([1, 2, 3]));
    }

    #[test]
    fn sharing_everything_takes_every_own_session_but_nothing_taken_over_from_a_team() {
        let (mut store, vault) = source();
        store.sessions.push(Session { team: "other".into(), ..sess("Fremd", "x") });
        store.team.subs.push(Subscription { id: "other".into(), name: "Fremd".into(), ..Subscription::default() });
        store.folders.push("Fremd/Leer".into());
        let c = collect(&store, &vault, &Share { id: "t1".into(), all: true, ..Share::default() });
        let names: Vec<&str> = c.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
        assert!(!c.folders.iter().any(|f| f.0.starts_with("Fremd")));
    }

    #[test]
    fn a_team_file_shows_nothing_and_opens_only_with_the_team_password() {
        let (store, vault) = source();
        let c = collect(&store, &vault, &Share { id: "t1".into(), all: true, ..Share::default() });
        let text = seal(&c, "Büro", "team-passwort").unwrap();
        assert!(!text.contains("geheim-a") && !text.contains("example.com"), "passwords and servers are not readable");
        assert_eq!(head(&text), Some(("t1".into(), "Büro".into())));
        let (name, back) = open(&text, "team-passwort", Some("t1")).unwrap();
        assert_eq!((name.as_str(), &back), ("Büro", &c));
        assert_eq!(open(&text, "falsch", Some("t1")).unwrap_err(), OpenError::WrongPassword);
        assert_eq!(open(&text, "team-passwort", Some("t2")).unwrap_err(), OpenError::OtherTeam);
        assert_eq!(open(&text[..text.len() / 2], "team-passwort", None).unwrap_err(), OpenError::Damaged);
        assert_eq!(open("{}", "team-passwort", None).unwrap_err(), OpenError::Damaged);
        assert_eq!(head("not a team file"), None);
    }

    #[test]
    fn taking_over_replaces_what_came_from_the_team_and_nothing_else() {
        let (src, src_vault) = source();
        let share = Share { id: "t1".into(), folders: vec!["Kunden".into()], ..Share::default() };
        let c = collect(&src, &src_vault, &share);

        let mut store = Store::default();
        let own = sess("Meine", "eigen");
        store.sessions.push(own.clone());
        store.folders.push("Meine/Leer".into());
        let mut vault = Vault::create_without_master().unwrap();
        vault.put(pw(&own, "meins"));
        let mut sub = Subscription { id: "t1".into(), name: "Büro".into(), ..Subscription::default() };

        let gone = apply(&mut store, &mut vault, &mut sub, &c);
        assert!(gone.is_empty());
        let at: Vec<(&str, &str, &str)> = store.sessions.iter().map(|s| (s.folder.as_str(), s.name.as_str(), s.team.as_str())).collect();
        assert_eq!(at, [("Meine", "eigen", ""), ("Büro/Kunden", "a", "t1"), ("Büro/Kunden/Wien", "b", "t1")]);
        assert!(store.folders.contains(&"Büro/Kunden/Leer".to_string()) && store.folders.contains(&"Meine/Leer".to_string()));
        assert_eq!(store.folder_colors.get("Büro/Kunden"), Some(&[1, 2, 3]));
        assert_eq!(vault.find("FTP", "web", "a.example.com", 21).unwrap().password, "geheim-a");
        assert_eq!(vault.find("FTP", "web", "eigen.example.com", 21).unwrap().password, "meins");
        assert!(store.team.subs.is_empty(), "the caller keeps the subscription");

        // the same again changes nothing
        let before = store.sessions.clone();
        assert!(apply(&mut store, &mut vault, &mut sub, &c).is_empty());
        assert_eq!(store.sessions, before);

        // the source drops a server: its session and password go, the own ones stay
        let mut less = c.clone();
        less.sessions.retain(|s| s.name != "a");
        less.passwords.clear();
        let gone = apply(&mut store, &mut vault, &mut sub, &less);
        assert_eq!(gone.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(vault.find("FTP", "web", "a.example.com", 21).is_none());
        assert_eq!(vault.find("FTP", "web", "eigen.example.com", 21).unwrap().password, "meins");
        assert_eq!(store.sessions.iter().filter(|s| s.team == "t1").count(), 1);

        // the subscription ends: nothing of the team is left, the own session is
        apply(&mut store, &mut vault, &mut sub, &Contents::default());
        assert_eq!(store.sessions, [own]);
        assert!(!store.folders.iter().any(|f| f.starts_with("Büro")));
        assert!(store.folder_colors.is_empty());
    }

    #[test]
    fn a_team_password_stays_when_an_own_session_uses_the_same_login() {
        let (src, src_vault) = source();
        let c = collect(&src, &src_vault, &Share { id: "t1".into(), folders: vec!["Kunden".into()], ..Share::default() });
        let mut store = Store::default();
        // the person's own session to the same server and user
        store.sessions.push(sess("Meine", "a"));
        let mut vault = Vault::create_without_master().unwrap();
        let mut sub = Subscription { id: "t1".into(), name: "Büro".into(), ..Subscription::default() };
        apply(&mut store, &mut vault, &mut sub, &c);
        apply(&mut store, &mut vault, &mut sub, &Contents::default());
        assert_eq!(vault.find("FTP", "web", "a.example.com", 21).unwrap().password, "geheim-a");
    }

    #[test]
    fn the_team_folder_never_holds_a_slash_and_is_never_empty() {
        assert_eq!(top_folder("Büro/Wien "), "Büro-Wien");
        assert_eq!(top_folder("  "), "Team");
        let st = TeamState { subs: vec![Subscription { name: "Büro".into(), ..Subscription::default() }], ..TeamState::default() };
        assert!(st.owns_folder("Büro") && st.owns_folder("Büro/Kunden") && !st.owns_folder("Büros") && !st.owns_folder("Meine"));
    }
}

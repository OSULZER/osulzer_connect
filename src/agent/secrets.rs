//! Passwords an agent key may use, sealed with the key's token (agent-secrets.json).
//! Per key a random data key seals the passwords; the data key itself is sealed with a key derived from the
//! token, and a copy lives in the unlocked vault so the app can re-seal after a password changed.

use crate::agent::grant::{AgentKey, Agents, ServerRef, Servers};
use crate::session::Session;
use crate::vault::{AgentKeyData, Vault, hex, unhex};
use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FILE: &str = "agent-secrets.json";

/// The error of `logins_for` when nothing is sealed for the key (not damaged, just no passwords yet).
pub const NO_ENTRY: &str = "no passwords are sealed for this key";

/// One server and the password to log in with.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Login {
    pub server: ServerRef,
    pub password: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login").field("server", &self.server).field("password", &"***").finish()
    }
}

pub fn path() -> PathBuf {
    crate::store::config_dir().join(FILE)
}

/// A nonce and ciphertext, both hex.
#[derive(Serialize, Deserialize, Clone)]
struct Sealed {
    nonce: String,
    data: String,
}

/// What the file holds for one key.
#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    /// The data key sealed with a key derived from the token.
    token_box: Sealed,
    /// The logins (JSON) sealed with the data key.
    logins_box: Sealed,
}

type File = BTreeMap<String, Entry>;

const CONTEXT: &[u8] = b"osulzer-connect agent v1";

fn token_key(token: &str) -> Result<[u8; 32], String> {
    let mut okm = [0u8; 32];
    Hkdf::<Sha256>::new(None, token.as_bytes()).expand(CONTEXT, &mut okm).map_err(|e| e.to_string())?;
    Ok(okm)
}

fn seal(key: &[u8; 32], plain: &[u8]) -> Result<Sealed, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let mut n = [0u8; 12];
    getrandom::getrandom(&mut n).map_err(|e| e.to_string())?;
    let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).map_err(|_| "bad nonce".to_string())?;
    let ct = cipher.encrypt(&nonce, plain).map_err(|_| "encryption failed".to_string())?;
    Ok(Sealed { nonce: hex(&n), data: hex(&ct) })
}

fn open(key: &[u8; 32], b: &Sealed) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let n = unhex(&b.nonce)?;
    let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).map_err(|_| "agent secrets are damaged".to_string())?;
    cipher.decrypt(&nonce, unhex(&b.data)?.as_ref()).map_err(|_| "the token does not open these passwords".to_string())
}

fn read_file(dir: &Path) -> Result<File, String> {
    match std::fs::read_to_string(dir.join(FILE)) {
        Ok(t) => serde_json::from_str(&t).map_err(|_| "agent secrets are damaged".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Write the whole file through a temporary file, so a crash never leaves half a file.
fn write_file(dir: &Path, f: &File) -> Result<(), String> {
    crate::store::write_whole(&dir.join(FILE), &serde_json::to_string_pretty(f).map_err(|e| e.to_string())?, true)
}

fn bytes32(v: Vec<u8>) -> Result<[u8; 32], String> {
    v.try_into().map_err(|_| "agent secrets are damaged".to_string())
}

pub fn new_data_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    getrandom::getrandom(&mut k).expect("system random generator");
    k
}

/// The data key the vault holds for a key.
pub fn data_key_of(vault: &Vault, id: u64) -> Option<[u8; 32]> {
    let e = vault.data.agent_keys.iter().find(|e| e.id == id)?;
    bytes32(unhex(&e.data_key).ok()?).ok()
}

/// The servers the person granted a key, as the vault keeps them (None = nothing kept: nothing is sealed).
pub fn vault_servers(vault: &Vault, id: u64) -> Option<&Servers> {
    vault.data.agent_keys.iter().find(|e| e.id == id)?.servers.as_ref()
}

/// Remember a key's data key and granted servers in the vault (the caller saves the vault).
pub fn put_data_key(vault: &mut Vault, id: u64, key: &[u8; 32], servers: &Servers) {
    vault.data.agent_keys.retain(|e| e.id != id);
    vault.data.agent_keys.push(AgentKeyData { id, data_key: hex(key), servers: Some(servers.clone()) });
}

/// The person saved a key: the vault keeps its servers from now on. False when the vault has no data key for it.
pub fn put_servers(vault: &mut Vault, id: u64, servers: &Servers) -> bool {
    match vault.data.agent_keys.iter_mut().find(|e| e.id == id) {
        Some(e) => {
            e.servers = Some(servers.clone());
            true
        }
        None => false,
    }
}

pub fn drop_data_key(vault: &mut Vault, id: u64) {
    vault.data.agent_keys.retain(|e| e.id != id);
}

pub fn write_for(key: &AgentKey, data_key: &[u8; 32], token: Option<&str>, logins: Vec<Login>) -> Result<(), String> {
    write_for_in(&crate::store::config_dir(), key, data_key, token, logins)
}

/// Seal the logins of a key. With a token the data key is sealed as well; without one the existing
/// `token_box` stays as it is.
pub fn write_for_in(dir: &Path, key: &AgentKey, data_key: &[u8; 32], token: Option<&str>, logins: Vec<Login>) -> Result<(), String> {
    let mut f = read_file(dir)?;
    let id = key.id.to_string();
    let token_box = match token {
        Some(t) => seal(&token_key(t)?, data_key)?,
        None => f.get(&id).ok_or("no sealed entry for this key yet")?.token_box.clone(),
    };
    let json = serde_json::to_vec(&logins).map_err(|e| e.to_string())?;
    f.insert(id, Entry { token_box, logins_box: seal(data_key, &json)? });
    write_file(dir, &f)
}

pub fn logins_for(key: &AgentKey, token: &str) -> Result<Vec<Login>, String> {
    logins_for_in(&crate::store::config_dir(), key, token)
}

pub fn logins_for_in(dir: &Path, key: &AgentKey, token: &str) -> Result<Vec<Login>, String> {
    let f = read_file(dir)?;
    let e = f.get(&key.id.to_string()).ok_or(NO_ENTRY)?;
    let data_key = bytes32(open(&token_key(token)?, &e.token_box)?)?;
    serde_json::from_slice(&open(&data_key, &e.logins_box)?).map_err(|_| "agent secrets are damaged".to_string())
}

/// True if the servers kept in the vault for a key include this one.
fn vault_allows(servers: &Servers, server: &ServerRef) -> bool {
    match servers {
        Servers::All => true,
        Servers::Only(list) => list.iter().any(|g| g.server.same(server)),
    }
}

/// The logins for the file servers the key may use: granted in `agents.json` and in the vault's copy of the key's
/// servers (the agent can rewrite `agents.json`, never the vault). A server whose session names a credential logs in
/// with that credential's user and password (so its `ServerRef` carries that user, as the connection will use it);
/// servers without a saved password are left out.
pub fn collect(key: &AgentKey, sessions: &[Session], vault: &Vault, default_login: &str) -> Vec<Login> {
    let Some(kept) = vault_servers(vault, key.id) else { return vec![] };
    let mut out: Vec<Login> = Vec::new();
    for s in sessions {
        if !s.kind.serves_files() {
            continue;
        }
        let mut eff = s.clone();
        let password = if !s.credential.is_empty() {
            match vault.credential(&s.credential) {
                Some(c) => {
                    eff.user = c.user.clone();
                    c.password.clone()
                }
                None => continue,
            }
        } else {
            let e = crate::pwui::entry_for(s);
            match vault.find(&e.protocol, &e.user, &e.server, e.port) {
                Some(e) => e.password.clone(),
                None => continue,
            }
        };
        if password.is_empty() {
            continue;
        }
        let server = ServerRef::of(&eff, default_login);
        if key.grant_for(&server).is_none() || !vault_allows(kept, &server) || out.iter().any(|l| l.server.same(&server)) {
            continue;
        }
        out.push(Login { server, password });
    }
    out
}

/// Re-seal the logins of every key whose data key the vault holds (needs no token). Keys without a sealed
/// entry yet are skipped; the first error is returned after all keys were tried.
pub fn refresh_all_in(dir: &Path, agents: &Agents, sessions: &[Session], vault: &Vault, default_login: &str) -> Result<(), String> {
    let mut first = Ok(());
    for key in &agents.keys {
        let Some(dk) = data_key_of(vault, key.id) else { continue };
        match read_file(dir) {
            Ok(f) if !f.contains_key(&key.id.to_string()) => continue,
            Err(e) => {
                first = first.and(Err(e));
                continue;
            }
            Ok(_) => {}
        }
        if let Err(e) = write_for_in(dir, key, &dk, None, collect(key, sessions, vault, default_login)) {
            first = first.and(Err(e));
        }
    }
    first
}

pub fn remove(id: u64) -> Result<(), String> {
    remove_in(&crate::store::config_dir(), id)
}

pub fn remove_in(dir: &Path, id: u64) -> Result<(), String> {
    let mut f = read_file(dir)?;
    if f.remove(&id.to_string()).is_some() {
        write_file(dir, &f)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Kind;
    use crate::agent::grant::{ServerGrant, Servers, new_secret};
    use crate::vault::PwEntry;

    fn tempdir() -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("oconn-secrets-{nanos}-{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sftp(name: &str, host: &str, user: &str) -> Session {
        Session { name: name.into(), folder: "web".into(), kind: Kind::Sftp, host: host.into(), port: 22, user: user.into(), ..Session::default() }
    }

    fn vault_with(sessions: &[(&Session, &str)]) -> Vault {
        let mut v = Vault::create("master").unwrap();
        for (s, pw) in sessions {
            let mut e = crate::pwui::entry_for(s);
            e.password = pw.to_string();
            v.put(e);
        }
        v
    }

    fn key_for(sessions: &[&Session], secret: &str) -> AgentKey {
        let mut k = AgentKey::new(1, "k", secret);
        k.servers = Servers::Only(sessions.iter().map(|s| ServerGrant { server: ServerRef::of(s, "me"), start_path: String::new() }).collect());
        k
    }

    #[test]
    fn token_decrypts_only_granted_servers() {
        let (a, b) = (sftp("a", "ha", "ua"), sftp("b", "hb", "ub"));
        let mut vault = vault_with(&[(&a, "pw-alpha-1"), (&b, "pw-beta-2")]);
        let token = new_secret();
        let key = key_for(&[&a], &token);
        let dir = tempdir();
        let dk = new_data_key();
        put_data_key(&mut vault, key.id, &dk, &key.servers);
        let logins = collect(&key, &[a.clone(), b.clone()], &vault, "me");
        assert_eq!(logins.len(), 1);
        write_for_in(&dir, &key, &dk, Some(&token), logins).unwrap();
        let got = logins_for_in(&dir, &key, &token).unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].server.same(&ServerRef::of(&a, "me")));
        assert_eq!(got[0].password, "pw-alpha-1");
        let file = std::fs::read_to_string(dir.join("agent-secrets.json")).unwrap();
        assert!(!file.contains("pw-alpha-1") && !file.contains("pw-beta-2"));
        assert!(!file.contains(&token));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forged_agents_json_never_widens_what_is_sealed() {
        let (a, b) = (sftp("a", "ha", "ua"), sftp("b", "hb", "ub"));
        let both = [a.clone(), b.clone()];
        let mut vault = vault_with(&[(&a, "pw-alpha-1"), (&b, "pw-beta-2")]);
        let token = new_secret();
        let key = key_for(&[&a], &token);
        let dir = tempdir();
        let dk = new_data_key();
        put_data_key(&mut vault, key.id, &dk, &key.servers);
        write_for_in(&dir, &key, &dk, Some(&token), collect(&key, &both, &vault, "me")).unwrap();
        // the agent rewrites agents.json: all servers
        let mut forged = key.clone();
        forged.servers = Servers::All;
        let agents = Agents { keys: vec![forged.clone()], next_id: 2 };
        refresh_all_in(&dir, &agents, &both, &vault, "me").unwrap();
        let got = logins_for_in(&dir, &forged, &token).unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].server.same(&ServerRef::of(&a, "me")));
        // the other way round: the vault allows all, agents.json only a: a server needs both
        put_data_key(&mut vault, key.id, &dk, &Servers::All);
        refresh_all_in(&dir, &Agents { keys: vec![key.clone()], next_id: 2 }, &both, &vault, "me").unwrap();
        assert_eq!(logins_for_in(&dir, &key, &token).unwrap().len(), 1);
        // an entry of an earlier build keeps no servers: nothing is sealed until the key is saved again
        vault.data.agent_keys[0].servers = None;
        refresh_all_in(&dir, &agents, &both, &vault, "me").unwrap();
        assert!(logins_for_in(&dir, &forged, &token).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_token_fails() {
        let a = sftp("a", "ha", "ua");
        let vault = vault_with(&[(&a, "pw")]);
        let token = new_secret();
        let key = key_for(&[&a], &token);
        let dir = tempdir();
        write_for_in(&dir, &key, &new_data_key(), Some(&token), collect(&key, &[a], &vault, "me")).unwrap();
        assert!(logins_for_in(&dir, &key, &new_secret()).is_err());
        // a key without an entry
        let mut other = key.clone();
        other.id = 99;
        assert!(logins_for_in(&dir, &other, &token).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_picks_up_changed_password_without_token() {
        let a = sftp("a", "ha", "ua");
        let mut vault = vault_with(&[(&a, "old-pw")]);
        let token = new_secret();
        let key = key_for(&[&a], &token);
        let dir = tempdir();
        let dk = new_data_key();
        put_data_key(&mut vault, key.id, &dk, &key.servers);
        assert_eq!(data_key_of(&vault, key.id), Some(dk));
        write_for_in(&dir, &key, &dk, Some(&token), collect(&key, std::slice::from_ref(&a), &vault, "me")).unwrap();
        // another key's entry must survive the refresh
        let mut other = key_for(&[&a], "oconn_other");
        other.id = 2;
        let odk = new_data_key();
        write_for_in(&dir, &other, &odk, Some("oconn_other"), vec![]).unwrap();

        let mut e = crate::pwui::entry_for(&a);
        e.password = "new-pw".into();
        vault.put(e);
        let agents = Agents { keys: vec![key.clone(), other.clone()], next_id: 3 };
        refresh_all_in(&dir, &agents, std::slice::from_ref(&a), &vault, "me").unwrap();
        assert_eq!(logins_for_in(&dir, &key, &token).unwrap()[0].password, "new-pw");
        assert!(logins_for_in(&dir, &other, "oconn_other").unwrap().is_empty());

        remove_in(&dir, key.id).unwrap();
        assert!(logins_for_in(&dir, &key, &token).is_err());
        assert!(logins_for_in(&dir, &other, "oconn_other").is_ok());
        drop_data_key(&mut vault, key.id);
        assert_eq!(data_key_of(&vault, key.id), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_vault_means_no_passwords() {
        let a = sftp("a", "ha", "ua");
        let vault = Vault::create("master").unwrap();
        let key = key_for(&[&a], "oconn_x");
        assert!(collect(&key, &[a], &vault, "me").is_empty());
    }

    #[test]
    fn named_credential_supplies_user_and_password() {
        let mut a = sftp("a", "ha", "stale");
        a.credential = "cred".into();
        let mut vault = Vault::create("master").unwrap();
        vault.data.credentials.push(crate::vault::Credential { name: "cred".into(), user: "real".into(), password: "cred-pw".into() });
        let mut eff = a.clone();
        eff.user = "real".into();
        let key = key_for(&[&eff], "oconn_x");
        put_data_key(&mut vault, key.id, &new_data_key(), &key.servers);
        let l = collect(&key, &[a], &vault, "me");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].server.user, "real");
        assert_eq!(l[0].password, "cred-pw");
    }

    #[test]
    fn other_kinds_and_empty_passwords_are_left_out() {
        let rdp = Session { kind: Kind::Rdp, ..sftp("r", "hr", "u") };
        let mut vault = vault_with(&[(&rdp, "x")]);
        vault.put(PwEntry { protocol: "SFTP".into(), ..PwEntry::default() });
        let mut key = AgentKey::new(1, "k", "oconn_x");
        key.servers = Servers::All;
        put_data_key(&mut vault, key.id, &new_data_key(), &Servers::All);
        assert!(collect(&key, &[rdp, sftp("a", "ha", "ua")], &vault, "me").is_empty());
    }
}

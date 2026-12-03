//! Password vault protected by a master password: saved session passwords (protocol, user,
//! server) and named credentials (name, user, password).
//! The file holds only ciphertext: key = Argon2id(master password, random salt), data sealed
//! with AES-256-GCM.
//!
//! The person may do without a master password. Then the key stands in the file itself
//! (`open_key`): the vault opens without a question, and whoever can read the file can read
//! the passwords.

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit};
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct PwEntry {
    pub protocol: String,
    pub user: String,
    pub server: String,
    pub port: u16,
    pub password: String,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Credential {
    pub name: String,
    pub user: String,
    pub password: String,
}

// Printed for a log or a failed comparison, an entry shows who and where, never the password.
impl std::fmt::Debug for PwEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PwEntry").field("protocol", &self.protocol).field("user", &self.user).field("server", &self.server).field("port", &self.port).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential").field("name", &self.name).field("user", &self.user).finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct VaultData {
    pub passwords: Vec<PwEntry>,
    pub credentials: Vec<Credential>,
    /// Per agent key: its data key and granted servers, so the unlocked app can re-seal the key's passwords.
    pub agent_keys: Vec<AgentKeyData>,
}

/// What the vault keeps for one access key.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "AgentKeyForm")]
pub struct AgentKeyData {
    pub id: u64,
    /// The data key in hex.
    pub data_key: String,
    /// The servers as the person saved them in the window. Only these are ever sealed: `agents.json` can be changed
    /// by any program of the same user, the agent too. None = written before the servers were kept here: nothing
    /// is sealed until the person saves the key again.
    pub servers: Option<crate::agent::grant::Servers>,
}

/// The forms found in vault files: the current one, and (key id, data key) of earlier test builds.
#[derive(Deserialize)]
#[serde(untagged)]
enum AgentKeyForm {
    Full {
        id: u64,
        data_key: String,
        #[serde(default)]
        servers: Option<crate::agent::grant::Servers>,
    },
    Old(u64, String),
}

impl From<AgentKeyForm> for AgentKeyData {
    fn from(f: AgentKeyForm) -> Self {
        match f {
            AgentKeyForm::Full { id, data_key, servers } => AgentKeyData { id, data_key, servers },
            AgentKeyForm::Old(id, data_key) => AgentKeyData { id, data_key, servers: None },
        }
    }
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    kdf: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
    nonce: String,
    data: String,
    /// Without a master password: the key itself, in hex. Empty with a master password.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    open_key: String,
}

/// An unlocked vault: its contents and the key derived from the master password.
pub struct Vault {
    pub data: VaultData,
    key: [u8; 32],
    salt: [u8; 16],
    /// The Argon2 costs the key was derived with (memory, time, parallelism): written back
    /// with the file, so the header always matches the key that sealed it.
    cost: (u32, u32, u32),
    /// No master password protects it: the key is written into the file.
    open: bool,
}

/// More memory than this for the key derivation is a damaged (or hostile) file, not a setting.
pub(crate) const MAX_M_COST: u32 = 1024 * 1024;

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return Err(t("pw.vault.damaged").into());
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| t("pw.vault.damaged").to_string())).collect()
}

const M_COST: u32 = 19456;
const T_COST: u32 = 2;
const P_COST: u32 = 1;
/// The costs a key is derived with when something is sealed anew (memory, time, parallelism).
pub(crate) const COSTS: (u32, u32, u32) = (M_COST, T_COST, P_COST);

pub(crate) fn derive(master: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Result<[u8; 32], String> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| e.to_string())?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = [0u8; 32];
    a.hash_password_into(master.as_bytes(), salt, &mut key).map_err(|e| e.to_string())?;
    Ok(key)
}

pub fn path() -> std::path::PathBuf {
    crate::store::config_dir().join("passwords.vault")
}

pub fn exists() -> bool {
    path().is_file()
}

/// How strong a master password looks (0..=4), for the strength bar.
pub fn strength(pw: &str) -> u8 {
    let mut score = 0u8;
    if pw.chars().count() >= 8 {
        score += 1;
    }
    if pw.chars().count() >= 12 {
        score += 1;
    }
    let classes = [pw.chars().any(|c| c.is_lowercase()), pw.chars().any(|c| c.is_uppercase()), pw.chars().any(|c| c.is_ascii_digit()), pw.chars().any(|c| !c.is_alphanumeric())];
    let n = classes.iter().filter(|x| **x).count();
    if n >= 2 {
        score += 1;
    }
    if n >= 3 {
        score += 1;
    }
    if pw.is_empty() { 0 } else { score.max(1) }
}

// A vault that goes away (the app is locked or ends) leaves no key and no password in memory.
impl Drop for Vault {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl Vault {
    /// Overwrites the key and every secret in the contents. Copies handed out before (a password
    /// in an open connection or a text field) are not reached by this.
    fn wipe(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        for p in &mut self.data.passwords {
            p.password.zeroize();
        }
        for c in &mut self.data.credentials {
            c.password.zeroize();
        }
        for k in &mut self.data.agent_keys {
            k.data_key.zeroize();
        }
    }

    /// A new, empty vault for a master password (written by `save`).
    pub fn create(master: &str) -> Result<Vault, String> {
        let mut salt = [0u8; 16];
        getrandom::getrandom(&mut salt).map_err(|e| e.to_string())?;
        let key = derive(master, &salt, M_COST, T_COST, P_COST)?;
        Ok(Vault { data: VaultData::default(), key, salt, cost: (M_COST, T_COST, P_COST), open: false })
    }

    /// A new, empty vault without a master password (written by `save`).
    pub fn create_without_master() -> Result<Vault, String> {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
        Ok(Vault { data: VaultData::default(), key, salt: [0u8; 16], cost: (0, 0, 0), open: true })
    }

    /// Whether no master password protects this vault.
    pub fn without_master(&self) -> bool {
        self.open
    }

    /// The saved vault, if it needs no master password. None: there is none, or it needs one.
    pub fn open_without_master() -> Option<Result<Vault, String>> {
        let text = std::fs::read_to_string(path()).ok()?;
        Self::open_text_without_master(&text)
    }

    fn open_text_without_master(text: &str) -> Option<Result<Vault, String>> {
        let f: VaultFile = serde_json::from_str(text).ok()?;
        if f.open_key.is_empty() {
            return None;
        }
        Some(Self::open_text("", text))
    }

    /// From now on no master password protects the vault: sealed anew under a key that is
    /// written into the file.
    pub fn remove_master(&mut self) -> Result<(), String> {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
        let before = (self.key, self.salt, self.cost, self.open);
        (self.key, self.salt, self.cost, self.open) = (key, [0u8; 16], (0, 0, 0), true);
        let r = self.save();
        if r.is_err() {
            // the file still holds the old form: stay with it
            (self.key, self.salt, self.cost, self.open) = before;
        }
        r
    }

    pub fn open(master: &str) -> Result<Vault, String> {
        let text = std::fs::read_to_string(path()).map_err(|e| tf("pw.vault.read_failed", &[("err", &e)]))?;
        Self::open_text(master, &text)
    }

    fn open_text(master: &str, text: &str) -> Result<Vault, String> {
        let f: VaultFile = serde_json::from_str(text).map_err(|_| t("pw.vault.damaged").to_string())?;
        let salt_v = unhex(&f.salt)?;
        let mut salt = [0u8; 16];
        if salt_v.len() != 16 {
            return Err(t("pw.vault.damaged").into());
        }
        salt.copy_from_slice(&salt_v);
        if f.m_cost > MAX_M_COST {
            return Err(t("pw.vault.damaged").into());
        }
        let open = !f.open_key.is_empty();
        let key = if open {
            let k = zeroize::Zeroizing::new(unhex(&f.open_key)?);
            <[u8; 32]>::try_from(&k[..]).map_err(|_| t("pw.vault.damaged").to_string())?
        } else {
            derive(master, &salt, f.m_cost, f.t_cost, f.p_cost)?
        };
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
        let nonce_v = unhex(&f.nonce)?;
        let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&nonce_v[..]).map_err(|_| t("pw.vault.damaged").to_string())?;
        // the readable contents live only until they are parsed
        let plain = zeroize::Zeroizing::new(cipher.decrypt(&nonce, unhex(&f.data)?.as_ref()).map_err(|_| t("pw.vault.wrong_master").to_string())?);
        let data: VaultData = serde_json::from_slice(&plain).map_err(|_| t("pw.vault.damaged").to_string())?;
        Ok(Vault { data, key, salt, cost: (f.m_cost, f.t_cost, f.p_cost), open })
    }

    fn seal(&self) -> Result<String, String> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|e| e.to_string())?;
        let mut n = [0u8; 12];
        getrandom::getrandom(&mut n).map_err(|e| e.to_string())?;
        let nonce = aes_gcm::aead::Nonce::<Aes256Gcm>::try_from(&n[..]).map_err(|_| t("pw.vault.encrypt_failed").to_string())?;
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&self.data).map_err(|e| e.to_string())?);
        let ct = cipher.encrypt(&nonce, plain.as_slice()).map_err(|_| t("pw.vault.encrypt_failed").to_string())?;
        let (kdf, open_key) = if self.open { ("none", hex(&self.key)) } else { ("argon2id", String::new()) };
        let f = VaultFile { version: 1, kdf: kdf.into(), m_cost: self.cost.0, t_cost: self.cost.1, p_cost: self.cost.2, salt: hex(&self.salt), nonce: hex(&n), data: hex(&ct), open_key };
        serde_json::to_string_pretty(&f).map_err(|e| e.to_string())
    }

    pub fn save(&self) -> Result<(), String> {
        let text = self.seal()?;
        crate::store::write_whole(&path(), &text, true)
    }

    /// Re-encrypt everything under a new master password.
    pub fn change_master(&mut self, master: &str) -> Result<(), String> {
        getrandom::getrandom(&mut self.salt).map_err(|e| e.to_string())?;
        self.key = derive(master, &self.salt, M_COST, T_COST, P_COST)?;
        // a vault that had no master password has one from now on
        self.cost = (M_COST, T_COST, P_COST);
        self.open = false;
        self.save()
    }

    pub fn find(&self, protocol: &str, user: &str, server: &str, port: u16) -> Option<&PwEntry> {
        self.data.passwords.iter().find(|e| e.protocol == protocol && e.user == user && e.server.eq_ignore_ascii_case(server) && (e.port == port || e.port == 0))
    }

    /// Add or replace a saved password.
    pub fn put(&mut self, e: PwEntry) {
        self.data.passwords.retain(|x| !(x.protocol == e.protocol && x.user == e.user && x.server.eq_ignore_ascii_case(&e.server) && x.port == e.port));
        self.data.passwords.push(e);
    }

    pub fn credential(&self, name: &str) -> Option<&Credential> {
        self.data.credentials.iter().find(|c| c.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vault_that_is_locked_keeps_no_secret() {
        let mut v = Vault::create("master-pw").unwrap();
        v.data.passwords.push(PwEntry { protocol: "ssh".into(), user: "u".into(), server: "h".into(), port: 22, password: "geheim-1".into() });
        v.data.credentials.push(Credential { name: "c".into(), user: "u".into(), password: "geheim-2".into() });
        v.data.agent_keys.push(AgentKeyData { id: 1, data_key: "00ff".repeat(16), servers: None });
        assert_ne!(v.key, [0u8; 32]);
        // what dropping a vault does (locking the app drops it)
        v.wipe();
        assert_eq!(v.key, [0u8; 32]);
        assert!(v.data.passwords.iter().all(|p| p.password.is_empty()));
        assert!(v.data.credentials.iter().all(|c| c.password.is_empty()));
        assert!(v.data.agent_keys.iter().all(|k| k.data_key.is_empty()));
    }

    #[test]
    fn printing_an_entry_for_a_log_leaves_the_password_out() {
        let e = PwEntry { user: "root".into(), server: "srv".into(), password: "hunter2".into(), ..Default::default() };
        let c = Credential { name: "admin".into(), user: "root".into(), password: "hunter2".into() };
        let text = format!("{e:?} {c:?}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("root") && text.contains("srv") && text.contains("admin"));
    }
    #[test]
    fn seal_and_open() {
        let mut v = Vault::create("correct horse").unwrap();
        v.put(PwEntry { protocol: "SSH".into(), user: "root".into(), server: "web01".into(), port: 22, password: "s3cret".into() });
        v.data.credentials.push(Credential { name: "admin".into(), user: "admin".into(), password: "pw".into() });
        let text = v.seal().unwrap();
        assert!(!text.contains("s3cret"));
        let w = Vault::open_text("correct horse", &text).unwrap();
        assert_eq!(w.find("SSH", "root", "WEB01", 22).unwrap().password, "s3cret");
        assert_eq!(w.credential("admin").unwrap().user, "admin");
        assert!(Vault::open_text("wrong", &text).is_err());
    }

    #[test]
    fn a_vault_sealed_with_other_costs_stays_readable_after_a_save() {
        // a file from a build with other Argon2 costs: the key comes from the file's costs,
        // so the next save must write those costs again, not this build's
        let salt = [7u8; 16];
        let cost = (8192, 1, 1);
        let old = Vault { data: VaultData::default(), key: derive("pw", &salt, cost.0, cost.1, cost.2).unwrap(), salt, cost, open: false };
        let mut opened = Vault::open_text("pw", &old.seal().unwrap()).unwrap();
        opened.data.credentials.push(Credential { name: "a".into(), user: "u".into(), password: "p".into() });
        let again = Vault::open_text("pw", &opened.seal().unwrap()).unwrap();
        assert_eq!(again.credential("a").unwrap().user, "u");
    }

    #[test]
    fn a_vault_without_a_master_password_opens_without_one() {
        let mut v = Vault::create_without_master().unwrap();
        assert!(v.without_master());
        v.put(PwEntry { protocol: "SSH".into(), user: "root".into(), server: "web01".into(), port: 22, password: "s3cret".into() });
        let text = v.seal().unwrap();
        assert!(!text.contains("s3cret"), "the contents are still not plain text");
        let w = Vault::open_text_without_master(&text).unwrap().unwrap();
        assert!(w.without_master());
        assert_eq!(w.find("SSH", "root", "web01", 22).unwrap().password, "s3cret");
        // whatever is typed as a master password does not matter
        assert!(Vault::open_text("anything", &text).is_ok());
    }

    #[test]
    fn a_vault_with_a_master_password_never_opens_without_one() {
        let v = Vault::create("correct horse").unwrap();
        let text = v.seal().unwrap();
        assert!(!text.contains("open_key"));
        assert!(Vault::open_text_without_master(&text).is_none());
        assert!(Vault::open_text_without_master("not a vault").is_none());
    }

    #[test]
    fn setting_a_master_password_ends_the_open_form() {
        let mut v = Vault::create_without_master().unwrap();
        v.data.credentials.push(Credential { name: "a".into(), user: "u".into(), password: "p".into() });
        // what change_master does, without writing the file
        v.key = derive("neu-und-lang", &v.salt, M_COST, T_COST, P_COST).unwrap();
        v.cost = (M_COST, T_COST, P_COST);
        v.open = false;
        let text = v.seal().unwrap();
        assert!(Vault::open_text_without_master(&text).is_none());
        assert!(Vault::open_text("falsch", &text).is_err());
        assert_eq!(Vault::open_text("neu-und-lang", &text).unwrap().credential("a").unwrap().user, "u");
    }

    #[test]
    fn a_damaged_file_is_reported_not_a_crash() {
        assert!(unhex("zz").is_err());
        assert!(unhex("abc").is_err());
        assert!(unhex("aä").is_err(), "not ASCII, same byte length as three digits");
        assert!(unhex("äa1").is_err());
        let v = Vault::create("pw").unwrap();
        let huge = v.seal().unwrap().replace(&format!("\"m_cost\": {M_COST}"), "\"m_cost\": 4000000000");
        assert!(huge.contains("4000000000"));
        assert!(Vault::open_text("pw", &huge).is_err());
    }

    #[test]
    fn old_vault_files_load_without_agent_keys() {
        // vault contents written before agent keys existed have no `agent_keys` field
        let d: VaultData = serde_json::from_str(r#"{"passwords":[],"credentials":[{"name":"a","user":"u","password":"p"}]}"#).unwrap();
        assert!(d.agent_keys.is_empty());
        assert_eq!(d.credentials.len(), 1);
    }

    #[test]
    fn agent_keys_keep_their_servers_and_old_entries_seal_nothing() {
        use crate::agent::grant::Servers;
        let d = VaultData { agent_keys: vec![AgentKeyData { id: 3, data_key: "ab".into(), servers: Some(Servers::Only(vec![])) }], ..VaultData::default() };
        let back: VaultData = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(back.agent_keys, d.agent_keys);
        // the (id, data key) form of earlier builds still loads, without servers
        let old: VaultData = serde_json::from_str(r#"{"passwords":[],"credentials":[],"agent_keys":[[7,"cd"]]}"#).unwrap();
        assert_eq!(old.agent_keys, vec![AgentKeyData { id: 7, data_key: "cd".into(), servers: None }]);
    }
}

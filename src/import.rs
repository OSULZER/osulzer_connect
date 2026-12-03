//! Servers from other programs into sessions: FileZilla (sitemanager.xml). Passwords are handed back separately, for the password vault.

use crate::i18n::t;
use crate::session::{Kind, Session};
use std::path::PathBuf;

/// What an import brings: new sessions, the passwords for the vault, and how many were known already.
#[derive(Default)]
pub struct Imported {
    pub sessions: Vec<Session>,
    pub passwords: Vec<(Session, String)>,
    /// Servers that are sessions already (left out).
    pub skipped: usize,
    /// Passwords of those known servers (with the existing session), for a vault that has none.
    pub known_passwords: Vec<(Session, String)>,
    /// Servers that came twice in the file itself.
    pub duplicates: usize,
}

/// A server as the other program describes it.
#[derive(Default)]
struct Found {
    name: String,
    folder: String,
    /// "Ftp", "FtpPlain", "FtpsExplicit", "FtpsImplicit" or "Sftp".
    protocol: String,
    host: String,
    port: u16,
    anonymous: bool,
    user: String,
    password: String,
    key_file: String,
    remote_dir: String,
    local_dir: String,
    active: bool,
    max_transfers: u32,
    max_connections: u32,
    accept_any_cert: bool,
    jobs_one_by_one: bool,
    comment: String,
}

impl Found {
    fn into_session(self, top: &str) -> (Session, Option<String>) {
        let sftp = self.protocol == "Sftp";
        let security = match self.protocol.as_str() {
            "FtpPlain" => "plain",
            "FtpsExplicit" => "explicit",
            "FtpsImplicit" => "implicit",
            _ => "auto",
        };
        let port = if self.port != 0 {
            self.port
        } else if sftp {
            22
        } else if security == "implicit" {
            990
        } else {
            21
        };
        let sub = self.folder.trim().trim_matches('/');
        let folder = if sub.is_empty() { top.to_string() } else { format!("{top}/{sub}") };
        let host = self.host.trim().to_string();
        let anonymous = self.anonymous && !sftp;
        let password = Some(self.password).filter(|p| !p.is_empty() && !anonymous);
        let s = Session {
            name: if self.name.trim().is_empty() { host.clone() } else { self.name.trim().to_string() },
            folder,
            kind: if sftp { Kind::Sftp } else { Kind::Ftp },
            host,
            port,
            user: if anonymous { String::new() } else { self.user },
            ftp_security: security.into(),
            anonymous,
            private_key: self.key_file,
            remote_dir: self.remote_dir,
            local_dir: self.local_dir,
            passive: !self.active,
            max_transfers: self.max_transfers,
            max_connections: self.max_connections,
            accept_any_cert: self.accept_any_cert,
            jobs_one_by_one: self.jobs_one_by_one,
            comment: self.comment,
            ..Default::default()
        };
        (s, password)
    }
}

fn b64(text: &str) -> Option<String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text.trim().as_bytes()).ok().and_then(|b| String::from_utf8(b).ok())
}

/// FileZilla's site file, if it exists on this computer.
pub fn filezilla_path() -> Option<PathBuf> {
    let p = dirs::config_dir()?.join("FileZilla").join("sitemanager.xml");
    p.exists().then_some(p)
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// FileZilla stores remote folders as "1 0 4 home 3 www" (type, prefix length, then length + name pairs).
fn decode_remote_dir(v: &str) -> String {
    let toks: Vec<&str> = v.split(' ').collect();
    if toks.len() < 2 {
        return v.to_string();
    }
    let mut segs = Vec::new();
    let mut rest = toks[2..].join(" ");
    loop {
        let r = rest.trim_start();
        let Some(sp) = r.find(' ') else { break };
        let Ok(len) = r[..sp].parse::<usize>() else { break };
        let after = &r[sp + 1..];
        // the length counts characters (umlauts are one), not bytes
        let Some(cut) = after.char_indices().map(|(i, _)| i).chain(std::iter::once(after.len())).nth(len) else { break };
        segs.push(after[..cut].to_string());
        rest = after[cut..].to_string();
    }
    format!("/{}", segs.join("/"))
}

/// The servers in FileZilla's sitemanager.xml (folders under "FileZilla").
pub fn read_filezilla(text: &str) -> Result<Vec<(Session, Option<String>)>, String> {
    if !text.contains("<FileZilla3") {
        return Err(t("import.err.not_filezilla").into());
    }
    let mut out = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    let mut folder_name_pending = false;
    let mut cur: Option<Found> = None;
    let mut cur_tag = String::new();
    let mut cur_b64 = false;
    // set by FileZilla's master password: the text is ciphertext, never a password to send
    let mut cur_crypt = false;
    let mut pos = 0;
    while pos < text.len() {
        if text.as_bytes()[pos] == b'<' {
            let Some(e) = text[pos..].find('>') else { break };
            let end = pos + e;
            let tag = &text[pos + 1..end];
            pos = end + 1;
            if tag.starts_with('?') || tag.starts_with('!') {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                match name.trim() {
                    "Folder" => {
                        folders.pop();
                    }
                    "Server" => {
                        if let Some(mut f) = cur.take() {
                            f.folder = folders.iter().filter(|f| !f.is_empty()).cloned().collect::<Vec<_>>().join("/");
                            if !f.host.trim().is_empty() {
                                out.push(f.into_session("FileZilla"));
                            }
                        }
                    }
                    _ => {}
                }
                cur_tag.clear();
                continue;
            }
            let self_closing = tag.ends_with('/');
            let name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("").to_string();
            match name.as_str() {
                "Folder" if !self_closing => {
                    folders.push(String::new());
                    folder_name_pending = true;
                }
                "Server" if !self_closing => {
                    cur = Some(Found { protocol: "Ftp".into(), ..Default::default() });
                    folder_name_pending = false;
                }
                _ => {
                    folder_name_pending = false;
                    cur_b64 = tag.contains("encoding=\"base64\"");
                    cur_crypt = tag.contains("encoding=\"crypt\"");
                    cur_tag = if self_closing { String::new() } else { name };
                }
            }
        } else {
            let end = text[pos..].find('<').map(|e| pos + e).unwrap_or(text.len());
            let value = xml_unescape(text[pos..end].trim());
            pos = end;
            if value.is_empty() {
                continue;
            }
            if folder_name_pending && cur.is_none() {
                if let Some(last) = folders.last_mut() {
                    *last = value;
                }
                folder_name_pending = false;
                continue;
            }
            if let Some(f) = cur.as_mut() {
                match cur_tag.as_str() {
                    "Host" => f.host = value,
                    "Port" => f.port = value.parse().unwrap_or(0),
                    "Protocol" => {
                        f.protocol = match value.as_str() {
                            "1" => "Sftp",
                            "3" => "FtpsImplicit",
                            "4" => "FtpsExplicit",
                            "6" => "FtpPlain",
                            _ => "Ftp",
                        }
                        .into()
                    }
                    "User" => f.user = value,
                    "Pass" if cur_crypt => {}
                    "Pass" => f.password = if cur_b64 { b64(&value).unwrap_or_default() } else { value },
                    "Logontype" => f.anonymous = value == "0",
                    "Keyfile" => f.key_file = value,
                    "PasvMode" => f.active = value == "MODE_ACTIVE",
                    "Name" => f.name = value,
                    "Comments" => f.comment = value,
                    "LocalDir" => f.local_dir = value,
                    "RemoteDir" => f.remote_dir = decode_remote_dir(&value),
                    "MaximumMultipleConnections" => f.max_connections = value.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

/// Same server: file transfer (or the same kind), host without case, port, user.
fn same_server(a: &Session, b: &Session) -> bool {
    let files = |k: Kind| matches!(k, Kind::Ftp | Kind::Sftp);
    (a.kind == b.kind || (files(a.kind) && files(b.kind))) && a.host.trim().eq_ignore_ascii_case(b.host.trim()) && a.port == b.port && a.user.trim().eq_ignore_ascii_case(b.user.trim())
}

/// Leaves out servers that are already sessions (or came twice).
pub fn merge(existing: &[Session], found: Vec<(Session, Option<String>)>) -> Imported {
    let mut out = Imported::default();
    for (s, pw) in found {
        if let Some(e) = existing.iter().find(|e| same_server(e, &s)) {
            out.skipped += 1;
            if let Some(pw) = pw {
                out.known_passwords.push((e.clone(), pw));
            }
            continue;
        }
        if out.sessions.iter().any(|e| same_server(e, &s)) {
            out.duplicates += 1;
            continue;
        }
        if let Some(pw) = pw {
            out.passwords.push((s.clone(), pw));
        }
        out.sessions.push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Kind;

    const FZ: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<FileZilla3 version="3.66.0" platform="windows">
  <Servers>
    <Folder expanded="1">Kunden
      <Server>
        <Host>ftp.k.at</Host><Port>21</Port><Protocol>4</Protocol><Type>0</Type>
        <User>k</User><Pass encoding="base64">Z2VoZWlt</Pass><Logontype>1</Logontype>
        <PasvMode>MODE_ACTIVE</PasvMode><Name>Kunde &amp; Co</Name>
        <RemoteDir>1 0 4 home 3 www</RemoteDir>
      </Server>
    </Folder>
    <Server>
      <Host>s.at</Host><Port>22</Port><Protocol>1</Protocol><User>root</User><Logontype>1</Logontype><Name>S</Name>
    </Server>
    <Server>
      <Host>i.at</Host><Port>990</Port><Protocol>3</Protocol><Logontype>0</Logontype><Name>Impl</Name>
    </Server>
  </Servers>
</FileZilla3>"#;

    #[test]
    fn filezilla_sites_become_sessions() {
        let found = read_filezilla(FZ).unwrap();
        assert_eq!(found.len(), 3);
        let (k, pk) = &found[0];
        assert_eq!((k.kind, k.ftp_security.as_str(), k.name.as_str(), k.folder.as_str()), (Kind::Ftp, "explicit", "Kunde & Co", "FileZilla/Kunden"));
        assert_eq!((k.remote_dir.as_str(), k.passive), ("/home/www", false));
        assert_eq!(pk.as_deref(), Some("geheim"));
        assert_eq!((found[1].0.kind, found[1].0.folder.as_str()), (Kind::Sftp, "FileZilla"));
        assert!(found[2].0.anonymous && found[2].0.ftp_security == "implicit");
    }

    #[test]
    fn a_password_filezilla_encrypted_with_its_master_password_is_not_taken() {
        let text = FZ.replace(r#"<Pass encoding="base64">Z2VoZWlt</Pass>"#, r#"<Pass encoding="crypt" pubkey="abc" max_iterations="100000">QUJDREVGRw==</Pass>"#);
        let found = read_filezilla(&text).unwrap();
        // the text is ciphertext: stored as a password it would be sent to the server
        assert_eq!(found[0].1, None);
        assert_eq!(found[0].0.user, "k");
    }

    #[test]
    fn merge_skips_known_servers() {
        let found = read_filezilla(FZ).unwrap();
        let first = merge(&[], found.clone());
        assert_eq!((first.sessions.len(), first.skipped, first.passwords.len()), (3, 0, 1));
        let again = merge(&first.sessions, found);
        assert_eq!((again.sessions.len(), again.skipped, again.passwords.len()), (0, 3, 0));
        // the same server twice in one file counts once
        let mut twice = read_filezilla(FZ).unwrap();
        twice.push(twice[0].clone());
        assert_eq!(merge(&[], twice).sessions.len(), 3);
    }

    #[test]
    fn remote_folders_with_umlauts() {
        assert_eq!(decode_remote_dir("1 0 6 Bücher 2 aä"), "/Bücher/aä");
        let fz = FZ.replace("1 0 4 home 3 www", "1 0 2 Bü");
        assert_eq!(read_filezilla(&fz).unwrap()[0].0.remote_dir, "/Bü");
    }

    #[test]
    fn known_servers_still_bring_their_passwords_and_file_duplicates_count_apart() {
        let found = read_filezilla(FZ).unwrap();
        let first = merge(&[], found.clone());
        let again = merge(&first.sessions, found);
        // passwords of servers that are sessions already, for the vault (only where it has none)
        assert_eq!(again.known_passwords.len(), 1);
        assert_eq!(again.known_passwords[0].0.name, "Kunde & Co");
        let mut twice = read_filezilla(FZ).unwrap();
        twice.push(twice[0].clone());
        let r = merge(&[], twice);
        assert_eq!((r.sessions.len(), r.skipped, r.duplicates), (3, 0, 1));
    }

    #[test]
    fn broken_input_is_an_error() {
        assert!(read_filezilla("not xml at all").is_err());
    }
}

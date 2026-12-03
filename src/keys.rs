//! Private keys for ssh: PuTTY keys (.ppk, the format PuTTY uses) are converted
//! to OpenSSH format, and keys whose file others may read (OpenSSH refuses those, which is
//! common for keys on network drives) are used through a copy only the current user can read.
//! Copies live in the settings folder under keys/ and are refreshed when the original changes.

use std::path::{Path, PathBuf};

fn b64(s: &str) -> Result<Vec<u8>, String> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = T.iter().position(|&x| x == c).ok_or(crate::i18n::t("keys.err.bad_base64"))? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.len();
        let v = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        s.push(T[(v >> 18) as usize & 63] as char);
        s.push(T[(v >> 12) as usize & 63] as char);
        s.push(if n > 1 { T[(v >> 6) as usize & 63] as char } else { '=' });
        s.push(if n > 2 { T[v as usize & 63] as char } else { '=' });
    }
    s
}

/// Reads SSH wire-format fields (uint32 length + bytes).
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn string(&mut self) -> Result<&'a [u8], String> {
        if self.0.len() < 4 {
            return Err(crate::i18n::t("keys.err.damaged_data").into());
        }
        let n = u32::from_be_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]) as usize;
        if self.0.len() < 4 + n {
            return Err(crate::i18n::t("keys.err.damaged_data").into());
        }
        let s = &self.0[4..4 + n];
        self.0 = &self.0[4 + n..];
        Ok(s)
    }
}

fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

/// Convert a PuTTY private key file (version 2 or 3, without passphrase) to an OpenSSH key.
pub fn ppk_to_openssh(text: &str) -> Result<String, String> {
    let mut lines = text.lines();
    let mut header = std::collections::HashMap::new();
    let mut public = String::new();
    let mut private = String::new();
    while let Some(line) = lines.next() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k {
            "Public-Lines" | "Private-Lines" => {
                let n: usize = v.parse().map_err(|_| crate::i18n::t("keys.err.damaged_ppk"))?;
                let mut acc = String::new();
                for _ in 0..n {
                    acc.push_str(lines.next().ok_or(crate::i18n::t("keys.err.damaged_ppk"))?.trim());
                }
                if k == "Public-Lines" {
                    public = acc;
                } else {
                    private = acc;
                }
            }
            _ => {
                header.insert(k.to_string(), v.to_string());
            }
        }
    }
    let alg = header.iter().find(|(k, _)| k.starts_with("PuTTY-User-Key-File-")).map(|(_, v)| v.clone()).ok_or(crate::i18n::t("keys.err.not_ppk"))?;
    if header.get("Encryption").map(|e| e != "none").unwrap_or(false) {
        return Err(crate::i18n::t("keys.err.ppk_passphrase").into());
    }
    let comment = header.get("Comment").cloned().unwrap_or_default();
    let pub_blob = b64(&public)?;
    let priv_blob = b64(&private)?;
    let mut pr = Reader(&pub_blob);
    let mut sr = Reader(&priv_blob);
    let kind = pr.string()?.to_vec();
    if kind != alg.as_bytes() {
        return Err(crate::i18n::t("keys.err.ppk_type_differs").into());
    }
    // The private part of the OpenSSH container for each key type.
    let mut body = Vec::new();
    put_string(&mut body, &kind);
    match alg.as_str() {
        "ssh-ed25519" => {
            let pk = pr.string()?;
            let sk = sr.string()?;
            put_string(&mut body, pk);
            let mut full = sk.to_vec();
            full.extend_from_slice(pk);
            put_string(&mut body, &full);
        }
        "ssh-rsa" => {
            let e = pr.string()?;
            let n = pr.string()?;
            let d = sr.string()?;
            let p = sr.string()?;
            let q = sr.string()?;
            let iqmp = sr.string()?;
            for f in [n, e, d, iqmp, p, q] {
                put_string(&mut body, f);
            }
        }
        a if a.starts_with("ecdsa-sha2-") => {
            let curve = pr.string()?;
            let point = pr.string()?;
            let d = sr.string()?;
            put_string(&mut body, curve);
            put_string(&mut body, point);
            put_string(&mut body, d);
        }
        other => return Err(crate::i18n::tf("keys.err.ppk_unsupported", &[("type", &other)])),
    }
    put_string(&mut body, comment.as_bytes());
    let mut section = Vec::new();
    let check = 0x5EED_1234u32.to_be_bytes();
    section.extend_from_slice(&check);
    section.extend_from_slice(&check);
    section.extend_from_slice(&body);
    let mut pad = 1u8;
    while section.len() % 8 != 0 {
        section.push(pad);
        pad += 1;
    }
    let mut out = b"openssh-key-v1\0".to_vec();
    put_string(&mut out, b"none");
    put_string(&mut out, b"none");
    put_string(&mut out, b"");
    out.extend_from_slice(&1u32.to_be_bytes());
    put_string(&mut out, &pub_blob);
    put_string(&mut out, &section);
    let enc = b64_encode(&out);
    let mut text = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in enc.as_bytes().chunks(70) {
        text.push_str(std::str::from_utf8(chunk).unwrap());
        text.push('\n');
    }
    text.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    Ok(text)
}

fn keys_dir() -> PathBuf {
    crate::store::config_dir().join("keys")
}

/// Let only the current user read (and write) the file.
fn restrict(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(d), Ok(u)) => format!("{d}\\{u}"),
            (_, Ok(u)) => u,
            _ => return Err(crate::i18n::t("keys.err.unknown_user").into()),
        };
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(["/inheritance:r", "/grant:r"])
            .arg(format!("{user}:F"))
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stdout).trim().to_string()) }
    }
}

#[cfg(unix)]
fn too_open(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.permissions().mode() & 0o077 != 0).unwrap_or(false)
}

/// The key file ssh should use for `path`: the original when it's fine, otherwise a converted
/// or protected copy. Errors say what is wrong in plain words.
pub fn prepare(path: &str) -> Result<String, String> {
    let p = Path::new(path);
    let bytes = std::fs::read(p).map_err(|e| crate::i18n::tf("keys.err.read", &[("path", &path), ("error", &e)]))?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    let is_ppk = text.starts_with("PuTTY-User-Key-File-");
    #[cfg(unix)]
    let needs_copy = is_ppk || too_open(p);
    // On Windows, OpenSSH checks the file's access list; keys on network drives or shared
    // folders often fail it, so a protected local copy is always used.
    #[cfg(windows)]
    let needs_copy = true;
    if !needs_copy {
        return Ok(path.to_string());
    }
    crate::dlog!("keys", "{path}: {} -> protected copy in the settings folder", if is_ppk { "PuTTY key, converted to OpenSSH" } else { "OpenSSH key" });
    let content = if is_ppk { ppk_to_openssh(&text)? } else { text };
    let stem: String = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "key".into()).chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    // Short fingerprint of the original path, so two keys with the same name don't collide.
    let mut h: u64 = 1469598103934665603;
    for b in path.as_bytes() {
        h = (h ^ *b as u64).wrapping_mul(1099511628211);
    }
    let dir = keys_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("{stem}-{:08x}", h as u32));
    let unchanged = std::fs::read_to_string(&target).map(|t| t == content).unwrap_or(false);
    if !unchanged {
        // Replace an old copy: make it writable for us first.
        if target.exists() {
            #[cfg(windows)]
            {
                let _ = restrict(&target);
            }
            let _ = std::fs::remove_file(&target);
        }
        std::fs::write(&target, &content).map_err(|e| crate::i18n::tf("keys.err.prepare", &[("error", &e)]))?;
    }
    // Protected once per run of the program: an unchanged copy that this run already protected
    // needs no second go (on Windows each one starts icacls, three times per connection).
    static PROTECTED: std::sync::Mutex<Option<std::collections::HashSet<std::path::PathBuf>>> = std::sync::Mutex::new(None);
    let known = unchanged && PROTECTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(&target));
    if !known {
        restrict(&target).map_err(|e| crate::i18n::tf("keys.err.protect", &[("path", &target.display()), ("error", &e)]))?;
        PROTECTED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(target.clone());
    }

    Ok(target.display().to_string())
}

/// Like `prepare`, but falls back to the original path (for the SSH browser and monitoring).
pub fn prepared_or_original(path: &str) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    prepare(path).unwrap_or_else(|_| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppk_ed25519(seed: &[u8; 32], public: &[u8; 32]) -> String {
        let mut pub_blob = Vec::new();
        put_string(&mut pub_blob, b"ssh-ed25519");
        put_string(&mut pub_blob, public);
        let mut priv_blob = Vec::new();
        put_string(&mut priv_blob, seed);
        let wrap = |s: String| s.as_bytes().chunks(64).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>();
        let p = wrap(b64_encode(&pub_blob));
        let s = wrap(b64_encode(&priv_blob));
        format!(
            "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\nComment: test key\nPublic-Lines: {}\n{}\nPrivate-Lines: {}\n{}\nPrivate-MAC: 00\n",
            p.len(),
            p.join("\n"),
            s.len(),
            s.join("\n")
        )
    }

    #[test]
    fn base64_roundtrip() {
        for v in [&b""[..], b"a", b"ab", b"abc", b"abcd", b"hello world!!"] {
            assert_eq!(b64(&b64_encode(v)).unwrap(), v);
        }
    }

    #[test]
    fn converts_ppk_to_openssh() {
        let seed = [7u8; 32];
        let public = [9u8; 32];
        let out = ppk_to_openssh(&ppk_ed25519(&seed, &public)).unwrap();
        assert!(out.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
        let body: String = out.lines().filter(|l| !l.starts_with("-----")).collect();
        let raw = b64(&body).unwrap();
        assert!(raw.starts_with(b"openssh-key-v1\0"));
        let mut r = Reader(&raw[15..]);
        assert_eq!(r.string().unwrap(), b"none");
        assert_eq!(r.string().unwrap(), b"none");
        assert_eq!(r.string().unwrap(), b"");
        r.0 = &r.0[4..];
        let _pubk = r.string().unwrap();
        let section = r.string().unwrap();
        assert_eq!(section.len() % 8, 0);
        let mut s = Reader(&section[8..]);
        assert_eq!(s.string().unwrap(), b"ssh-ed25519");
        assert_eq!(s.string().unwrap(), &public);
        let full = s.string().unwrap();
        assert_eq!(&full[..32], &seed);
        assert_eq!(&full[32..], &public);
        assert_eq!(s.string().unwrap(), b"test key");
    }

    /// End to end with the real OpenSSH tools: a generated key, turned into a .ppk, converted
    /// back and protected, must be readable by ssh-keygen and give the same public key.
    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn real_openssh_reads_converted_key() {
        let dir = std::env::temp_dir().join(format!("osulzer-connect-keytest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("id test");
        let st = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "test key", "-f"]).arg(&orig).status().unwrap();
        assert!(st.success());
        let pub_line = std::fs::read_to_string(dir.join("id test.pub")).unwrap();
        // Take seed and public key out of the OpenSSH file.
        let text = std::fs::read_to_string(&orig).unwrap();
        let body: String = text.lines().filter(|l| !l.starts_with("-----")).collect();
        let raw = b64(&body).unwrap();
        let mut r = Reader(&raw[15..]);
        r.string().unwrap();
        r.string().unwrap();
        r.string().unwrap();
        r.0 = &r.0[4..];
        r.string().unwrap();
        let section = r.string().unwrap();
        let mut s = Reader(&section[8..]);
        s.string().unwrap();
        let pk: [u8; 32] = s.string().unwrap().try_into().unwrap();
        let full = s.string().unwrap();
        let seed: [u8; 32] = full[..32].try_into().unwrap();
        let ppk = dir.join("id test.ppk");
        std::fs::write(&ppk, ppk_ed25519(&seed, &pk)).unwrap();
        let usable = prepare(&ppk.display().to_string()).unwrap();
        let out = std::process::Command::new("ssh-keygen").args(["-y", "-f"]).arg(&usable).output().unwrap();
        let derived = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success(), "ssh-keygen refused the converted key: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(derived.split_whitespace().nth(1), pub_line.split_whitespace().nth(1));
    }

    #[test]
    fn refuses_encrypted_ppk() {
        let _g = crate::i18n::TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_lang(crate::i18n::Lang::En);
        let t = ppk_ed25519(&[1; 32], &[2; 32]).replace("Encryption: none", "Encryption: aes256-cbc");
        assert!(ppk_to_openssh(&t).unwrap_err().contains("passphrase"));

    }
}

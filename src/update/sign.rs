//! Ed25519 signatures (minisign format) of release files. Ported from OSULZER FTP, with a key of its own.

pub const PLACEHOLDER: &str = "PLACEHOLDER";

/// The public key that release files are signed with (minisign format, the line after the comment).
/// While this is the placeholder, the program never installs an update itself.
pub const PUBLIC_KEY: &str = "RWSOiKrSOBKpVa8i99uHXHbNmVbm8Xv5/rtOpLZL3iOV/oANy0jExtHP";

pub fn signing_ready() -> bool {
    PUBLIC_KEY != PLACEHOLDER
}

/// Checks a minisign signature. `public_key` may be the whole `.pub` file or just its key line.
pub fn verify(data: &[u8], minisig: &str, public_key: &str) -> Result<(), String> {
    let line = public_key.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("untrusted comment:")).last().unwrap_or_default();
    let pk = minisign_verify::PublicKey::from_base64(line).map_err(|e| e.to_string())?;
    let sig = minisign_verify::Signature::decode(minisig.trim()).map_err(|e| e.to_string())?;
    pk.verify(data, &sig, false).map_err(|e| e.to_string())
}

/// The trusted comment a release file is signed with (the release workflow writes it with `rsign -t`):
/// it binds the signature to this program, the file name and the version, so a signed file of another
/// program (same key), of another system or of an older version is never taken.
pub fn release_comment(asset: &str, version: (u64, u64, u64)) -> String {
    format!("osulzer-connect {asset} {}", super::version_text(version))
}

pub fn comment_matches(comment: &str, asset: &str, version: (u64, u64, u64)) -> bool {
    comment.trim() == release_comment(asset, version)
}

/// A release file: a valid signature AND the trusted comment naming exactly this file and version.
pub fn verify_release(data: &[u8], minisig: &str, public_key: &str, asset: &str, version: (u64, u64, u64)) -> Result<(), String> {
    verify(data, minisig, public_key)?;
    // the trusted comment is covered by the signature just checked
    let sig = minisign_verify::Signature::decode(minisig.trim()).map_err(|e| e.to_string())?;
    if comment_matches(sig.trusted_comment(), asset, version) { Ok(()) } else { Err(format!("trusted comment is not \"{}\"", release_comment(asset, version))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/update").join(name)).unwrap()
    }
    fn text(name: &str) -> String {
        String::from_utf8(fixture(name)).unwrap()
    }

    #[test]
    fn release_signature_must_name_the_file_and_version() {
        assert_eq!(release_comment("osulzer-connect.exe", (1, 2, 3)), "osulzer-connect osulzer-connect.exe 1.2.3");
        // a valid signature whose trusted comment names something else is refused
        let r = verify_release(&fixture("good.bin"), &text("good.bin.minisig"), &text("test.pub"), "osulzer-connect.exe", (1, 2, 3));
        assert!(r.is_err());
        // and a wrong signature stays refused
        assert!(verify_release(&fixture("good.bin"), &text("wrong.minisig"), &text("test.pub"), "good.bin", (1, 2, 3)).is_err());
        assert!(comment_matches("osulzer-connect osulzer-connect.exe 1.2.3", "osulzer-connect.exe", (1, 2, 3)));
        assert!(!comment_matches("osulzer-connect osulzer-ftp.exe 1.2.3", "osulzer-connect.exe", (1, 2, 3)));
        assert!(!comment_matches("osulzer-connect osulzer-connect.exe 1.0.0", "osulzer-connect.exe", (1, 2, 3)));
        assert!(!comment_matches("osulzer-connect osulzer-connect.exe 1.2.3 extra", "osulzer-connect.exe", (1, 2, 3)));
    }

    #[test]
    fn good_signature_passes() {
        assert_eq!(verify(&fixture("good.bin"), &text("good.bin.minisig"), &text("test.pub")), Ok(()));
    }

    #[test]
    fn signature_of_other_file_fails() {
        assert!(verify(&fixture("good.bin"), &text("wrong.minisig"), &text("test.pub")).is_err());
    }

    #[test]
    fn tampered_data_fails() {
        let mut d = fixture("good.bin");
        d[0] ^= 1;
        assert!(verify(&d, &text("good.bin.minisig"), &text("test.pub")).is_err());
    }

    #[test]
    fn other_key_fails() {
        assert!(verify(&fixture("good.bin"), &text("good.bin.minisig"), &text("other.pub")).is_err());
    }

    #[test]
    fn garbage_signature_fails() {
        assert!(verify(&fixture("good.bin"), "nonsense", &text("test.pub")).is_err());
        assert!(verify(&fixture("good.bin"), &text("good.bin.minisig"), "nonsense").is_err());
    }

    #[test]
    fn release_key_is_set_and_valid() {
        assert!(signing_ready());
        assert_eq!(verify(&fixture("release-probe.txt"), &text("release-probe.txt.minisig"), PUBLIC_KEY), Ok(()));
        assert!(verify(&fixture("good.bin"), &text("good.bin.minisig"), PUBLIC_KEY).is_err(), "test key is not the release key");
    }

    #[test]
    fn placeholder_disables_updates() {
        assert_eq!(signing_ready(), PUBLIC_KEY != PLACEHOLDER);
        assert!(verify(&fixture("good.bin"), &text("good.bin.minisig"), PLACEHOLDER).is_err());
    }
}

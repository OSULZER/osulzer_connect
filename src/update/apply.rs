//! Replacing the program file with a downloaded, verified version (Windows and Linux).
//! Ported from OSULZER FTP.

use super::Release;
use super::sign;
use std::path::Path;
use std::time::Duration;

/// Writes `data` to `path`; on Unix the file becomes executable (0o755), it replaces a program.
fn write_program(path: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Puts new files in place: each is written as `<name>.new`, the current `<name>` becomes `<name>.old`
/// (a running program may be renamed on Windows and Linux), then `<name>.new` becomes `<name>`. When any
/// step fails, everything done so far is undone: the old files are back and no `.new` file is left.
pub fn swap(dir: &Path, files: &[(&str, Vec<u8>)]) -> Result<(), String> {
    let new = |n: &str| dir.join(format!("{n}.new"));
    let old = |n: &str| dir.join(format!("{n}.old"));
    let cur = |n: &str| dir.join(n);
    let remove_new = || {
        for (n, _) in files {
            if new(n).is_file() {
                let _ = std::fs::remove_file(new(n));
            }
        }
    };
    for (n, data) in files {
        if let Err(e) = write_program(&new(n), data) {
            remove_new();
            return Err(format!("{}: {e}", new(n).display()));
        }
    }
    // (name, had an old file)
    let mut done: Vec<(&str, bool)> = vec![];
    let undo = |done: &[(&str, bool)]| {
        for (n, had_old) in done.iter().rev() {
            let _ = std::fs::remove_file(cur(n));
            if *had_old {
                let _ = std::fs::rename(old(n), cur(n));
            }
        }
    };
    for (n, _) in files {
        let had_old = cur(n).exists();
        if had_old {
            if old(n).is_file() {
                let _ = std::fs::remove_file(old(n));
            }
            if let Err(e) = std::fs::rename(cur(n), old(n)) {
                undo(&done);
                remove_new();
                return Err(format!("{}: {e}", cur(n).display()));
            }
        }
        if let Err(e) = std::fs::rename(new(n), cur(n)) {
            if had_old {
                let _ = std::fs::rename(old(n), cur(n));
            }
            undo(&done);
            remove_new();
            return Err(format!("{}: {e}", cur(n).display()));
        }
        done.push((n, had_old));
    }
    Ok(())
}

/// Removes the `<name>.old` files an update left for the given program names (they could not be deleted while
/// that version was running). Nothing else in the folder is touched.
pub fn cleanup_old(dir: &Path, names: &[&str]) {
    for n in names {
        let p = dir.join(format!("{n}.old"));
        if p.is_file() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The files an update replaces: only the running program, under its own name (it may be
/// "osulzer-connect (1).exe"). OSULZER Connect has no separate console program.
pub fn targets(exe: &Path) -> Vec<String> {
    let fallback = super::own_asset().unwrap_or("osulzer-connect");
    vec![exe.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| fallback.into())]
}

/// A file and its signature, checked against a key.
#[cfg(test)]
pub fn verify_pair(data: &[u8], minisig: &str, public_key: &str) -> Result<(), String> {
    sign::verify(data, minisig, public_key)
}

/// Downloads a release file and its `.minisig` and checks it with the built-in key.
pub fn download_verified(r: &Release, name: &str) -> Result<Vec<u8>, String> {
    if !sign::signing_ready() {
        return Err(crate::i18n::t("update.no_key").into());
    }
    let url = r.asset(name).ok_or_else(|| crate::i18n::tf("update.missing_file", &[("name", &name)]))?;
    let sig_url = r.asset(&format!("{name}.minisig")).ok_or_else(|| crate::i18n::tf("update.missing_file", &[("name", &format!("{name}.minisig"))]))?;
    let agent = super::agent(Duration::from_secs(300));
    let get = |u: &str, limit: u64| -> Result<Vec<u8>, String> {
        let mut res = agent.get(u).call().map_err(|e| e.to_string())?;
        res.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
    };
    let data = get(url, 200 * 1024 * 1024)?;
    let sig = String::from_utf8(get(sig_url, 64 * 1024)?).map_err(|e| e.to_string())?;
    sign::verify_release(&data, &sig, sign::PUBLIC_KEY, name, r.version).map_err(|_| crate::i18n::tf("update.bad_signature", &[("name", &name)]))?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oconnect-swap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }
    fn leftovers(d: &Path) -> Vec<String> {
        std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".new")).collect()
    }
    const A_OLD: &str = "test file A, old version";
    const A_NEW: &str = "test file A, new version";
    const B_OLD: &str = "test file B, old version";
    const B_NEW: &str = "test file B, new version";

    #[test]
    fn swap_replaces_both() {
        let d = tmp("both");
        std::fs::write(d.join("a.dat"), A_OLD).unwrap();
        std::fs::write(d.join("b.dat"), B_OLD).unwrap();
        swap(&d, &[("a.dat", A_NEW.as_bytes().to_vec()), ("b.dat", B_NEW.as_bytes().to_vec())]).unwrap();
        assert_eq!((read(d.join("a.dat")), read(d.join("b.dat"))), (A_NEW.into(), B_NEW.into()));
        assert!(leftovers(&d).is_empty());
    }

    #[test]
    fn swap_rolls_back_when_second_fails() {
        let d = tmp("rollback");
        std::fs::write(d.join("a.dat"), A_OLD).unwrap();
        std::fs::write(d.join("b.dat"), B_OLD).unwrap();
        // the place for the old second file is blocked: a folder that is not empty
        std::fs::create_dir_all(d.join("b.dat.old").join("x")).unwrap();
        assert!(swap(&d, &[("a.dat", A_NEW.as_bytes().to_vec()), ("b.dat", B_NEW.as_bytes().to_vec())]).is_err());
        assert_eq!((read(d.join("a.dat")), read(d.join("b.dat"))), (A_OLD.into(), B_OLD.into()));
        assert!(leftovers(&d).is_empty());
    }

    #[test]
    fn swap_changes_nothing_when_a_new_file_cannot_be_written() {
        let d = tmp("nowrite");
        std::fs::write(d.join("a.dat"), A_OLD).unwrap();
        std::fs::create_dir_all(d.join("b.dat.new").join("x")).unwrap();
        assert!(swap(&d, &[("a.dat", A_NEW.as_bytes().to_vec()), ("b.dat", B_NEW.as_bytes().to_vec())]).is_err());
        assert_eq!(read(d.join("a.dat")), A_OLD);
        assert!(!d.join("a.dat.new").exists());
    }

    #[test]
    fn swap_keeps_the_old_file_next_to_the_new_one() {
        // the running program (Windows) is not deleted, only renamed; the next start removes it
        let d = tmp("keepold");
        std::fs::write(d.join("a.dat"), A_OLD).unwrap();
        swap(&d, &[("a.dat", A_NEW.as_bytes().to_vec())]).unwrap();
        assert_eq!(read(d.join("a.dat.old")), A_OLD);
        cleanup_old(&d, &["a.dat"]);
        assert!(!d.join("a.dat.old").exists());
        assert_eq!(read(d.join("a.dat")), A_NEW);
    }

    #[cfg(unix)]
    #[test]
    fn linux_swap_keeps_the_file_executable() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("exec");
        std::fs::write(d.join("prog"), A_OLD).unwrap();
        std::fs::set_permissions(d.join("prog"), std::fs::Permissions::from_mode(0o755)).unwrap();
        swap(&d, &[("prog", A_NEW.as_bytes().to_vec())]).unwrap();
        let mode = std::fs::metadata(d.join("prog")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }

    #[test]
    fn cleanup_removes_old() {
        let d = tmp("cleanup");
        std::fs::write(d.join("a.dat.old"), "x").unwrap();
        std::fs::write(d.join("report.old"), "x").unwrap();
        std::fs::write(d.join("keep.txt"), "x").unwrap();
        cleanup_old(&d, &["a.dat"]);
        assert!(!d.join("a.dat.old").exists());
        assert!(d.join("report.old").exists(), "files of the person stay");
        assert!(d.join("keep.txt").exists());
    }

    #[test]
    fn targets_are_only_the_running_program() {
        let d = tmp("names");
        std::fs::write(d.join("osulzer-connect-cli.exe"), "x").unwrap();
        assert_eq!(targets(&d.join("osulzer-connect (1).exe")), vec!["osulzer-connect (1).exe".to_string()]);
        assert_eq!(targets(&d.join("osulzer-connect-linux-x86_64")), vec!["osulzer-connect-linux-x86_64".to_string()]);
    }

    #[test]
    fn download_rejects_bad_signature() {
        let f = |n: &str| std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/update").join(n)).unwrap();
        let key = String::from_utf8(f("test.pub")).unwrap();
        let good = String::from_utf8(f("good.bin.minisig")).unwrap();
        let wrong = String::from_utf8(f("wrong.minisig")).unwrap();
        assert!(verify_pair(&f("good.bin"), &good, &key).is_ok());
        assert!(verify_pair(&f("good.bin"), &wrong, &key).is_err());
        assert!(verify_pair(&f("good.bin"), &good, super::super::sign::PLACEHOLDER).is_err());
    }
}

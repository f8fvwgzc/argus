//! Putting a new `argus` in the place of the installed one, as `argus update` and
//! `argus install` do it: the new file stands beside the old one and has run once before
//! anything is replaced, the old one stays as `argus.prev`, and the last step is a rename (macOS
//! on Apple Silicon kills a binary that was written over a signed one in place). One at a time:
//! [`lock`].

use super::host::{Host, CODESIGN};
use super::{Failure, Outcome};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// `path` with `.ext` added to its file name (`argus` -> `argus.new`).
pub fn sibling(path: &Path, ext: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    path.with_file_name(format!("{name}.{ext}"))
}

/// `argus --version` printed `version`.
pub fn reports_version(out: &str, version: &str) -> bool {
    out.split_whitespace().any(|w| w == version)
}

pub fn io_fail(what: impl std::fmt::Display, e: io::Error) -> Failure {
    Failure::new(format!("{what}: {e}"))
}

/// One install or update at a time changes the binaries in `dir`: all of them use `argus.new` and
/// `argus.prev`. Held until the answer is dropped or the process ends; the lock is on the folder
/// itself (made when it is missing), so no file stays behind.
pub fn lock(dir: &Path) -> Outcome<File> {
    let folder = std::fs::create_dir_all(dir).and_then(|()| File::open(dir));
    let folder = folder.map_err(|e| io_fail(format!("cannot open {}", dir.display()), e))?;
    match folder.try_lock() {
        Err(TryLockError::WouldBlock) => Err(Failure::new(
            "another install or update of Argus is running: try again when it is done",
        )),
        // A home on a network disk may have no locks: that must not stop an install.
        Ok(()) | Err(TryLockError::Error(_)) => Ok(folder),
    }
}

/// Let `path` be run.
pub fn make_executable(path: &Path) -> Outcome<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| io_fail(format!("cannot make {} executable", path.display()), e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Give `new` a signature that macOS accepts: on Apple silicon it runs no program without one. A
/// signature that holds stays, since it says who made the program: Apple's check of a release, and a
/// company's rule for it, go by that. Anything else gets an ad hoc one; whether that helped shows
/// when the program is run.
pub fn sign(host: &dyn Host, new: &Path) {
    let path = new.to_string_lossy().to_string();
    let holds = host.run(CODESIGN, &["--verify".into(), "--strict".into(), path.clone()], None);
    if !holds.ok() {
        let _ = host.run(CODESIGN, &["--force".into(), "--sign".into(), "-".into(), path], None);
    }
}

/// Run `new` once: it must be Argus `version`, else it is deleted and nothing is installed.
pub fn check_runs(host: &dyn Host, new: &Path, version: &str) -> Outcome<()> {
    let runs = host.run(&new.to_string_lossy(), &["--version".into()], None);
    if runs.ok() && reports_version(&runs.stdout, version) {
        return Ok(());
    }
    let _ = std::fs::remove_file(new);
    Err(Failure::new(format!(
        "the new binary does not run as Argus {version} ({}): nothing was installed",
        if runs.ok() {
            runs.stdout.trim().to_string()
        } else {
            runs.why()
        }
    )))
}

/// Rename `new` over `bin`; an old one is kept as `argus.prev`, which is returned.
pub fn swap(new: &Path, bin: &Path) -> Outcome<PathBuf> {
    let prev = sibling(bin, "prev");
    let _ = std::fs::remove_file(&prev);
    if bin.exists() {
        std::fs::hard_link(bin, &prev)
            .or_else(|_| std::fs::copy(bin, &prev).map(|_| ()))
            .map_err(|e| io_fail(format!("cannot keep the old binary as {}", prev.display()), e))?;
    }
    std::fs::rename(new, bin).map_err(|e| io_fail(format!("cannot replace {}", bin.display()), e))?;
    Ok(prev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_a_whole_word_and_a_sibling_stands_beside() {
        assert!(reports_version("argus 0.1.1\n", "0.1.1"));
        assert!(!reports_version("argus 0.1.10\n", "0.1.1"));
        assert_eq!(sibling(Path::new("/b/argus"), "prev"), Path::new("/b/argus.prev"));
    }

    /// With the real `codesign`, which every Mac has.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_signature_that_holds_stays_and_a_missing_one_is_made() {
        use super::super::host::System;
        let dir = tempfile::tempdir().unwrap();
        let holds = |p: &Path| {
            let args = ["--verify".into(), "--strict".into(), p.to_string_lossy().to_string()];
            System.run(CODESIGN, &args, None).ok()
        };

        // A program somebody signed.
        let signed = dir.path().join("signed.new");
        std::fs::copy("/usr/bin/true", &signed).unwrap();
        let before = std::fs::read(&signed).unwrap();
        assert!(holds(&signed));
        sign(&System, &signed);
        assert!(
            std::fs::read(&signed).unwrap() == before,
            "the signature it came with stays"
        );

        // One without a signature, and one that was changed after it was signed.
        let unsigned = dir.path().join("unsigned.new");
        std::fs::write(&unsigned, "#!/bin/sh\necho argus\n").unwrap();
        let changed = dir.path().join("changed.new");
        std::fs::write(&changed, "#!/bin/sh\necho argus\n").unwrap();
        sign(&System, &changed);
        std::fs::write(&changed, "#!/bin/sh\necho other\n").unwrap();
        for file in [unsigned, changed] {
            assert!(!holds(&file), "{}", file.display());
            sign(&System, &file);
            assert!(holds(&file), "{}", file.display());
        }
    }

    #[test]
    fn a_folder_is_locked_until_the_lock_is_dropped() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".local/bin");
        let held = lock(&dir).unwrap();
        assert!(lock(&dir).unwrap_err().error.contains("another install"));
        drop(held);
        lock(&dir).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing stays behind");
    }

    #[test]
    fn a_swap_keeps_the_old_one_beside_the_new() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, new) = (dir.path().join("argus"), dir.path().join("argus.new"));
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        std::fs::write(&new, "one").unwrap();
        let prev = swap(&new, &bin).unwrap();
        assert_eq!(read(&bin), "one");
        assert!(!prev.exists(), "there was no old one");
        std::fs::write(&new, "two").unwrap();
        swap(&new, &bin).unwrap();
        assert_eq!((read(&bin), read(&prev)), ("two".into(), "one".into()));
        assert!(!new.exists());
    }
}

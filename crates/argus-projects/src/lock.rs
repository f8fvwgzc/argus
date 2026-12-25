//! Whether a Codex has a thread open, asked without getting in its way.

use std::fs::File;
use std::path::Path;

/// Whether a Codex has the thread open. It holds a lock on a file as long as it can
/// write to a thread, and leaves the file behind when it crashes.
/// Nothing is locked here, not even for a moment: a Codex that finds the lock
/// taken refuses to write. The system says whether somebody holds it.
pub fn writer_locked(home: &Path, id: &str) -> bool {
    if id.is_empty() || id.contains(['/', '\\']) {
        return false;
    }
    match File::open(home.join("thread-writer-locks").join(format!("{id}.lock"))) {
        Ok(file) => is_locked(&file).unwrap_or(true),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Whether some process holds a lock on the file; `None` when the system does
/// not say.
#[cfg(target_os = "macos")]
fn is_locked(file: &File) -> Option<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: `flock` has only integers, which may all be zero.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    // From the first byte to the last: what would keep us from writing?
    lock.l_type = libc::F_WRLCK;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    // SAFETY: the file is open for as long as the call takes, which writes into
    // `lock` and nowhere else.
    let asked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
    (asked == 0).then_some(lock.l_type != libc::F_UNLCK)
}

#[cfg(target_os = "linux")]
fn is_locked(file: &File) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let locks = std::fs::read_to_string("/proc/locks").ok()?;
    Some(lists(&locks, file.metadata().ok()?.ino()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn is_locked(_file: &File) -> Option<bool> {
    None
}

/// Whether Linux's list of locks has one for the file with this number, in lines
/// like `1: FLOCK  ADVISORY  WRITE 812 08:02:1310734 0 EOF`. The device in front of
/// the number is not compared: some file systems say another one there.
#[cfg(any(target_os = "linux", test))]
fn lists(locks: &str, inode: u64) -> bool {
    let is = |line: &str| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = words
            .iter()
            .find_map(|word| word.rsplit_once(':').filter(|(device, _)| device.contains(':')));
        words.contains(&"FLOCK") && number.is_some_and(|(_, number)| number.parse() == Ok(inode))
    };
    locks.lines().any(is)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_that_nobody_holds_is_no_lock() {
        let home = tempfile::tempdir().unwrap();
        let locks = home.path().join("thread-writer-locks");
        assert!(!writer_locked(home.path(), "t"));
        std::fs::create_dir(&locks).unwrap();
        let file = File::create(locks.join("t.lock")).unwrap();
        assert!(!writer_locked(home.path(), "t"), "left behind by a crash");
        file.try_lock().unwrap();
        assert!(writer_locked(home.path(), "t"));
        file.unlock().unwrap();
        assert!(!writer_locked(home.path(), "t"));
        assert!(!writer_locked(home.path(), "../t"));
    }

    #[test]
    fn asking_for_a_lock_never_takes_it() {
        let home = tempfile::tempdir().unwrap();
        let locks = home.path().join("thread-writer-locks");
        std::fs::create_dir(&locks).unwrap();
        let file = File::create(locks.join("t.lock")).unwrap();
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !over.load(std::sync::atomic::Ordering::Relaxed) {
                    writer_locked(home.path(), "t");
                }
            });
            // As Codex does: at once, or not at all.
            let taken = (0..2_000)
                .filter(|_| file.try_lock().is_ok() && file.unlock().is_ok())
                .count();
            over.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(taken, 2_000);
        });
    }

    #[test]
    fn linux_lists_its_locks() {
        let locks = "1: FLOCK  ADVISORY  WRITE 812 08:02:1310734 0 EOF\n\
                     2: POSIX  ADVISORY  WRITE 900 08:02:77 128 128\n\
                     2: -> FLOCK  ADVISORY  WRITE 901 00:31:42 0 EOF\n";
        assert!(lists(locks, 1310734) && lists(locks, 42));
        assert!(!lists(locks, 77) && !lists(locks, 812) && !lists(locks, 131073));
        assert!(!lists("", 0));
    }
}

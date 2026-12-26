//! How much is free on the disk of a graph. LadybugDB ends the whole program when a
//! write finds no room, so that this is asked before much is written.

use anyhow::{bail, Result};
use std::path::Path;

const MB: u64 = 1 << 20;

/// What has to be free to open a database whose log was left behind: the open writes to
/// the log again. With more than this, too little room is an error like any other.
pub(crate) const FOR_A_LOG: u64 = 128 << 10;

/// What has to be free for any write. More than the log of a small one takes, and a large
/// one asks for its own.
pub(crate) const FOR_A_WRITE: u64 = MB;

/// Room for the rows that are only in the log so far: LadybugDB writes it back by itself
/// at 16 MB, and its rows can take more in the file.
const FOR_THE_LOG: u64 = 32 * MB;

/// Whether a checkpoint of the database `file` has room for certain: also when it writes
/// every page of the file once more before the old ones are given back.
pub(crate) fn is_ample(file: &Path) -> bool {
    let pages = file.metadata().map_or(0, |m| m.len());
    free_beside(file).is_none_or(|free| free >= pages.saturating_add(FOR_THE_LOG))
}

/// Fails when fewer than `bytes` are free on the disk of `file`, which need not be there
/// yet. A disk that does not say how much is free is taken to have enough.
pub(crate) fn check(file: &Path, bytes: u64) -> Result<()> {
    if let Some(free) = free_beside(file).filter(|free| *free < bytes) {
        bail!(
            "the disk is nearly full: this can need {} MB beside {}, and {} MB are free; free some room and try again",
            bytes.div_ceil(MB),
            file.display(),
            free / MB
        );
    }
    Ok(())
}

#[cfg(unix)]
fn free_beside(file: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(crate::folder_of(file).as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is plain data for which all zeroes is a value, the call writes
    // only to it, and the name of the folder ends with a zero byte.
    let disk = unsafe {
        let mut disk: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(folder.as_ptr(), &mut disk) == 0).then_some(disk)?
    };
    let free = u128::from(disk.f_bavail) * u128::from(disk.f_frsize);
    // Some that are reached through a network say 0 for everything.
    u64::try_from(free).ok().filter(|_| disk.f_blocks > 0)
}

#[cfg(not(unix))]
fn free_beside(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_with_too_little_room_is_told_in_a_sentence() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("graph.lbug");
        check(&file, 1).unwrap();
        let error = check(&file, u64::MAX).unwrap_err().to_string();
        let start = format!(
            "the disk is nearly full: this can need 17592186044416 MB beside {}, and ",
            file.display()
        );
        assert!(error.starts_with(&start), "{error}");
        assert!(error.ends_with(" MB are free; free some room and try again"), "{error}");
        // A name alone is a file in the folder that the program runs in.
        check(Path::new("graph.lbug"), u64::MAX).unwrap_err();
        // A disk that says nothing is no reason to stop.
        check(Path::new("/no/such/folder/graph.lbug"), u64::MAX).unwrap();
    }

    #[test]
    fn the_room_for_a_checkpoint_is_that_of_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.lbug");
        assert!(is_ample(&path), "nothing is there yet");
        // It says that it is larger than any disk, and holds nothing.
        std::fs::File::create(&path).unwrap().set_len(1 << 43).unwrap();
        assert!(!is_ample(&path));
        assert!(is_ample(Path::new("/no/such/folder/graph.lbug")));
    }
}

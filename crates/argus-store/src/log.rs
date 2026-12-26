//! The log LadybugDB writes in front of its database file, as far as it has to be
//! looked at before a database is opened: whether one was left behind, and whether
//! it holds what LadybugDB cannot play back.

use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The log that is written to, and the one a checkpoint is just writing back.
const LOGS: [&str; 2] = [".wal", ".wal.checkpoint"];

/// The file of that ending beside a database.
fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    PathBuf::from(name)
}

/// True when a process that had the database at `path` open was stopped
/// before it wrote its log back: the log is still there. Asked before the
/// database is opened.
///
/// LadybugDB brings the rows of the log back on the next open, but not their
/// entries in a full-text index: index writes are not logged. Such a row is
/// not found by a search, and once a newer row is indexed, deleting it fails
/// (`FTS index 'sym_fts' is inconsistent: document for node offset ... is
/// missing during delete`).
pub(crate) fn is_left(path: &Path) -> bool {
    let is_filled = |log| std::fs::metadata(log).is_ok_and(|m| m.len() > 0);
    LOGS.iter().any(|ending| is_filled(beside(path, ending)))
}

/// Puts a copy of the log beside it: LadybugDB cuts off what it cannot read.
pub(crate) fn keep(path: &Path) -> Result<PathBuf> {
    let copy = beside(path, ".wal.damaged");
    std::fs::copy(beside(path, LOGS[0]), &copy)?;
    Ok(copy)
}

/// Take the making of full-text indexes out of the log of a process that was
/// stopped. Asked before the database is opened.
///
/// LadybugDB 0.22.3 follows a null pointer when it plays that one record back: the
/// process that opens the database ends, and so does every later one. The index
/// holds nothing of its own, and everything else the log says is kept. What is left
/// of the index is made anew after the open.
pub(crate) fn mend(path: &Path) -> Result<()> {
    let logs = LOGS.map(|ending| beside(path, ending));
    let mended = |log: &PathBuf| std::fs::read(log).ok().and_then(|bytes| without_indexes(&bytes));
    if !logs.iter().any(|log| mended(log).is_some()) {
        return Ok(());
    }
    // Another process that has the database open is at work on this very index.
    let Some(_lock) = lock(path) else { return Ok(()) };
    for log in logs {
        let Some(bytes) = mended(&log) else { continue };
        // Whole or not at all: stopped here, the next open finds the log as it was.
        let draft = beside(path, ".wal.mended");
        let written = File::create(&draft)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&draft, &log));
        if written.is_err() {
            // It would take the last room of a disk that is full.
            let _ = std::fs::remove_file(&draft);
        }
        written.with_context(|| format!("cannot repair the log {}", log.display()))?;
    }
    Ok(())
}

/// The lock LadybugDB itself takes on the file of an open database, held until it
/// is dropped. `None` when another process has the database open. For a database
/// that is not open in this process: closing the file gives every lock up that the
/// process has on it.
#[cfg(unix)]
fn lock(path: &Path) -> Option<File> {
    use std::os::fd::AsRawFd;
    let file = File::options().read(true).write(true).open(path).ok()?;
    // SAFETY: a plain C structure of numbers, for which zero is a value.
    let mut all: libc::flock = unsafe { std::mem::zeroed() };
    all.l_type = libc::F_WRLCK as _;
    all.l_whence = libc::SEEK_SET as _;
    // SAFETY: the descriptor is open, and `all` outlives the call that reads it.
    let taken = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &all) } != -1;
    taken.then_some(file)
}

/// The locks of other systems are not known here, and nothing is changed without one.
#[cfg(not(unix))]
fn lock(_: &Path) -> Option<File> {
    None
}

/// A log begins with the number of its database and a byte that says that every
/// record is followed by a checksum. This head has a checksum too.
const DATABASE: usize = 16;
const HEAD: usize = DATABASE + 1 + CHECKSUM;
const CHECKSUM: usize = 8;

/// The first byte of a record that puts an entry into the catalog or takes one out,
/// and the byte in it that says that the entry is an index.
const CREATE_ENTRY: u8 = 14;
const DROP_ENTRY: u8 = 16;
const INDEX: u8 = 42;

/// The log without the full-text indexes that were made in it, or `None` when it
/// has none. An end that is no whole record stays as it is.
fn without_indexes(log: &[u8]) -> Option<Vec<u8>> {
    if *log.get(DATABASE)? != 1 {
        return None;
    }
    let mut kept = log.get(..HEAD)?.to_vec();
    let mut made = BTreeSet::new();
    let mut rest = &log[HEAD..];
    while let Some((record, length)) = first_record(rest) {
        let is_of_index = match record {
            [CREATE_ENTRY, INDEX, entry @ ..] => full_text_index(entry).is_some_and(|number| {
                made.insert(number);
                true
            }),
            [DROP_ENTRY, number @ .., INDEX, 0, 0, 0, 0, 0, 0, 0, 0] => made.contains(number),
            _ => false,
        };
        if !is_of_index {
            kept.extend_from_slice(&rest[..length]);
        }
        rest = &rest[length..];
    }
    kept.extend_from_slice(rest);
    (!made.is_empty()).then_some(kept)
}

/// The first record of `log`, and its length with the number in front of it that
/// says how long the record is, and the checksum behind it.
fn first_record(log: &[u8]) -> Option<(&[u8], usize)> {
    let (record, rest) = counted(log)?;
    (rest.len() >= CHECKSUM).then(|| (record, log.len() - rest.len() + CHECKSUM))
}

/// The bytes behind a number of eight bytes that says how many there are, and what
/// follows them.
fn counted(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (count, rest) = bytes.split_first_chunk()?;
    rest.split_at_checked(usize::try_from(u64::from_le_bytes(*count)).ok()?)
}

/// The number of an index entry, when the index is a full-text index: behind the
/// name come the number, a flag and the kind.
fn full_text_index(entry: &[u8]) -> Option<&[u8]> {
    let (_name, rest) = counted(entry)?;
    let (number, rest) = rest.split_at_checked(8)?;
    let (kind, _) = counted(rest.get(1..)?)?;
    (kind == b"FTS").then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(bytes: &[u8]) -> Vec<u8> {
        [&(bytes.len() as u64).to_le_bytes(), bytes, &[7; CHECKSUM]].concat()
    }

    fn text(text: &str) -> Vec<u8> {
        [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat()
    }

    /// The record of an index of that kind, with something behind it that is not read.
    fn index(number: u64, name: &str, kind: &str) -> Vec<u8> {
        let head = [&[CREATE_ENTRY, INDEX][..], &text(name), &number.to_le_bytes(), &[0]].concat();
        record(&[head, text(kind), vec![3; 40]].concat())
    }

    fn dropped(number: u64, entry: u8) -> Vec<u8> {
        record(&[&[DROP_ENTRY][..], &number.to_le_bytes(), &[entry], &[0; 8]].concat())
    }

    fn log(records: &[Vec<u8>]) -> Vec<u8> {
        [&[9; DATABASE][..], &[1], &[7; CHECKSUM], &records.concat()].concat()
    }

    #[test]
    fn only_the_full_text_indexes_that_were_made_are_taken_out_of_a_log() {
        let (begin, commit) = (record(&[1; 9]), record(&[2; 9]));
        let table = record(&[&[CREATE_ENTRY, 0][..], &text("3_mem_fts"), &text("FTS")].concat());
        let found = log(&[
            begin.clone(),
            dropped(4, INDEX),
            table.clone(),
            index(5, "3_mem_fts", "FTS"),
            commit.clone(),
            index(6, "3__PK", "HASH"),
            dropped(5, INDEX),
            dropped(5, 0),
            index(7, "3_mem_fts", "FTS"),
        ]);
        let kept = [
            begin,
            dropped(4, INDEX),
            table,
            commit,
            index(6, "3__PK", "HASH"),
            dropped(5, 0),
        ];
        assert_eq!(without_indexes(&found), Some(log(&kept)));
        assert_eq!(without_indexes(&log(&kept)), None, "nothing is left to repair");
    }

    #[test]
    fn a_log_that_ends_in_the_middle_of_a_record_keeps_its_end() {
        let whole = log(&[index(5, "3_mem_fts", "FTS"), record(&[2; 9])]);
        for cut in 1..record(&[2; 9]).len() {
            let mut kept = log(&[record(&[2; 9])]);
            kept.truncate(kept.len() - cut);
            assert_eq!(without_indexes(&whole[..whole.len() - cut]), Some(kept));
        }
        // The index itself was not written whole: LadybugDB does not get to it.
        let half = log(&[record(&[2; 9]), index(5, "3_mem_fts", "FTS")]);
        assert_eq!(without_indexes(&half[..half.len() - 1]), None);
        for length in 0..HEAD {
            assert_eq!(without_indexes(&whole[..length]), None);
        }
    }
}

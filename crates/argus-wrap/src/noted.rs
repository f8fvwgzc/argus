//! What Argus writes down about a session of Codex's: the rules it has had
//! ([`crate::rules`]), and what its shell does not run as a program
//! ([`crate::startup`]). Each is a file of its own, which only the user can read.

use argus_proxy::keep::{create_private, create_private_dir};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Notes that were not used for so many days go. A session that is still open
/// then starts over.
const KEPT_FOR: u32 = 60;

/// The notes of one session.
pub struct Noted {
    folder: PathBuf,
    session: String,
}

impl Noted {
    /// The session is named as Codex names it to its hooks, its sub-agents
    /// included. `None` for a name that is none.
    pub fn of(folder: &Path, session: &str) -> Option<Noted> {
        let is_id =
            (8..=64).contains(&session.len()) && session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        is_id.then(|| Noted {
            folder: folder.to_path_buf(),
            session: session.to_string(),
        })
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    fn file(&self, about: &str) -> PathBuf {
        self.folder.join(format!("{}.{about}.json", self.session))
    }

    /// What is noted `about` something, nothing included; `None` when it cannot be read.
    pub fn read<T: DeserializeOwned + Default>(&self, about: &str) -> Option<T> {
        match fs::read(self.file(about)) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(e) if e.kind() == ErrorKind::NotFound => Some(T::default()),
            Err(_) => None,
        }
    }

    pub fn write(&self, about: &str, note: &impl Serialize) -> std::io::Result<()> {
        let file = self.file(about);
        let first = !file.exists();
        create_private_dir(&self.folder)?;
        // Several commands may start at once: each writes a file of its own and gives it the name.
        let part = file.with_extension(format!("{}.part", std::process::id()));
        let written = create_private(&part)
            .and_then(|mut file| file.write_all(&serde_json::to_vec(note)?))
            .and_then(|()| fs::rename(&part, &file));
        if written.is_err() {
            let _ = fs::remove_file(&part);
        } else if first {
            self.tidy();
        }
        written
    }

    /// A note is in use: its time starts again, once a day.
    pub fn keep(&self, about: &str) {
        let file = self.file(about);
        if is_older(&file, DAY) {
            let _ = File::options()
                .append(true)
                .open(&file)
                .and_then(|f| f.set_modified(SystemTime::now()));
        }
    }

    fn tidy(&self) {
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let file = entry.path();
            let ours = file.extension().is_some_and(|e| e == "json" || e == "part");
            if ours && is_older(&file, DAY * KEPT_FOR) {
                let _ = fs::remove_file(file);
            }
        }
    }
}

fn is_older(file: &Path, than: Duration) -> bool {
    let changed = fs::metadata(file).and_then(|m| m.modified());
    changed.is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > than))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_there_for_its_session_until_nobody_uses_it() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("noted");
        let (one, two) = (
            Noted::of(&folder, "0199-aaaa").unwrap(),
            Noted::of(&folder, "0199-bbbb").unwrap(),
        );
        assert_eq!(one.read::<Vec<u8>>("x"), Some(vec![]));
        one.write("x", &vec![1]).unwrap();
        assert_eq!(one.read::<Vec<u8>>("x"), Some(vec![1]));
        assert_eq!(one.read::<Vec<u8>>("y"), Some(vec![]));
        assert_eq!(two.read::<Vec<u8>>("x"), Some(vec![]));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing else is left there");
        // Used now and then it stays, and another session's note takes away what nobody used.
        let age = |about: &str, days: u32| {
            let file = File::options().append(true).open(one.file(about)).unwrap();
            file.set_modified(SystemTime::now() - DAY * days).unwrap();
        };
        one.write("y", &vec![2]).unwrap();
        age("x", 61);
        age("y", 59);
        one.keep("y");
        fs::write(folder.join("not a note"), "").unwrap();
        two.write("x", &vec![3]).unwrap();
        assert_eq!(one.read::<Vec<u8>>("x"), Some(vec![]));
        assert_eq!(one.read::<Vec<u8>>("y"), Some(vec![2]));
        assert!(!is_older(&one.file("y"), DAY));
        assert!(folder.join("not a note").exists());
    }

    #[test]
    fn what_cannot_be_read_or_written_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        for id in ["", "../../etc", "a b c d e f", "short", &"x".repeat(65)] {
            assert!(Noted::of(tmp.path(), id).is_none(), "{id}");
        }
        fs::write(tmp.path().join("file"), "").unwrap();
        let nowhere = Noted::of(&tmp.path().join("file/below"), "0199-aaaa").unwrap();
        assert!(nowhere.write("x", &1).is_err());
        let broken = Noted::of(tmp.path(), "0199-cccc").unwrap();
        fs::write(broken.file("x"), "not a note").unwrap();
        assert_eq!(broken.read::<Vec<u8>>("x"), None);
    }
}

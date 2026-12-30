//! A step of git in a copy that did not come to its end.
//!
//! Git writes the files first and moves the branch last. When the disk is full in between, or a
//! folder cannot be written, some files have the new text, some only its beginning and some are
//! gone, while the branch is where it was: all of that looks like changes of whoever works there,
//! and would be sent as such. So a note says where git was to go, and what git wrote on the way is
//! taken back. What somebody saved in that moment stays.

use super::{blobs, check_id};
use crate::commit::os_path;
use crate::place::Place;
use crate::quiet::Quiet;
use anyhow::{anyhow, bail, Context, Result};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The note, beside the index of the copy: the commit it was at and the one it was to go to.
const NOTE: &str = "argus-forward";
/// How many files one git reads.
const AT_ONCE: usize = 50;

pub(super) fn begins(place: &Place, from: &str, to: &str) -> Result<()> {
    let note = place.entry.join(NOTE);
    std::fs::write(&note, format!("{from} {to}\n")).with_context(|| format!("cannot write {}", note.display()))
}

pub(super) fn is_over(place: &Place) {
    let _ = std::fs::remove_file(place.entry.join(NOTE));
}

/// Take back what git wrote on a step that did not come to its end, in the copy whose branch is
/// at `head`. After an error the note is still there, for the next time.
pub(crate) fn take_back(git: &Quiet, place: &Place, head: &str) -> Result<()> {
    let Ok(note) = std::fs::read_to_string(place.entry.join(NOTE)) else {
        return Ok(());
    };
    let to = note.split_once(' ').filter(|(from, _)| *from == head);
    let to = to.map(|(_, to)| to.trim_end()).filter(|to| check_id(to).is_ok());
    // The branch went on, or that commit is gone: then there is nothing to compare with.
    if let Some(to) = to.filter(|to| git.output(&["cat-file", "-e", to]).is_ok_and(|out| out.ok)) {
        put_back(git, place, head, to).context("a step of git stopped in the middle, and could not be taken back")?;
    }
    is_over(place);
    Ok(())
}

/// What lies at a place in the folder.
#[derive(Debug, PartialEq, Eq)]
enum Now {
    Nothing,
    File {
        text: Vec<u8>,
        runs: bool,
    },
    Link(Vec<u8>),
    /// A folder, or a file in the place of a folder above it.
    Other,
}

impl Now {
    fn at(at: &Path) -> Result<Now> {
        let meta = match at.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Now::Nothing),
            Err(e) if e.kind() == ErrorKind::NotADirectory => return Ok(Now::Other),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", at.display())),
        };
        let read = || match () {
            () if meta.is_file() => Ok(Now::File {
                text: std::fs::read(at)?,
                runs: meta.permissions().mode() & 0o100 != 0,
            }),
            () if meta.is_symlink() => Ok(Now::Link(std::fs::read_link(at)?.as_os_str().as_bytes().to_vec())),
            () => Ok(Now::Other),
        };
        read().map_err(|e: std::io::Error| anyhow!("cannot read {}: {e}", at.display()))
    }

    /// As git writes it, from the mode and the text of a commit.
    fn of(mode: &str, text: &[u8]) -> Now {
        match mode {
            "120000" => Now::Link(text.to_vec()),
            _ => Now::File {
                text: text.to_vec(),
                runs: mode == "100755",
            },
        }
    }

    /// Whether git was here on its way to `new`: that is there, or the beginning of its text.
    fn is_on_the_way_to(&self, new: &Now) -> bool {
        match (self, new) {
            (Now::File { text, .. }, Now::File { text: new, .. }) => new.starts_with(text),
            _ => self == new,
        }
    }
}

fn put_back(git: &Quiet, place: &Place, from: &str, to: &str) -> Result<()> {
    let list = [
        "diff-tree",
        "-r",
        "--no-renames",
        "--raw",
        "--no-abbrev",
        "-z",
        from,
        to,
    ];
    let listed = git.run(&list)?;
    // `:<mode> <mode> <id> <id> <letter>`, and the path. A mode of zeros: there is none.
    let mut fields = listed.split(|b| *b == 0);
    let mut changes: Vec<([String; 4], PathBuf)> = Vec::new();
    while let (Some(front), Some(path)) = (fields.next(), fields.next()) {
        let front = String::from_utf8_lossy(front);
        let mut parts = front.trim_start_matches(':').split(' ').map(str::to_string);
        let mut part = || {
            parts
                .next()
                .ok_or_else(|| anyhow!("git did not say what a step changes"))
        };
        changes.push(([part()?, part()?, part()?, part()?], os_path(path)));
    }
    // A submodule is no file of this repository.
    changes.retain(|([old, new, ..], _)| old != "160000" && new != "160000");
    let is_none = |mode: &str| mode == "000000";
    // First what is new, as it can be in the place of a folder or of a file that comes back.
    changes.sort_by_key(|([old, ..], _)| !is_none(old));
    for some in changes.chunks(AT_ONCE) {
        let ids = some
            .iter()
            .flat_map(|([old, new, old_id, new_id], _)| [(old, old_id), (new, new_id)]);
        let ids: String = ids
            .filter(|(mode, _)| !is_none(mode))
            .map(|(_, id)| format!("{id}\n"))
            .collect();
        let said = git.fed(&["cat-file", "--batch"], ids.as_bytes())?;
        let mut texts = blobs(&said).into_iter();
        let mut one = |mode: &str| match is_none(mode) {
            true => Ok(Now::Nothing),
            false => match texts.next().flatten() {
                Some(text) => Ok(Now::of(mode, text)),
                None => bail!("git did not say what is in the files of a step"),
            },
        };
        for ([old, new, ..], path) in some {
            let (old, new) = (one(old)?, one(new)?);
            bring_back(place, path, &old, &new)?;
        }
    }
    Ok(())
}

/// Bring one file back to `old` when what lies there is from git's way to `new`.
fn bring_back(place: &Place, path: &Path, old: &Now, new: &Now) -> Result<()> {
    let at = place.folder.join(path);
    let mut above = place.folder.clone();
    let mut parts = path.parent().into_iter().flat_map(Path::components);
    let by_a_link = parts.any(|part| {
        above.push(part);
        above.is_symlink()
    });
    let now = Now::at(&at)?;
    // Git takes a file away before it writes it.
    let is_git = now == Now::Nothing || now.is_on_the_way_to(new);
    if by_a_link || now == *old || !is_git {
        return Ok(());
    }
    let failed = |e: std::io::Error| anyhow!("cannot write {}: {e}", at.display());
    if *old == Now::Nothing {
        std::fs::remove_file(&at).map_err(failed)?;
        // The folders git made for it go with it. One that is not empty does not.
        let above = path.ancestors().skip(1).filter(|dir| !dir.as_os_str().is_empty());
        let _ = above
            .map(|dir| std::fs::remove_dir(place.folder.join(dir)))
            .take_while(|gone| gone.is_ok())
            .count();
        return Ok(());
    }
    // Written beside the copy, where nobody looks, so that it is there at once and whole.
    let name = place
        .folder
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let beside = place.folder.with_file_name(format!(".{name}.back"));
    let _ = std::fs::remove_file(&beside);
    let written = (|| {
        match old {
            Now::File { text, runs } => {
                std::fs::write(&beside, text)?;
                let mode = std::fs::metadata(&beside)?.permissions().mode();
                let mode = if *runs { mode | (mode & 0o444) >> 2 } else { mode };
                std::fs::set_permissions(&beside, PermissionsExt::from_mode(mode))?;
            }
            Now::Link(to) => std::os::unix::fs::symlink(os_path(to), &beside)?,
            Now::Nothing | Now::Other => return Ok(()),
        }
        std::fs::create_dir_all(at.parent().unwrap_or(&place.folder))
    })();
    // Somebody can have saved it while that was written.
    let moved = match written {
        Ok(()) if Now::at(&at)? == now => std::fs::rename(&beside, &at),
        other => other,
    };
    let _ = std::fs::remove_file(&beside);
    moved.map_err(failed)
}

//! A folder with the files of one commit, for the agents of members who only read. Nobody works in
//! it: it is a worktree on no branch, beside the copies and not among them, and what lies in it can
//! be made again at any time.
//!
//! Each has a folder of its own below `reading` in Argus's data folder. The path of its repository is
//! written down there before git makes anything, so one that was half made, or whose repository was
//! forgotten since, is still found and taken away.

use super::{check_id, commit_of};
use crate::checkout::{add_again, tail, CHECKOUT};
use crate::place::Place;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::ProjectInfo;
use anyhow::{bail, Context, Result};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const ALL: &str = "reading";
/// The file with the path of the repository, and the worktree beside it.
const OF: &str = "repository";
const FILES: &str = "files";

fn is_name(name: &str) -> bool {
    let sign = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-');
    (1..=100).contains(&name.len()) && name.bytes().all(sign)
}

/// The folder of the reading folder `name`, by its real path, as git notes it.
fn home_of(data_dir: &Path, name: &str) -> PathBuf {
    let data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    data.join(ALL).join(name)
}

/// Where the files of the reading folder `name` are.
pub fn reading_folder(data_dir: &Path, name: &str) -> PathBuf {
    home_of(data_dir, name).join(FILES)
}

/// The names of all reading folders there are, whole ones and half made ones.
pub fn readings(data_dir: &Path) -> Vec<String> {
    let all = std::fs::read_dir(data_dir.join(ALL)).into_iter().flatten().flatten();
    let names = all.filter_map(|entry| entry.file_name().into_string().ok());
    names.filter(|name| is_name(name)).collect()
}

/// The reading folder `name` with the files of the commit `at` of the project: made when it is not
/// there, and moved when it has another commit. Nobody may read in it meanwhile. No hook runs, and
/// no filter.
pub fn ready_to_read(project: &ProjectInfo, data_dir: &Path, name: &str, at: &str) -> Result<PathBuf> {
    if !is_name(name) {
        bail!("that is no name of a folder");
    }
    check_id(at)?;
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    if commit_of(root, at)?.is_none() {
        bail!("{} does not have the commit {}", project.name, &at[..8]);
    }
    let home = home_of(data_dir, name);
    let folder = home.join(FILES);
    let known = std::fs::read_to_string(home.join(OF)).is_ok_and(|of| Path::new(&of) == root);
    if known && is_moved(root, &folder, at).unwrap_or(false) {
        return Ok(folder.canonicalize()?);
    }
    remove_reading(data_dir, name)?;
    let of = root
        .to_str()
        .context("the folder of the repository has no readable name")?;
    std::fs::create_dir_all(&home)
        .and_then(|()| std::fs::write(home.join(OF), of))
        .with_context(|| format!("cannot make the folder {}", home.display()))?;
    let path = folder.to_str().context("the data folder has no readable name")?;
    let made = add_again(|| {
        let add = ["worktree", "add", "--quiet", "--detach", "--", path, at];
        let out = Quiet::for_others(root, CHECKOUT)?.output(&add)?;
        if !out.ok {
            bail!("{}", tail(&String::from_utf8_lossy(&out.stderr)));
        }
        let place = Place::of(root, &folder)?;
        place.note_for_others()?;
        Ok(place.folder)
    });
    if made.is_err() {
        let _ = remove_reading(data_dir, name);
    }
    made.context("git could not make a folder to read in")
}

/// Move the worktree to the commit. `false`, or an error, when it is not what it should be.
fn is_moved(root: &Path, folder: &Path, at: &str) -> Result<bool> {
    let git = Quiet::in_place(&Place::of(root, folder)?, CHECKOUT)?;
    let is_there = || -> Result<bool> {
        let status = git.status(&["--no-renames", "--untracked-files=no"])?;
        Ok(status.branch.is_none() && status.oid.as_deref() == Some(at) && status.changed.is_empty())
    };
    if is_there()? {
        return Ok(true);
    }
    // Nothing in it is anybody's work.
    let out = git.output(&["checkout", "--quiet", "--force", "--detach", at, "--"])?;
    Ok(out.ok && is_there()?)
}

/// Take the reading folder `name` away, with what git notes of it. One that is not there is no error.
pub fn remove_reading(data_dir: &Path, name: &str) -> Result<()> {
    if !is_name(name) {
        bail!("that is no name of a folder");
    }
    let home = home_of(data_dir, name);
    let folder = home.join(FILES);
    match home.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => bail!("{} is no folder", home.display()),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let root = std::fs::read_to_string(home.join(OF)).ok().map(PathBuf::from);
    if let Some(root) = root.filter(|root| root.is_dir()) {
        // Without the repository there is nobody to wait for and no note to take away.
        if let Ok(_held) = hold_for_a_step(&root) {
            // Its own files first: git refuses a folder in which a part is missing, and takes its note
            // away when there is none.
            if folder.symlink_metadata().is_ok() {
                std::fs::remove_dir_all(&folder)
                    .with_context(|| format!("cannot remove the folder {}", folder.display()))?;
            }
            if Place::known_gone(&root, &folder) {
                let path = folder.to_string_lossy();
                let out =
                    Quiet::at(&root, CHECKOUT)?.output(&["worktree", "remove", "--force", "--force", "--", &path])?;
                if !out.ok && Place::known_gone(&root, &folder) {
                    bail!(
                        "git could not remove a folder: {}",
                        tail(&String::from_utf8_lossy(&out.stderr))
                    );
                }
            }
        } else if crate::git::common_dir(&root).is_some() {
            bail!(crate::quiet::BUSY);
        }
    }
    std::fs::remove_dir_all(&home).with_context(|| format!("cannot remove the folder {}", home.display()))
}

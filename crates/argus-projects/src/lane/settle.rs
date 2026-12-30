//! A conflict, settled in a copy by a person or an agent.
//!
//! The two commits are put together with git's marks in the files, as a commit that nobody else
//! ever gets, and the copy goes forward to it. Nothing of the folder can be lost that way, which a
//! `git merge` in it could do. What is there when it is settled becomes a commit with the same two
//! parents, and the one with the marks is gone.

use super::copies::{advance, not_ready};
use super::joined::{entries_at, merged, Merged, MARKS};
use super::undo::in_the_way;
use super::{blobs, check_id, check_with, contains, names_in, Copy};
use crate::actions::LIMIT;
use crate::checkout::{some_of, CHECKOUT};
use crate::commit::{guides_agents, inside, stage_wanted, with_name, Author, Before};
use crate::place::Place;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::ProjectInfo;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A conflict that is being settled in a copy. The caller keeps it until it is over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settling {
    /// The commit that did not fit.
    pub offered: String,
    /// The line it is put together with.
    pub line: String,
    /// The commit with the marks. While the branch of the copy has it, the conflict is not
    /// settled; when the branch does not have it, this note is about nothing any more.
    pub merged: String,
    /// Where the copy was before.
    pub back: String,
    /// The files both changed.
    pub files: Vec<String>,
    /// Those of them that have no marks, as a picture or a file that one side deleted: somebody
    /// says that they are right as they are.
    pub choose: Vec<String>,
}

/// How many files of a conflict one git reads.
const READ_AT_ONCE: usize = 100;

/// Files of notes, where a line of `=` signs can stand under a title.
const NOTES: [&str; 6] = ["md", "markdown", "mdx", "rst", "txt", "adoc"];

/// Whether a line of `text` is one that git wrote between the two sides of a conflict.
fn has_marks(path: &str, text: &[u8]) -> bool {
    let ending = path
        .rsplit_once('.')
        .map_or("", |(_, ending)| ending)
        .to_ascii_lowercase();
    let is_note = NOTES.contains(&ending.as_str());
    text.split(|b| *b == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some((mark, rest)) = line.split_at_checked(7) else {
            return false;
        };
        match mark {
            b"<<<<<<<" | b">>>>>>>" | b"|||||||" => rest.is_empty() || rest[0] == b' ',
            b"=======" => rest.is_empty() && !is_note,
            _ => false,
        }
    })
}

/// Why [`settle_start`] leaves the copy as it is when there is no conflict any more.
pub const FIT: &str = "the changes fit together now";

/// Begin to settle: `offered` and `line` come together in `copy`, whose own commits are in one of
/// the two. In the files the lines of `offered` stand first and those of the line after them.
///
/// `keep` is called with the note before the folder changes and writes it down for good: after an
/// end of the program in between, the copy has a commit with marks that nobody may get. The inner
/// error is the reason why the copy stays as it is, as the end of a sentence; then the note is
/// about nothing.
pub fn settle_start(
    project: &ProjectInfo,
    copy: &Copy,
    line: &str,
    offered: &str,
    keep: &mut dyn FnMut(&Settling) -> Result<()>,
) -> Result<Result<Settling, String>> {
    [line, offered].into_iter().try_for_each(check_id)?;
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    let place = Place::of(root, &copy.path)?;
    let git = Quiet::in_place(&place, CHECKOUT)?;
    if let Some(why) = not_ready(&git, &place, copy)? {
        return Ok(Err(why));
    }
    let head = copy.head(project)?;
    if !contains(root, line, &head)? && !contains(root, offered, &head)? {
        return Ok(Err("it has commits that are not in the branch yet".to_string()));
    }
    let here = Quiet::at(root, LIMIT)?;
    let (files_id, files) = match merged(&here, offered, line, line)? {
        Merged::Marked { files_id, files } => (files_id, files),
        Merged::Clean(_) => return Ok(Err(FIT.to_string())),
    };
    if let Some(why) = check_with(root, &[], &files_id)? {
        return Ok(Err(why));
    }
    let choose = unmarked(&here, project, &files_id, &files)?;
    let marks = here
        .with("GIT_AUTHOR_NAME", "Argus")
        .with("GIT_AUTHOR_EMAIL", "argus@argus.invalid")
        .with("GIT_COMMITTER_NAME", "Argus")
        .with("GIT_COMMITTER_EMAIL", "argus@argus.invalid");
    let merged = marks.text(&["commit-tree", &files_id, "-p", line, "-p", offered, "-m", MARKS])?;
    check_id(&merged)?;
    let settling = Settling {
        offered: offered.to_string(),
        line: line.to_string(),
        merged,
        back: head,
        files,
        choose,
    };
    keep(&settling)?;
    let moved = advance(project, &git, &place, copy, &settling.back, &settling.merged)?;
    Ok(moved.map(|()| settling))
}

/// Those of `files` that have no marks in the commit or the files `id`: pictures, links, and what
/// is not there.
fn unmarked(git: &Quiet, project: &ProjectInfo, id: &str, files: &[String]) -> Result<Vec<String>> {
    let entries = files.iter().zip(entries_at(&project.root, id, files)?);
    let texts = entries.filter_map(|(file, entry)| Some((file, entry.filter(|(mode, _)| mode.starts_with("100"))?.1)));
    let texts: Vec<(&String, String)> = texts.collect();
    let mut marked: HashSet<&String> = HashSet::new();
    // One git for many files: two people can have let a program write every file anew. Not one for
    // all of them, as what it says is in the memory.
    for some in texts.chunks(READ_AT_ONCE) {
        let ids: String = some.iter().map(|(_, id)| format!("{id}\n")).collect();
        let said = git.fed(&["cat-file", "--batch"], ids.as_bytes())?;
        let found = blobs(&said);
        if found.len() != some.len() {
            bail!("git did not say what is in the files of the conflict");
        }
        for ((file, _), text) in some.iter().zip(found) {
            // One that nobody can read is not settled.
            if text.is_none_or(|text| has_marks(file, text)) {
                marked.insert(file);
            }
        }
    }
    Ok(files.iter().filter(|file| !marked.contains(file)).cloned().collect())
}

/// The files that still have marks.
pub fn settle_left(copy: &Copy, settling: &Settling) -> Result<Vec<String>> {
    let left = settling.files.iter().filter(|file| {
        let is_file = copy.path.join(file).symlink_metadata().is_ok_and(|meta| meta.is_file());
        // One that nobody can read is not settled.
        let text = || std::fs::read(inside(&copy.path, file)?).ok();
        is_file && text().is_none_or(|text| has_marks(file, &text))
    });
    Ok(left.cloned().collect())
}

/// End it: what lies in the copy becomes one commit on the line and the offered commit, and the
/// copy's branch is there. It comes back, to be offered as any other. The inner error names the
/// files that still have marks, and those of [`Settling::choose`] that are not in `chosen`; of an
/// agent also those that say how agents work, which a person settles.
///
/// Commits that somebody made on top of the marks meanwhile are gone as such, and what they
/// changed is in the new one. What `commit::commit_all` leaves out is left out here too, but for
/// the files of the conflict: both sides have them already.
pub fn settle_done(
    project: &ProjectInfo,
    copy: &Copy,
    settling: &Settling,
    chosen: &[String],
    message: &str,
    by: &Author,
) -> Result<Result<String, Vec<String>>> {
    let message = message.trim();
    if message.is_empty() || message.contains('\0') {
        bail!("a commit needs a message, without NUL characters");
    }
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    let (place, git, head) = at_work(project, copy, settling)?;
    git.refuse_programs()?;
    let marked: HashSet<String> = settle_left(copy, settling)?.into_iter().collect();
    let is_open = |file: &&String| {
        marked.contains(*file)
            || settling.choose.contains(file) && !chosen.contains(file)
            || by.agent && guides_agents(file)
    };
    let left: Vec<String> = settling.files.iter().filter(is_open).cloned().collect();
    if !left.is_empty() {
        return Ok(Err(left));
    }
    let before = Before::of(&git)?;
    let staged = stage_wanted(&git, &place.folder, &head, usize::MAX, by.agent)?;
    let kept = staged.left_out.iter().map(|(row, _)| row.path.as_str());
    let kept: Vec<&str> = kept
        .filter(|path| settling.files.iter().any(|file| file == path))
        .collect();
    if !kept.is_empty() {
        let foreign = git.fed(&["check-attr", "-z", "--stdin", "filter"], &ended(&kept))?;
        let foreign = names_in(&foreign);
        if let Some(name) = git.filters().foreign.iter().find(|name| foreign.contains(name)) {
            bail!("the settings of this repository name a program ({name}) for a file of the conflict, and Argus starts none: fix it in a terminal");
        }
        git.fed(
            &["update-index", "--add", "--remove", "--replace", "-z", "--stdin"],
            &ended(&kept),
        )?;
    }
    let files_id = git.text(&["write-tree"])?;
    // Not what lies in the folder: somebody can have written there in between.
    let without = unmarked(&git, project, &files_id, &settling.files)?;
    let marked: Vec<String> = settling
        .files
        .iter()
        .filter(|file| !without.contains(file))
        .cloned()
        .collect();
    if !marked.is_empty() {
        return Ok(Err(marked));
    }
    let (line, offered) = (settling.line.as_str(), settling.offered.as_str());
    let make = ["commit-tree", &files_id, "-p", line, "-p", offered, "-F", "-"];
    let commit = with_name(&git, by).fed(&make, format!("{message}\n").as_bytes())?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    check_id(&commit)?;
    let note = "commit (merge): a conflict is fixed";
    git.run(&["update-ref", "-m", note, &copy.name(), &commit, &head])?;
    before.keep();
    Ok(Ok(commit))
}

/// Paths for a git that reads them, each with a NUL behind it.
fn ended(paths: &[&str]) -> Vec<u8> {
    paths.iter().flat_map(|path| [path.as_bytes(), &[0]].concat()).collect()
}

/// The copy in which `settling` is not over: its place, git there, and the commit it is at.
fn at_work(project: &ProjectInfo, copy: &Copy, settling: &Settling) -> Result<(Place, Quiet, String)> {
    let place = Place::of(&project.root, &copy.path)?;
    let git = Quiet::in_place(&place, CHECKOUT)?;
    if let Some(why) = not_ready(&git, &place, copy)? {
        bail!("{why}");
    }
    let head = copy.head(project)?;
    if !contains(&project.root, &head, &settling.merged)? {
        bail!("this conflict is not in the copy any more");
    }
    Ok((place, git, head))
}

/// Give it up: the copy goes back to where it was. What was written into the files of the conflict
/// is gone; an error, and nothing done, when another change would be lost. Nothing happens when
/// the copy does not have the conflict any more.
pub fn settle_stop(project: &ProjectInfo, copy: &Copy, settling: &Settling) -> Result<()> {
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    if !contains(root, &copy.head(project)?, &settling.merged)? {
        return Ok(());
    }
    let (place, git, head) = at_work(project, copy, settling)?;
    if head != settling.merged {
        bail!("there are new commits on top of the conflict, which would be lost: fix it instead");
    }
    let (from, back) = (settling.merged.as_str(), settling.back.as_str());
    let differ = |what: &[&str]| -> Result<Vec<String>> {
        let list = [
            &["diff-tree", "-r", "--no-renames", "--name-only", "-z"],
            what,
            &[from, back],
        ]
        .concat();
        Ok(names_in(&git.run(&list)?))
    };
    let is_other = |path: &String| !settling.files.contains(path);
    let change: HashSet<String> = differ(&[])?.into_iter().filter(is_other).collect();
    let changed = git.status(&["--no-renames", "--untracked-files=all"])?.changed;
    let mut lost: Vec<String> = changed.into_iter().filter(|path| change.contains(path)).collect();
    // Where a file comes back, git writes over one that it ignores, and takes a folder away with
    // all that lies in it.
    let come_back: Vec<String> = differ(&["--diff-filter=A"])?.into_iter().filter(is_other).collect();
    let is_there = |path: &String| place.folder.join(path).symlink_metadata().is_ok();
    let is_folder = |path: &String| {
        let meta = place.folder.join(path).symlink_metadata();
        meta.is_ok_and(|meta| meta.is_dir())
    };
    let is_file = |path: &&String| is_there(path) && !is_folder(path);
    lost.extend(come_back.iter().filter(is_file).cloned());
    let go = differ(&["--diff-filter=D"])?;
    lost.extend(in_the_way(root, &place.folder, back, &come_back, &go)?);
    lost.dedup();
    if !lost.is_empty() {
        bail!("changes that are not committed would be lost: {}", some_of(&lost));
    }
    let entries = entries_at(root, from, &settling.files)?;
    let (here, gone): (Vec<_>, Vec<_>) = settling
        .files
        .iter()
        .zip(entries)
        .partition(|(_, entry)| entry.is_some());
    let paths = |files: Vec<(&String, _)>| files.into_iter().map(|(file, _)| file.clone()).collect::<Vec<String>>();
    let (here, gone) = (paths(here), paths(gone));
    let ended = |files: &[String]| ended(&files.iter().map(String::as_str).collect::<Vec<_>>());
    if !gone.is_empty() {
        git.fed(&["update-index", "--force-remove", "-z", "--stdin"], &ended(&gone))?;
        for file in &gone {
            let at = place.folder.join(file);
            let parent = at.parent().and_then(|dir| dir.canonicalize().ok());
            if parent.is_some_and(|dir| dir.starts_with(&place.folder)) && is_there(file) {
                std::fs::remove_file(&at).with_context(|| format!("cannot take {file} back"))?;
            }
        }
    }
    if !here.is_empty() {
        let restore = [
            "restore",
            "--source",
            from,
            "--staged",
            "--worktree",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        git.clone()
            .with("GIT_LITERAL_PATHSPECS", "1")
            .fed(&restore, &ended(&here))?;
    }
    git.run(&["reset", "--quiet", "--keep", back])?;
    if copy.head(project)? != back {
        bail!("git did not bring the copy back");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_of_a_conflict_are_known() {
        for text in [
            "a\n<<<<<<< 1234\nb\n",
            ">>>>>>> x",
            "a\r\n=======\r\nb",
            "||||||| base\n",
            "<<<<<<<\n",
        ] {
            assert!(has_marks("src/a.rs", text.as_bytes()), "{text}");
        }
        for text in [
            "",
            "a",
            "<<<<<<<<\n",
            " <<<<<<< a\n",
            "========\n",
            "x = a << 7;\n",
            "<<<<<<<a\n",
        ] {
            assert!(!has_marks("src/a.rs", text.as_bytes()), "{text}");
        }
        let title = b"Welcome\n=======\n";
        assert!(!has_marks("README.md", title) && has_marks("README.md", b"<<<<<<< a\nWelcome\n"));
        assert!(has_marks("a.py", title));
    }
}

//! Two commits put together among git's objects, without a folder.

use super::{ask, check_id, check_tree, check_with, commit_of, names_in};
use crate::git;
use crate::quiet::Quiet;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

/// Longest one merge may take.
const LIMIT: Duration = Duration::from_secs(60);
/// How the merges are made, whatever the settings here say: two computers make the same one.
const MERGE: [&str; 8] = [
    "-c",
    "merge.conflictStyle=merge",
    "-c",
    "merge.renames=true",
    "-c",
    "merge.directoryRenames=conflict",
    "-c",
    "diff.algorithm=histogram",
];
/// What the commit of a merge says.
const MERGED: &str = "Put changes of the team together";
/// What the first line of a commit with marks says ([`super::settle_start`]). It is never offered;
/// if one gets here all the same, it is not taken.
pub(super) const MARKS: &str = "Not fixed yet: this commit has the marks of a conflict in its files";

/// How something is asked about one commit. Not with `git show`: that compares its files with those
/// of the commit before, also when nobody wants to see them.
const ONE: [&str; 6] = [
    "-c",
    "i18n.logOutputEncoding=utf-8",
    "log",
    "--no-walk",
    "--no-show-signature",
    "--no-patch",
];

/// Whether the repository has `commit`.
pub fn has(repository: &Path, commit: &str) -> bool {
    check_id(commit).is_ok() && commit_of(repository, commit).is_ok_and(|found| found.is_some())
}

/// Whether `newer` has `older`: it is the same commit or one that was made before it. An error
/// when the repository lacks one of the two.
pub fn contains(repository: &Path, newer: &str, older: &str) -> Result<bool> {
    [newer, older].into_iter().try_for_each(check_id)?;
    let args = ["merge-base", "--is-ancestor", older, newer];
    let said = ask(repository, &args)?;
    // Git says nothing when the answer is no.
    if !said.ok && !said.stderr.is_empty() {
        said.good(&args)?;
        return Ok(false);
    }
    Ok(said.ok)
}

/// Whether the git of this computer can put commits together without a folder: from 2.38 on.
/// Looked up once.
pub fn can_merge() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| {
        let said = git::output(Path::new("/"), &["--version"], &[]);
        said.is_ok_and(|said| is_new_enough(&String::from_utf8_lossy(&said.stdout)))
    })
}

/// `git version 2.50.1 (Apple Git-155)`.
fn is_new_enough(said: &str) -> bool {
    let version = said.split_whitespace().nth(2).unwrap_or_default();
    let mut parts = version.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (2, 38)
}

/// What became of a commit that was offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Joined {
    /// This commit has the line and what was offered. It is the offered one itself where that has
    /// the line already, and the line where that has the offered one.
    Commit(String),
    /// Both changed the same lines of these files.
    Conflict { files: Vec<String> },
    /// It cannot be taken, for the reason that the end of a sentence says.
    Refused { why: String },
}

/// The files of two commits put together.
pub(super) enum Merged {
    Clean(String),
    /// With the marks of git in the files that both changed.
    Marked {
        files_id: String,
        files: Vec<String>,
    },
}

/// Put the files of two commits together; in a conflict the lines of `first` stand first. How a file
/// is put together says the branch, `line`. `git` is of the repository itself.
pub(super) fn merged(git: &Quiet, first: &str, second: &str, line: &str) -> Result<Merged> {
    if !can_merge() {
        bail!("the git of this computer is too old to put changes together: Argus needs 2.38 or newer");
    }
    git.refuse_programs()?;
    let what = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "-z",
        "--no-messages",
        first,
        second,
    ];
    let args = [&MERGE[..], &what].concat();
    // Else `.gitattributes` says it as it lies in the user's folder just now. A git before 2.41
    // does not know this and does that.
    let git = git.clone().with("GIT_ATTR_SOURCE", line);
    let said = git.output(&args)?;
    let (id, names) = said
        .stdout
        .split_at(said.stdout.iter().position(|b| *b == 0).unwrap_or(0));
    let files_id = String::from_utf8_lossy(id).into_owned();
    if check_id(&files_id).is_err() {
        said.good(&args)?;
        bail!("git did not say what the merge gave");
    }
    // Only a merge that was made has an id. What git says beside it is no error: it warns of a line
    // in `.gitattributes` that it does not know.
    let files = names_in(names);
    // It can be unsure which of two new folders the files of an old one belong to, and leaves them
    // where they were. No file has a conflict then, and nobody has anything to settle.
    Ok(match said.ok || files.is_empty() {
        true => Merged::Clean(files_id),
        false => Merged::Marked { files_id, files },
    })
}

/// Put `offered` and the `line` together. No ref moves: the caller moves the line to the commit
/// that comes back, with [`super::move_refs`]. The name and the dates of a merge are those of the
/// offered commit, so two computers that make the same merge make the same commit.
pub fn join(repository: &Path, line: &str, offered: &str) -> Result<Joined> {
    if let Some(why) = check_tree(repository, offered)? {
        return Ok(Joined::Refused { why });
    }
    let refused = |why: &str| Ok(Joined::Refused { why: why.to_string() });
    let subject = super::told(repository, &[&ONE[..], &["--format=%s", offered]].concat())?;
    if subject == MARKS {
        return refused("it has the marks of a conflict in its files");
    }
    if contains(repository, line, offered)? {
        return Ok(Joined::Commit(line.to_string()));
    }
    if contains(repository, offered, line)? {
        return Ok(Joined::Commit(offered.to_string()));
    }
    // Git reads their files as well, and what is there can be larger than what is in the two.
    let bases = ask(repository, &["merge-base", "--all", line, offered])?;
    let bases = String::from_utf8_lossy(&bases.stdout).into_owned();
    if bases.trim().is_empty() {
        return refused("it has no commit in common with the branch");
    }
    for base in bases.lines() {
        if let Some(why) = check_tree(repository, base)? {
            return Ok(Joined::Refused { why });
        }
    }
    let git = Quiet::at(repository, LIMIT)?;
    let files_id = match merged(&git, line, offered, line)? {
        Merged::Clean(files_id) => files_id,
        Merged::Marked { files, .. } => return Ok(Joined::Conflict { files }),
    };
    // Each alone can be fine and both together not.
    if let Some(why) = check_with(repository, &[], &files_id)? {
        return Ok(Joined::Refused { why });
    }
    let git = as_made_by(git, offered)?;
    let make = ["commit-tree", &files_id, "-p", line, "-p", offered, "-m", MERGED];
    let commit = git.text(&make)?;
    check_id(&commit)?;
    Ok(Joined::Commit(commit))
}

/// `git`, which writes the names and the dates of `commit` into the next one it makes.
fn as_made_by(git: Quiet, commit: &str) -> Result<Quiet> {
    let format = "--format=%an%x00%ae%x00%ad%x00%cn%x00%ce%x00%cd";
    let said = git.text(&[&ONE[..], &["--date=raw", format, commit]].concat())?;
    let said: Vec<&str> = said.split('\0').collect();
    let [author, email, at, committer, committer_email, committed] = said[..] else {
        bail!("git did not say who made the commit {}", &commit[..8]);
    };
    // Git takes no name without a letter, and no date of its own that it cannot read.
    let name = |name: &str| match name.chars().any(char::is_alphanumeric) {
        true => name.to_string(),
        false => "Somebody".to_string(),
    };
    let date = |date: &str| match date.split(' ').collect::<Vec<_>>()[..] {
        [seconds, zone] if seconds.parse::<u32>().is_ok() && zone.len() == 5 => format!("@{seconds} {zone}"),
        _ => "@0 +0000".to_string(),
    };
    Ok(git
        .with("GIT_AUTHOR_NAME", name(author))
        .with("GIT_AUTHOR_EMAIL", email)
        .with("GIT_AUTHOR_DATE", date(at))
        .with("GIT_COMMITTER_NAME", name(committer))
        .with("GIT_COMMITTER_EMAIL", committer_email)
        .with("GIT_COMMITTER_DATE", date(committed)))
}

/// The files of `id`, a commit or its files, at each of `paths`: the mode and the id, `None` where
/// there is none.
pub(super) fn entries_at(repository: &Path, id: &str, paths: &[String]) -> Result<Vec<Option<(String, String)>>> {
    let args = ["ls-tree", "-r", "-z", "--full-tree", id];
    let listed = git::output_from(repository, &args, &[], Stdio::null(), LIMIT)?.good(&args)?;
    let mut found: HashMap<&str, Option<(String, String)>> = paths.iter().map(|path| (&**path, None)).collect();
    for entry in listed.split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((front, path)) = entry.split_once('\t') else {
            continue;
        };
        if let Some(found) = found.get_mut(path) {
            let mut front = front.split(' ');
            *found = front
                .next()
                .zip(front.nth(1))
                .map(|(mode, id)| (mode.into(), id.into()));
        }
    }
    Ok(paths.iter().map(|path| found[&**path].clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_from_2_38_on_can_do_it() {
        for new in [
            "git version 2.38.0",
            "git version 2.50.1 (Apple Git-155)",
            "git version 3.0",
        ] {
            assert!(is_new_enough(new), "{new}");
        }
        for old in ["git version 2.37.9", "git version 1.99.0", "git version", ""] {
            assert!(!is_new_enough(old), "{old}");
        }
    }
}

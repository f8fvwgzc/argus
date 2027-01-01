//! The folders people and agents work in: worktrees of their own, each with a local branch that
//! only this computer has.

use super::{check_id, commit_of, contains, halfway, is_slug, names_in, told, LOOK, NAMES_TOLD};
use crate::actions::stopped_at;
use crate::checkout::{add_again, folder_name, some_of, tail, undo, worktrees_dir, CHECKOUT, NAMES};
use crate::commit::{inside, is_gone, looks_secret, would_stay, LeftOut};
use crate::place::Place;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::review::{entries, path_of};
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What the local branches of copies begin with.
pub(super) const FRONT: &str = "argus/";

/// Who works in a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Own,
    Agent,
}

/// A worktree of a branch, and the local branch in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub path: PathBuf,
    /// `argus/fix-login`, `argus/fix-login-agent`, or with `-2` and so on behind it.
    pub branch: String,
}

impl Copy {
    /// The ref of its branch.
    pub(super) fn name(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    /// The last commit of its branch, whatever is checked out at the moment.
    pub(super) fn head(&self, project: &ProjectInfo) -> Result<String> {
        let gone = || anyhow!("the branch {} of this copy is not there any more", self.branch);
        commit_of(&project.root, &self.name())?.ok_or_else(gone)
    }
}

/// Make a copy at the commit `at` for the branch `name`, a [`super::slug`]. The folder and the
/// local branch get a number behind them when the name is taken. `node_modules` folders of the
/// project's main folder are cloned into it when the lock file beside them is the same. Up to
/// some minutes for a large repository.
///
/// No hook runs, and no filter of the repository's own settings. What git-lfs keeps stays the
/// note that the repository has of it.
pub fn make_copy(project: &ProjectInfo, data_dir: &Path, name: &str, whose: Whose, at: &str) -> Result<Copy> {
    let end = match whose {
        Whose::Own => String::new(),
        Whose::Agent => "-agent".to_string(),
    };
    let (copy, place) = add_again(|| add_copy(project, data_dir, name, &end, at, false, &|_| Ok(())))?;
    // This takes seconds, and changes nothing that others could wait for.
    super::modules::clone_into(project, &place);
    Ok(copy)
}

/// The same for the agent of another member, `argus/fix-login-bat-agent` for the `member` `bat`, a
/// [`super::slug`] too. It gets `node_modules` only where commands may run in it
/// ([`super::modules::clone_later`]), and the filters of the account do not run for its files.
///
/// `keep` stores which one it will be before anything of it is there. When the program ends
/// before this returns, [`take_back_copy`] takes away what there is of it.
pub fn make_guest_copy(
    project: &ProjectInfo,
    data_dir: &Path,
    name: &str,
    member: &str,
    at: &str,
    keep: &dyn Fn(&Copy) -> Result<()>,
) -> Result<Copy> {
    if !is_slug(member) {
        bail!("`{}` is not the short name of a member", crate::bundle::shown(member));
    }
    let end = format!("-{member}-agent");
    Ok(add_again(|| add_copy(project, data_dir, name, &end, at, true, keep))?.0)
}

/// Take away what is left of a copy that was not made to its end. Nobody has worked in it yet.
/// `at` is where it was to begin. Whatever else is in a folder of that name stays.
pub fn take_back_copy(project: &ProjectInfo, copy: &Copy, at: &str) -> Result<()> {
    check_id(at)?;
    if !copy.branch.starts_with(FRONT) {
        bail!("{} is not a branch of a copy", copy.branch);
    }
    let _held = hold_for_a_step(&project.root)?;
    undo(&project.root, &copy.path.to_string_lossy(), &copy.branch, at);
    Ok(())
}

fn add_copy(
    project: &ProjectInfo,
    data_dir: &Path,
    name: &str,
    end: &str,
    at: &str,
    for_others: bool,
    keep: &dyn Fn(&Copy) -> Result<()>,
) -> Result<(Copy, Place)> {
    if !is_slug(name) {
        bail!("`{}` is not the name of a branch here", crate::bundle::shown(name));
    }
    check_id(at)?;
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    if commit_of(root, at)?.is_none() {
        bail!("{} does not have the commit {}", project.name, &at[..8]);
    }
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    // The real path, as git will list it.
    let parent = std::fs::create_dir_all(&parent)
        .and_then(|()| parent.canonicalize())
        .with_context(|| format!("cannot make the folder {}", parent.display()))?;
    // Where capitals make no difference for files, `argus/Fix` and `argus/fix` are one branch: to
    // make the one would move the other.
    let taken = told(root, &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])?.to_lowercase();
    let taken: HashSet<&str> = taken.lines().collect();
    let is_free = |branch: &str| {
        let below = format!("{branch}/");
        !taken.contains(branch) && !taken.iter().any(|one| one.starts_with(&below))
    };
    let name = format!("{name}{end}");
    let mut names = std::iter::once(name.clone()).chain((2..=NAMES).map(|n| format!("{name}-{n}")));
    let copy = loop {
        let next = names.next();
        let next = next.ok_or_else(|| anyhow!("no free name for a branch {FRONT}{name}, delete old ones"))?;
        let copy = Copy {
            path: parent.join(&next),
            branch: format!("{FRONT}{next}"),
        };
        if !is_free(&copy.branch) || copy.path.symlink_metadata().is_ok() {
            continue;
        }
        keep(&copy)?;
        // Whoever makes the folder has the name: two can ask for one at the same time.
        match std::fs::create_dir(&copy.path) {
            Ok(()) => break copy,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot make the folder {}", copy.path.display())),
        }
    };
    let made = (|| {
        let path = copy.path.to_str();
        let path = path.ok_or_else(|| anyhow!("the folder {} has no readable name", copy.path.display()))?;
        // No upstream: a plain `git push` there must not aim at the default branch.
        let add = [
            "worktree",
            "add",
            "--quiet",
            "--no-track",
            "-b",
            &copy.branch,
            "--",
            path,
            at,
        ];
        let git = match for_others {
            true => Quiet::for_others(root, CHECKOUT)?,
            false => Quiet::at(root, CHECKOUT)?,
        };
        let out = git.output(&add)?;
        if !out.ok {
            bail!("{}", tail(&String::from_utf8_lossy(&out.stderr)));
        }
        let place = Place::of(root, &copy.path)?;
        if for_others {
            place.note_for_others()?;
        }
        Ok(place)
    })();
    match made {
        Ok(place) => Ok((copy, place)),
        Err(why) => {
            undo(root, &copy.path.to_string_lossy(), &copy.branch, at);
            bail!("git could not make a copy of the branch: {why:#}")
        }
    }
}

/// What is in a copy now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// The last commit of the copy's own branch, whatever is checked out at the moment.
    pub head: String,
    /// How many files have changes that no commit has, new ones among them.
    pub dirty: u32,
    /// Their names, at most 100.
    pub paths: Vec<String>,
    /// What is checked out when it is not the copy's own branch: another branch, or the beginning
    /// of a commit id.
    pub other_branch: Option<String>,
}

/// Look into a copy. Nothing changes and nobody waits for it.
pub fn look(project: &ProjectInfo, copy: &Copy) -> Result<Seen> {
    Ok(look_with(project, copy, |_, _, _| Ok(Vec::new()))?.0)
}

/// The same in two parts: [`Seen`] counts and names the changes that a commit in this copy of
/// `whose` would take, and the list has the files that it would leave out, each with the reason.
/// Those stay on this computer whoever sends, so nobody has to do anything with them.
pub fn look_sorted(project: &ProjectInfo, copy: &Copy, whose: Whose) -> Result<(Seen, Vec<LeftOut>)> {
    look_with(project, copy, |git, dir, changes| {
        would_stay(git, dir, changes, whose == Whose::Agent)
    })
}

/// A look that asks `stays` which of the changes are not counted and not named.
fn look_with(
    project: &ProjectInfo,
    copy: &Copy,
    stays: impl FnOnce(&Quiet, &Path, &[Vec<u8>]) -> Result<Vec<LeftOut>>,
) -> Result<(Seen, Vec<LeftOut>)> {
    let place = Place::for_a_look(&project.root, &copy.path)?;
    let git = Quiet::for_a_look(&place, LOOK)?;
    let status = git.status(&["--no-renames", "--untracked-files=all"])?;
    // On its own branch git has just said where that is.
    let is_on = status.branch.as_ref() == Some(&copy.branch);
    let head = match status.oid.clone().filter(|_| is_on) {
        Some(head) => head,
        None => copy.head(project)?,
    };
    let mut stays = stays(&git, &place.folder, &status.entries)?;
    let out: HashSet<&str> = stays.iter().map(|left| left.path.as_str()).collect();
    let mut paths = status.changed;
    paths.retain(|path| !out.contains(path.trim_end_matches('/')));
    let dirty = paths.len() as u32;
    paths.truncate(NAMES_TOLD);
    stays.truncate(NAMES_TOLD);
    let on = status
        .branch
        .or_else(|| status.oid.map(|id| id.chars().take(8).collect()));
    let seen = Seen {
        head,
        dirty,
        paths,
        other_branch: Some(on.unwrap_or_default()).filter(|on| *on != copy.branch),
    };
    Ok((seen, stays))
}

/// What became of a copy that was to move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forward {
    /// It has that commit already.
    Same,
    Moved,
    /// It stays as it is, for the reason that the end of a sentence says.
    Stays {
        why: String,
    },
}

/// Move the copy forward to the commit `to`. It stays when it has commits that `to` does not have,
/// when another branch is checked out there, and when a file that is not committed would be lost,
/// ignored ones and deleted ones included. Whether somebody works there is the caller's to know.
pub fn forward(project: &ProjectInfo, copy: &Copy, to: &str) -> Result<Forward> {
    let _held = hold_for_a_step(&project.root)?;
    let place = Place::of(&project.root, &copy.path)?;
    let head = copy.head(project)?;
    if contains(&project.root, &head, to)? {
        return Ok(Forward::Same);
    }
    let stays = |why: String| Ok(Forward::Stays { why });
    if !contains(&project.root, to, &head)? {
        return stays("it has commits that are not in the branch yet".to_string());
    }
    let git = Quiet::in_place(&place, CHECKOUT)?;
    if let Some(why) = not_ready(&git, &place, copy)? {
        return stays(why);
    }
    Ok(match advance(project, &git, &place, copy, &head, to)? {
        Ok(()) => Forward::Moved,
        Err(why) => Forward::Stays { why },
    })
}

/// Why nothing can be done with the copy now: something else than its branch is checked out there, or
/// somebody has begun something with git in it.
pub(super) fn not_ready(git: &Quiet, place: &Place, copy: &Copy) -> Result<Option<String>> {
    let status = git.status(&["--no-renames", "--untracked-files=no"])?;
    if status.branch.as_deref() != Some(&copy.branch) {
        let on = status.branch.unwrap_or_else(|| "a commit without a branch".to_string());
        return Ok(Some(format!("something else is checked out there: {on}")));
    }
    Ok(stopped_at(&place.entry, status.unmerged))
}

/// Let git move the copy, on its own branch at `head`, forward to `to`, a commit that has `head`.
/// The inner error is the reason why it stays.
pub(super) fn advance(
    project: &ProjectInfo,
    git: &Quiet,
    place: &Place,
    copy: &Copy,
    head: &str,
    to: &str,
) -> Result<Result<(), String>> {
    if let Err(error) = halfway::take_back(git, place, head) {
        return Ok(Err(format!("{error:#}")));
    }
    // Git has no word for this: it writes the file again.
    let changes = entries(&place.folder, git.filters(), &git.variables(), git.limit())?;
    let gone = changes
        .split(|b| *b == 0)
        .filter(|entry| !path_of(entry).is_empty() && is_gone(entry));
    let gone: Vec<&[u8]> = gone.map(path_of).collect();
    let list = ["diff-tree", "-r", "--no-renames", "--name-only", "-z", head, to];
    if !gone.is_empty() {
        let changed = git.run(&list)?;
        let changed: HashSet<&[u8]> = changed.split(|b| *b == 0).collect();
        let both = gone.into_iter().filter(|path| changed.contains(path));
        let both: Vec<_> = both.map(String::from_utf8_lossy).collect();
        if !both.is_empty() {
            return Ok(Err(format!(
                "the branch changes files that are deleted here and not committed: {}",
                some_of(&both)
            )));
        }
    }
    let merge = [
        "merge",
        "--ff-only",
        "--no-squash",
        // Else git writes over a file that it ignores, and says nothing.
        "--no-overwrite-ignore",
        "--no-edit",
        "--quiet",
        to,
    ];
    if let Err(error) = halfway::begins(place, head, to) {
        return Ok(Err(format!("{error:#}")));
    }
    let out = git.output(&merge)?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.ok {
        let lost = would_be_lost(&said);
        // Git looks at all files before it writes the first one, and writes none when somebody
        // has changed one of them.
        let mine: HashSet<&[u8]> = changes.split(|b| *b == 0).map(path_of).collect();
        let is_mine = |path: &[u8]| !path.is_empty() && mine.contains(path);
        match lost.is_some() || git.run(&list)?.split(|b| *b == 0).any(is_mine) {
            true => halfway::is_over(place),
            // Should that not go now either, the next step here begins with it.
            false => drop(halfway::take_back(git, place, head)),
        }
        return Ok(Err(lost.unwrap_or_else(|| tail(&said))));
    }
    halfway::is_over(place);
    if copy.head(project)? != to {
        bail!(
            "git said that it moved the copy, and its branch is not there: {}",
            tail(&said)
        );
    }
    Ok(Ok(()))
}

/// The reason in git's words about a merge that it refused for files that would be lost.
fn would_be_lost(said: &str) -> Option<String> {
    let (mut changed, mut unknown) = (Vec::new(), Vec::new());
    let mut list = None;
    for line in said.lines() {
        match line.strip_prefix('\t') {
            Some(name) if !name.is_empty() => {
                if let Some(is_unknown) = list {
                    if is_unknown { &mut unknown } else { &mut changed }.push(name);
                }
            }
            _ if line.contains("untracked") => list = Some(true),
            _ if line.contains("would be overwritten") => list = Some(false),
            _ => list = None,
        }
    }
    let reason = |what: &str, files: Vec<&str>| (!files.is_empty()).then(|| format!("{what}: {}", some_of(&files)));
    let reasons = [
        reason(
            "the branch changes files that have changes here which are not committed",
            changed,
        ),
        reason(
            "the branch brings files where others lie here that git does not have",
            unknown,
        ),
    ];
    let reasons: Vec<String> = reasons.into_iter().flatten().collect();
    (!reasons.is_empty()).then(|| reasons.join("; "))
}

/// The copy was made for the agent of another member and nobody works in it any more, but it could
/// not be removed. From now on it is in the list of the worktrees of its project.
pub fn leave_copy(root: &Path, copy: &Copy) -> Result<()> {
    Place::known(root, &copy.path)?.note_left()
}

/// Remove the folder and its local branch. Refused when it has changes that are not committed, or
/// commits that are neither in `line` nor in any other ref, or a file with passwords that git
/// ignores and that the project's main folder does not have like it. A folder that is gone already
/// is no error.
pub fn remove_copy(project: &ProjectInfo, copy: &Copy, line: Option<&str>) -> Result<()> {
    let root = &project.root;
    if !copy.branch.starts_with(FRONT) {
        bail!("{} is not a branch of a copy", copy.branch);
    }
    let _held = hold_for_a_step(root)?;
    let there = copy.path.symlink_metadata().is_ok();
    // Its last commits: of its branch, and of what is checked out in it when that is something else.
    let mut last: Vec<String> = commit_of(root, &copy.name())?.into_iter().collect();
    let branch = last.first().cloned();
    if there {
        let place = Place::known(root, &copy.path)?;
        if place.is_main() {
            bail!("{} is the main folder of {}", copy.path.display(), project.name);
        }
        let git = Quiet::in_place(&place, CHECKOUT)?;
        last.push(git.text(&["rev-parse", "--verify", "HEAD^{commit}"])?);
        if let Some(why) = has_more(project, &git, &place)? {
            bail!("{why}");
        }
        // Git asks this file whether the folder is the right one.
        if !place.points_back() {
            let file = place.folder.join(".git");
            if file.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                bail!(
                    "there is a repository of its own in this folder: move it to another place, then remove the copy"
                );
            }
            let _ = std::fs::remove_file(&file);
            std::fs::write(&file, format!("gitdir: {}\n", place.entry.display()))?;
        }
    }
    let mut only_here = vec!["rev-list", "--max-count=1"];
    only_here.extend(last.iter().map(String::as_str));
    let but = format!("--exclude={}", copy.name());
    only_here.push("--not");
    if let Some(line) = line {
        check_id(line)?;
        only_here.push(line);
    }
    only_here.extend([but.as_str(), "--glob=refs/*", "--"]);
    if !last.is_empty() && !told(root, &only_here)?.is_empty() {
        bail!("the copy has commits that nobody else has: send them first");
    }
    let path = copy.path.to_string_lossy();
    if there || Place::known_gone(root, &copy.path) {
        // Forced, as git would look at the state again, and in submodules by the settings that lie
        // there. That was done above.
        let remove = ["worktree", "remove", "--force", "--", &path];
        let out = Quiet::at(root, CHECKOUT)?.output(&remove)?;
        if !out.ok {
            bail!(
                "git could not remove the copy: {}",
                tail(&String::from_utf8_lossy(&out.stderr))
            );
        }
    }
    if let Some(branch) = branch {
        told(root, &["update-ref", "-d", &copy.name(), &branch])?;
    }
    Ok(())
}

/// Why the folder of a copy cannot go: what in it would be lost.
fn has_more(project: &ProjectInfo, git: &Quiet, place: &Place) -> Result<Option<String>> {
    let status = git.status(&["--no-renames", "--untracked-files=all"])?;
    if !status.changed.is_empty() {
        return Ok(Some(format!(
            "the copy has changes that are not committed: {}",
            some_of(&status.changed)
        )));
    }
    // Git can be told not to look at a file, and then says nothing of what was changed in it. A
    // sparse checkout tells it so of the files that are not there.
    let tagged = names_in(&git.run(&["ls-files", "-z", "-v"])?);
    let unseen = tagged.iter().filter_map(|entry| entry.split_once(' '));
    let unseen = unseen.filter(|(tag, _)| *tag == "S" || tag.starts_with(|tag: char| tag.is_ascii_lowercase()));
    let is_there = |path: &&str| place.folder.join(path).symlink_metadata().is_ok();
    let unseen: Vec<&str> = unseen.map(|(_, path)| path).filter(is_there).collect();
    if !unseen.is_empty() {
        return Ok(Some(format!(
            "git was told not to look at files of the copy, so nobody knows whether they are changed: {}",
            some_of(&unseen)
        )));
    }
    // What a submodule has of its own lies in the folder, or beside its index.
    let listed = names_in(&git.run(&["ls-files", "-z", "--stage"])?);
    let modules = listed
        .iter()
        .filter_map(|entry| entry.strip_prefix("160000 ")?.split_once('\t'));
    let used = |path: &str| place.folder.join(path).join(".git").symlink_metadata().is_ok();
    if let Some((_, path)) = modules.into_iter().find(|(_, path)| used(path)) {
        return Ok(Some(format!("the copy has a repository of its own in it: {path}")));
    }
    let ignored = git.run(&[
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
    ])?;
    let same = |path: &str| {
        let read = |root: &Path| std::fs::read(inside(root, path)?).ok();
        read(&place.folder).is_some_and(|here| read(&project.root) == Some(here))
    };
    let ignored = names_in(&ignored).into_iter();
    let kept: Vec<String> = ignored
        .filter(|path| !path.ends_with('/') && looks_secret(path) && !same(path))
        .collect();
    Ok((!kept.is_empty()).then(|| {
        format!(
            "the copy has files with passwords or settings that are nowhere else: {}. Move them to another place first",
            some_of(&kept)
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_git_says_of_files_that_would_be_lost_is_told() {
        let said = "error: Your local changes to the following files would be overwritten by merge:\n\ta.txt\n\t\
                    b.txt\nPlease commit your changes or stash them before you merge.\nerror: The following \
                    untracked working tree files would be overwritten by merge:\n\t.env\nPlease move or remove \
                    them before you merge.\nAborting\n";
        assert_eq!(
            would_be_lost(said).unwrap(),
            "the branch changes files that have changes here which are not committed: a.txt, b.txt; the branch brings \
             files where others lie here that git does not have: .env"
        );
        let said = "error: Updating the following directories would lose untracked files in them:\n\tsrc\n\n";
        assert!(would_be_lost(said).unwrap().ends_with("that git does not have: src"));
        assert_eq!(would_be_lost("fatal: Not possible to fast-forward, aborting.\n"), None);
    }
}

//! Give up what nobody sent in a copy.

use super::copies::{not_ready, FRONT};
use super::joined::entries_at;
use super::{check_id, names_in, Copy};
use crate::actions::LIMIT;
use crate::checkout::some_of;
use crate::commit::{stage_wanted, with_name, Author, Before};
use crate::place::Place;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::ProjectInfo;
use anyhow::{bail, Result};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;

/// Below it is what was given up last in each copy: only this computer has it, and nobody is
/// offered it.
const UNDONE: &str = "refs/argus/undone/";

/// Bring the files of the copy back to the last commit of its branch. New files go too, those
/// that git ignores stay, and so do those that look like they hold a secret: their names come
/// back.
///
/// What goes is kept in one commit, at `refs/argus/undone/<name of the copy>`, until the next
/// time something is given up there. `commits_go`: the caller takes commits of the copy back after
/// this, so its last one is kept also when no file goes.
pub fn undo(project: &ProjectInfo, copy: &Copy, commits_go: bool) -> Result<Vec<String>> {
    let Some(name) = copy.branch.strip_prefix(FRONT) else {
        bail!("{} is not a branch of a copy", copy.branch);
    };
    let root = &project.root;
    let _held = hold_for_a_step(root)?;
    let place = Place::of(root, &copy.path)?;
    let git = Quiet::in_place(&place, LIMIT)?;
    git.refuse_programs()?;
    if let Some(why) = not_ready(&git, &place, copy)? {
        bail!("{why}");
    }
    let head = copy.head(project)?;
    let before = Before::of(&git)?;
    let staged = stage_wanted(&git, &place.folder, &head, usize::MAX, false)?;
    let files_id = git.text(&["write-tree"])?;
    // Everything that goes is in the index now, so git takes the new files away as well. Only those
    // files, by their names: a `reset --hard` would write over the ones that stay when git has them.
    let differ = |what: &[&str]| {
        let args = [
            &["diff-index", "--cached", "--no-renames", "--name-only", "-z"],
            what,
            &[&head],
        ]
        .concat();
        git.run(&args)
    };
    // The new ones go first: one can be where a folder comes back, or lie in a folder that has the
    // place of a file, and git would stop there half way.
    let (new, others) = (differ(&["--diff-filter=A"])?, differ(&["--diff-filter=a"])?);
    let lost = in_the_way(root, &place.folder, &head, &names_in(&others), &names_in(&new))?;
    if !lost.is_empty() {
        bail!(
            "files that git does not have lie where others come back, move them to another place first: {}",
            some_of(&lost)
        );
    }
    // Nothing goes, and what was given up before is not to go for that.
    if commits_go || !new.is_empty() || !others.is_empty() {
        let by = Author {
            name: "Argus".to_string(),
            email: "argus@argus.invalid".to_string(),
            agent: false,
            always: false,
        };
        let make = ["commit-tree", &files_id, "-p", &head, "-m", "Given up in a copy"];
        let kept = with_name(&git, &by).text(&make)?;
        check_id(&kept)?;
        git.run(&["update-ref", &format!("{UNDONE}{name}"), &kept])?;
    }
    for goes in [new, others].iter().filter(|goes| !goes.is_empty()) {
        let restore = [
            "restore",
            "--source",
            &head,
            "--staged",
            "--worktree",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        git.clone().with("GIT_LITERAL_PATHSPECS", "1").fed(&restore, goes)?;
    }
    before.keep();
    Ok(staged.left_out.into_iter().map(|(row, _)| row.path).collect())
}

/// What is not in `goes` and that git would take away to bring the files `back` of the commit
/// `head`: a file in the place of a folder, and all that lies in a folder in the place of a file.
pub(super) fn in_the_way(
    root: &Path,
    folder: &Path,
    head: &str,
    back: &[String],
    goes: &[String],
) -> Result<Vec<String>> {
    let is_folder = |path: &str| folder.join(path).symlink_metadata().ok().map(|meta| meta.is_dir());
    let mut found: BTreeSet<String> = BTreeSet::new();
    for path in back {
        let above = path.match_indices('/').map(|(end, _)| &path[..end]);
        found.extend(
            above
                .filter(|above| is_folder(above) == Some(false))
                .map(str::to_string),
        );
    }
    let mut folders: Vec<String> = back
        .iter()
        .filter(|path| is_folder(path) == Some(true))
        .cloned()
        .collect();
    if !folders.is_empty() {
        // The folder of a submodule is one, and git leaves it alone.
        let mut entries = entries_at(root, head, &folders)?.into_iter();
        folders.retain(|_| entries.next().flatten().is_some_and(|(mode, _)| mode != "160000"));
    }
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(folder.join(&dir))? {
            let entry = entry?;
            let path = format!("{dir}/{}", entry.file_name().to_string_lossy());
            match entry.file_type()?.is_dir() {
                true => folders.push(path),
                false => drop(found.insert(path)),
            }
        }
    }
    let goes: HashSet<&str> = goes.iter().map(String::as_str).collect();
    Ok(found.into_iter().filter(|path| !goes.contains(path.as_str())).collect())
}

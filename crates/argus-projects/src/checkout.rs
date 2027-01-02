//! The worktree and branch of an issue or a chat, and what changed there. Making
//! the two adds a branch and a checkout outside the repository's folder, and never
//! touches an existing one.

use crate::git;
use crate::git::{parse_worktrees, path_with_lfs};
use crate::place::{left_behind, Place};
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::{output, Output};
use argus_core::programs::clean_env;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// For calls that only look.
const LOOK: Duration = Duration::from_secs(10);
/// For a checkout: a large repository with hooks or LFS files takes minutes.
pub(crate) const CHECKOUT: Duration = Duration::from_secs(300);
/// Longest slug, in characters.
const SLUG_MAX: usize = 40;
/// How many names are tried before giving up.
pub(crate) const NAMES: usize = 100;
/// How many files a reason names.
const NAMED: usize = 5;
/// Settings with which git starts no hook.
const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

fn git(dir: &Path, args: &[&str], limit: Duration) -> Result<Output> {
    let mut command = Command::new("git");
    command
        // No program of the repository's settings watches its files for us.
        .args(["-c", "core.fsmonitor=false", "-C"])
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    clean_env(&mut command);
    command.env("PATH", path_with_lfs());
    Ok(output(command, limit)?)
}

/// The trimmed output of a look, `None` when git says no.
fn look(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git(dir, args, LOOK).ok().filter(|o| o.ok)?;
    Some(out.stdout.trim().to_string())
}

/// The commit `name` points to.
fn commit(root: &Path, name: &str) -> Option<String> {
    look(
        root,
        &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")],
    )
    .filter(|sha| !sha.is_empty())
}

/// The common git dir and the top folder of the checkout `dir` is in.
fn checkout(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let common = look(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let top = look(dir, &["rev-parse", "--show-toplevel"])?;
    Some((
        PathBuf::from(common).canonicalize().ok()?,
        PathBuf::from(top).canonicalize().ok()?,
    ))
}

/// Where the repository that `dir` is a checkout of keeps its commits and branches.
pub fn repository(dir: &Path) -> Option<PathBuf> {
    checkout(dir).map(|(common, _)| common)
}

/// The top folder of the checkout that `dir` is in.
pub fn top(dir: &Path) -> Option<PathBuf> {
    checkout(dir).map(|(_, top)| top)
}

/// `path` without links, also when the end of it is not there.
fn real(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut there = path;
    loop {
        if let Ok(real) = there.canonicalize() {
            return missing.iter().rev().fold(real, |path, name| path.join(name));
        }
        let (Some(name), Some(parent)) = (there.file_name(), there.parent()) else {
            return path.to_path_buf();
        };
        missing.push(name);
        there = parent;
    }
}

/// Whether the hooks of the repository at `root` lie among its files: `core.hooksPath`
/// names a folder of a checkout (`.husky`), or a hook is a link to a file of one. They are
/// what a branch brings, and that can be written by a teammate or an agent. The hooks in the
/// repository's git folder are not, and neither is a folder of the account's. Yes as well when
/// git cannot say it.
fn hooks_in_tree(root: &Path) -> bool {
    let absolute = |what: &[&str]| look(root, &[&["rev-parse", "--path-format=absolute"], what].concat());
    let common = absolute(&["--git-common-dir"]).map(|dir| real(Path::new(&dir)));
    let hooks = absolute(&["--git-path", "hooks"]).map(PathBuf::from);
    let trees = crate::git::run(root, &["worktree", "list", "--porcelain", "-z"]);
    let (Some(common), Some(hooks), Ok(trees)) = (common, hooks, trees) else {
        return true;
    };
    let trees: Vec<PathBuf> = parse_worktrees(&trees)
        .iter()
        .map(|tree| real(Path::new(&tree.path)))
        .collect();
    let in_tree = |path: &Path| {
        let path = real(path);
        !path.starts_with(&common) && trees.iter().any(|tree| path.starts_with(tree))
    };
    let mut each = std::fs::read_dir(&hooks).into_iter().flatten().flatten();
    in_tree(&hooks) || each.any(|hook| in_tree(&hook.path()))
}

/// Whether `branch` of the repository at `root` is the local one of a teammate's work, which
/// [`add_worktree_from_ref`] made: `team/<member>/<branch>`.
fn is_teammates(root: &Path, branch: &str) -> bool {
    let fetched = format!("refs/argus/{branch}");
    branch.starts_with("team/") && look(root, &["show-ref", "--verify", "--quiet", &fetched]).is_some()
}

/// The files that differ from the last commit in the worktree `dir`, new ones
/// among them; none when git cannot say. The run can have named a program in the
/// settings there, which no sandbox holds here, and none of them is started.
pub fn changed_files(dir: &Path) -> Vec<String> {
    // A renamed file is listed under its new name and its old one.
    let options = ["--no-renames", "--untracked-files=all"];
    let status = crate::git::status_with(dir, &options, LOOK);
    status.map(|s| s.changed).unwrap_or_default()
}

/// The same without the files git does not track yet: only files of the last commit
/// or of the index that differ. Whoever makes a new file chooses its name, so a list
/// that leaves this computer is made from these.
pub fn changed_tracked_files(dir: &Path) -> Vec<String> {
    let options = ["--no-renames", "--untracked-files=no"];
    let status = crate::git::status_with(dir, &options, LOOK);
    status.map(|s| s.changed).unwrap_or_default()
}

/// Where Argus puts the worktrees of all projects.
pub(crate) fn worktrees_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("worktrees")
}

/// `path` as the project knows it: one of its worktrees, or one Argus made for
/// it that the project list does not show yet.
pub fn worktree_of(project: &ProjectInfo, data_dir: &Path, path: &str) -> Result<PathBuf> {
    let asked = Path::new(path);
    let real = asked
        .canonicalize()
        .ok()
        .filter(|p| asked.is_absolute() && p.is_dir())
        .ok_or_else(|| anyhow!("there is no folder {path}, choose another worktree or clear it"))?;
    let known = |w: &&PathBuf| w.canonicalize().is_ok_and(|w| w == real);
    if let Some(found) = project.worktrees.iter().find(known) {
        if checkout(&real).is_none() && !reconnect(&project.root, &[&real]) {
            bail!("git does not open {path} any more, take a new worktree for this issue");
        }
        return Ok(found.clone());
    }
    let ours = worktrees_dir(data_dir)
        .canonicalize()
        .is_ok_and(|base| real.starts_with(base));
    if ours {
        if let (Some((repo, _)), Some((common, top))) = (checkout(&project.root), checkout(&real)) {
            if repo == common && top == real {
                return Ok(real);
            }
        }
    }
    bail!("{path} is not a worktree of {}", project.name)
}

/// Connect the folders `worktrees` with the repository at `root` again, whose folder got another
/// name or place: each has a note of where the repository was. Git leaves one alone that
/// belongs to another repository. Whether all of them are worktrees that git opens now.
pub fn reconnect(root: &Path, worktrees: &[&Path]) -> bool {
    let paths: Vec<String> = worktrees.iter().map(|w| w.to_string_lossy().into_owned()).collect();
    let args = ["worktree", "repair"]
        .into_iter()
        .chain(paths.iter().map(String::as_str));
    _ = git::run(root, &args.collect::<Vec<_>>());
    let repo = checkout(root).map(|(common, _)| common);
    let of_it = |w: &&Path| checkout(w).is_some_and(|(common, _)| Some(common) == repo);
    worktrees.iter().all(of_it)
}

/// Where `folder` belongs, when it is a worktree of `project` that Argus made: one below the
/// folder it keeps them in, of which the repository has a note. Not a checkout of the user's, and
/// not a repository that lies in such a worktree.
pub(crate) fn made_here(project: &ProjectInfo, folder: &Path, data_dir: &Path) -> Result<Place> {
    let no = || anyhow!("{} is not a worktree that Argus made", folder.display());
    let base = worktrees_dir(data_dir).canonicalize().map_err(|_| no())?;
    let here = folder.canonicalize().map_err(|_| no())?;
    if here == base || !here.starts_with(&base) {
        return Err(no());
    }
    let known = Place::known(&project.root, folder);
    let place = known.map_err(|_| left_behind(folder).map_or_else(no, anyhow::Error::msg))?;
    if place.is_main() {
        return Err(no());
    }
    place.checked()
}

/// The ASCII words of `title`, lower-case and joined with `-`; whole words
/// where they fit. Empty for a title without any.
pub fn slug(title: &str) -> String {
    let mut slug = String::new();
    let words = title.split(|c: char| !c.is_ascii_alphanumeric());
    for word in words.filter(|w| !w.is_empty()) {
        let word = word.to_ascii_lowercase();
        if slug.is_empty() {
            slug = word.chars().take(SLUG_MAX).collect();
        } else if slug.len() + 1 + word.len() <= SLUG_MAX {
            slug = format!("{slug}-{word}");
        } else {
            break;
        }
    }
    slug
}

/// A project's name as one folder name.
pub(crate) fn folder_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    match safe.trim_start_matches('.') {
        "" => "project".to_string(),
        safe => safe.to_string(),
    }
}

/// The commit a new branch starts from: the `branch` it was given when it has
/// one, else the default branch. Of the local default branch and its remote
/// one, the remote wins only when it has all local commits: a checkout that was
/// not pulled for a while is common, and unpushed commits must not be lost.
fn start_point(project: &ProjectInfo, branch: &str) -> Result<String> {
    let root = &project.root;
    if !branch.is_empty() {
        return commit(root, &format!("refs/heads/{branch}"))
            .or_else(|| commit(root, &format!("refs/remotes/{branch}")))
            .ok_or_else(|| anyhow!("{} has no branch {branch}, choose another or clear it", project.name));
    }
    let default = project.default_branch.as_ref().and_then(|(name, compare)| {
        let local = commit(root, &format!("refs/heads/{name}"));
        let remote = commit(root, compare);
        match (local, remote) {
            (Some(l), Some(r)) => {
                let behind = look(root, &["merge-base", "--is-ancestor", &l, &r]).is_some();
                Some(if behind { r } else { l })
            }
            (local, remote) => local.or(remote),
        }
    });
    default
        .or_else(|| commit(root, "HEAD"))
        .ok_or_else(|| anyhow!("{} has no commit yet, make a first one to work on it", project.name))
}

/// A new worktree.
#[derive(Debug, PartialEq, Eq)]
pub struct Made {
    pub path: PathBuf,
    pub branch: String,
}

/// How long to wait before a worktree is made once more, in milliseconds.
const AGAIN: [u64; 5] = [50, 100, 150, 200, 250];

/// Make a worktree with `add`, once more when git met another one that was being made at this
/// moment: it reads the file `commondir` of all of them, and gives up at one that is still empty.
/// A lock would let everybody wait for a long checkout. `add` leaves nothing behind when it fails.
pub(crate) fn add_again<T>(add: impl Fn() -> Result<T>) -> Result<T> {
    for wait in AGAIN {
        match add() {
            Err(why) if format!("{why:#}").contains("/commondir: ") => {
                std::thread::sleep(Duration::from_millis(wait));
            }
            done => return done,
        }
    }
    add()
}

/// Check out a new branch `argus/<front>-<slug>` at
/// `<data dir>/worktrees/<repo>/<front>-<slug>`: `front` is the number of an
/// issue or `chat`, the slug comes from `title`. A name that is taken, as a
/// branch or a folder, gets a number behind it.
///
/// The hooks and the filters of the user's account run, and the hooks in the
/// repository's git folder: a project can need them for a checkout. What a branch can
/// bring does not: no hook that lies among the files ([`hooks_in_tree`]), and no filter
/// that only the repository's settings name, as the branch says which files go through
/// it. A branch of a teammate's work is checked out without any hook, as when it was
/// opened ([`add_worktree_from_ref`]).
pub fn add_worktree(project: &ProjectInfo, data_dir: &Path, front: &str, title: &str, branch: &str) -> Result<Made> {
    add_again(|| add_new(project, data_dir, front, title, branch))
}

/// The names a worktree and its branch can get, the wished one first.
fn names_for(front: &str, title: &str) -> impl Iterator<Item = String> {
    let name = match slug(title) {
        s if s.is_empty() => front.to_string(),
        s => format!("{front}-{s}"),
    };
    std::iter::once(name.clone()).chain((2..=NAMES).map(move |n| format!("{name}-{n}")))
}

fn is_branch(root: &Path, branch: &str) -> bool {
    let named = format!("refs/heads/{branch}");
    look(root, &["show-ref", "--verify", "--quiet", &named]).is_some()
}

/// The branch that [`add_worktree`] would make now, and the name of the one it would start
/// from ("" when no branch is checked out). Nothing is made, so both can be others by then.
pub fn next_worktree(
    project: &ProjectInfo,
    data_dir: &Path,
    front: &str,
    title: &str,
    branch: &str,
) -> Result<(String, String)> {
    let root = &project.root;
    start_point(project, branch)?;
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    let is_free = |next: &String| !is_branch(root, &format!("argus/{next}")) && !parent.join(next).exists();
    let next = names_for(front, title).find(is_free);
    let next = next.ok_or_else(|| anyhow!("no free name for a branch for \"{title}\", delete old ones"))?;
    let here = || crate::git::text(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let from = match (&project.default_branch, branch) {
        (Some((name, _)), "") => name.clone(),
        (None, "") => here().unwrap_or_default().trim().to_string(),
        (_, branch) => branch.to_string(),
    };
    Ok((format!("argus/{next}"), from))
}

fn add_new(project: &ProjectInfo, data_dir: &Path, front: &str, title: &str, branch: &str) -> Result<Made> {
    let root = &project.root;
    let from = branch;
    let start = start_point(project, from)?;
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    // The real path, as git will list it.
    let parent = std::fs::create_dir_all(&parent)
        .and_then(|()| parent.canonicalize())
        .with_context(|| format!("cannot make the folder {}", parent.display()))?;
    let mut names = names_for(front, title);
    let (path, branch) = loop {
        let (path, branch) = match names.next() {
            Some(next) => (parent.join(&next), format!("argus/{next}")),
            None => bail!("no free name for a branch for \"{title}\", delete old ones"),
        };
        if is_branch(root, &branch) {
            continue;
        }
        // Whoever makes the folder has the name: two can ask for one at the same time.
        match std::fs::create_dir(&path) {
            Ok(()) => break (path, branch),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot make the folder {}", path.display())),
        }
    };
    let path_text = path
        .to_str()
        .ok_or_else(|| anyhow!("the folder {} has no readable name", path.display()))?;
    let made = (|| {
        let filters = crate::git::filters(root)?;
        let mut args = filters.settings();
        if is_teammates(root, from) || hooks_in_tree(root) {
            args.extend(NO_HOOKS);
        }
        // No upstream: a plain `git push` there must not aim at the default branch.
        args.extend(["worktree", "add", "--quiet", "--no-track", "-b"]);
        args.extend([branch.as_str(), path_text, start.as_str()]);
        git(root, &args, CHECKOUT)
    })();
    let failure = match made {
        Ok(out) if out.ok => return Ok(Made { path, branch }),
        Ok(out) => tail(&out.stderr),
        Err(e) => format!("{e:#}"),
    };
    undo(root, path_text, &branch, &start);
    bail!("git could not make a worktree: {failure}")
}

/// Open `team_ref`, a teammate's branch that was fetched into
/// `refs/argus/team/<member>/<branch>` ([`crate::bundle::bundle_fetch`]), as a
/// worktree at `<data dir>/worktrees/<repo>/team-<member>-<branch>` on the new
/// local branch `branch`, which is `team/<member>/<branch>`. Returns the folder.
///
/// [`add_worktree`] cannot do it: it starts from a branch under `refs/heads/`
/// or `refs/remotes/` only, and names the new branch `argus/…` itself.
///
/// The files there are a teammate's code. No hook runs when they are checked
/// out: a hook that starts a script of the checkout, to install what the
/// project needs, would start the teammate's. No filter of the repository's own
/// settings runs either: the teammate's `.gitattributes` would say over which files.
/// Whoever runs its tests runs that code.
///
/// Refused when the local branch or the folder is there already; nothing is
/// given another name, as the caller told its user this one.
pub fn add_worktree_from_ref(project: &ProjectInfo, team_ref: &str, branch: &str, data_dir: &Path) -> Result<PathBuf> {
    add_again(|| add_from_ref(project, team_ref, branch, data_dir))
}

fn add_from_ref(project: &ProjectInfo, team_ref: &str, branch: &str, data_dir: &Path) -> Result<PathBuf> {
    crate::bundle::check_team_ref(team_ref)?;
    crate::bundle::check_branch(branch)?;
    let named = branch.strip_prefix("team/").and_then(|rest| rest.split_once('/'));
    if named.is_none() {
        bail!("the branch of a teammate's work is named team/<member>/<branch>, not {branch}");
    }
    let root = &project.root;
    let Some(start) = commit(root, team_ref) else {
        bail!("{} has no {team_ref}: fetch the branch first", project.name);
    };
    let taken = format!("refs/heads/{branch}");
    if look(root, &["show-ref", "--verify", "--quiet", &taken]).is_some() {
        bail!("the branch {branch} is there already: open its worktree, or delete the branch to open it anew");
    }
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    // The real path, as git will list it.
    let parent = std::fs::create_dir_all(&parent)
        .and_then(|()| parent.canonicalize())
        .with_context(|| format!("cannot make the folder {}", parent.display()))?;
    let path = parent.join(folder_name(branch));
    match std::fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => bail!(
            "the folder {} is there already: open it, or remove that worktree to open the branch anew",
            path.display()
        ),
        Err(e) => return Err(e).with_context(|| format!("cannot make the folder {}", path.display())),
    }
    let path_text = path
        .to_str()
        .ok_or_else(|| anyhow!("the folder {} has no readable name", path.display()))?;
    let args = [
        "-c",
        "submodule.recurse=false",
        "worktree",
        "add",
        "--quiet",
        "--no-track",
        "-b",
        branch,
        "--",
        path_text,
        &start,
    ];
    let made = check_out(root, &args);
    let failure = match made {
        Ok(out) if out.ok => return Ok(path),
        Ok(out) => tail(&String::from_utf8_lossy(&out.stderr)),
        Err(e) => format!("{e:#}"),
    };
    undo(root, path_text, branch, &start);
    bail!("git could not make a worktree: {failure}")
}

/// Run a git that writes a teammate's files into a folder. It is the git of the looks, which
/// starts no hook, with no filter of the repository's own settings. With git-lfs where the
/// user has it, as a checkout of files it keeps fails without.
fn check_out(dir: &Path, args: &[&str]) -> Result<crate::git::Output> {
    let filters = crate::git::filters(dir)?;
    let args = [&filters.settings(), args].concat();
    let lfs = path_with_lfs();
    let env: [(&str, &OsStr); 1] = [("PATH", &lfs)];
    crate::git::output_from(dir, &args, &env, Stdio::null(), CHECKOUT)
}

/// The files that git did not write over, from what it said about a merge or a checkout
/// that it refused for them.
pub(crate) fn in_the_way(said: &str) -> Vec<&str> {
    let untracked =
        said.contains("untracked working tree files would be") || said.contains("would lose untracked files");
    let named = said.lines().filter_map(|line| line.strip_prefix('\t'));
    named.filter(|name| untracked && !name.is_empty()).collect()
}

/// The first of `files`, and how many more there are.
pub(crate) fn some_of<T: AsRef<str>>(files: &[T]) -> String {
    let named: Vec<&str> = files.iter().take(NAMED).map(AsRef::as_ref).collect();
    match files.len() - named.len() {
        0 => named.join(", "),
        more => format!("{} and {more} more", named.join(", ")),
    }
}

/// Move the worktree at `path`, which [`add_worktree_from_ref`] made for the local
/// branch `branch`, forward to where `team_ref` points after the teammate's branch was
/// fetched again. Nothing happens when it is there already.
///
/// It moves only when nothing can be lost: the worktree is one Argus made for this
/// project, it is on `branch`, nobody works in it, no file git tracks is changed there, the
/// fetched commit builds on the one it has (`git merge --ff-only`), and it brings no file
/// where one lies that git does not track, ignored ones included: an `.env` of the user's
/// is one. Else it stays as it is, and the error names the older commit it is at and says
/// why. No hook and no filter of the repository's settings runs, as when the worktree was
/// made: the files are a teammate's.
///
/// `works_in` says who works in a folder right now, `an agent works there`; it is asked only
/// when the worktree would move.
pub fn forward_worktree_to_ref(
    project: &ProjectInfo,
    team_ref: &str,
    branch: &str,
    path: &Path,
    data_dir: &Path,
    works_in: &dyn Fn(&Path) -> Option<String>,
) -> Result<()> {
    crate::bundle::check_team_ref(team_ref)?;
    crate::bundle::check_branch(branch)?;
    let Some(target) = commit(&project.root, team_ref) else {
        bail!("{} has no {team_ref}: fetch the branch first", project.name);
    };
    let path_text = path.to_string_lossy();
    let path = worktree_of(project, data_dir, &path_text)?;
    let Some(head) = commit(&path, "HEAD") else {
        bail!("the worktree {path_text} has no commit git can read");
    };
    if head == target {
        return Ok(());
    }
    let short = |id: &str| id.chars().take(8).collect::<String>();
    let (older, newer) = (short(&head), short(&target));
    let still = format!("The worktree {path_text} is still at the older commit {older}, not at the fetched {newer}");
    let ours = worktrees_dir(data_dir)
        .canonicalize()
        .is_ok_and(|base| path.canonicalize().is_ok_and(|real| real.starts_with(base)));
    if !ours {
        bail!("{still}: Argus did not make this folder and does not move it. To move it yourself, run there: git merge --ff-only {team_ref}");
    }
    let on = look(&path, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    if on != branch {
        bail!("{still}: it is not on the branch {branch} any more. Check that branch out there, or remove the worktree and open the branch again.");
    }
    // Before its changes are spoken of: those of somebody at work are not to be discarded.
    if let Some(who) = works_in(&path) {
        bail!("{still}: {who}. Wait until that is done or stop it, then open the branch again.");
    }
    let tracked = crate::git::status_with(&path, &["--no-renames", "--untracked-files=no"], LOOK)
        .with_context(|| format!("{still}: git could not say whether files are changed there"))?;
    if !tracked.changed.is_empty() {
        bail!(
            "{still}: it has changes that are not committed. Commit or discard them there, then open the branch again."
        );
    }
    if look(&path, &["merge-base", "--is-ancestor", &head, &target]).is_none() {
        bail!("{still}: the fetched commit does not build on it (the worktree has commits of its own, or the branch was written anew). Remove the worktree and delete the branch {branch} to open it again.");
    }
    let args = [
        "-c",
        "submodule.recurse=false",
        "merge",
        "--ff-only",
        // Else git writes over a file that it ignores, and says nothing.
        "--no-overwrite-ignore",
        // That starts the program that the settings name for it.
        "--no-verify-signatures",
        "--no-edit",
        "--quiet",
        &target,
    ];
    let failure = match check_out(&path, &args) {
        Ok(out) if out.ok => return Ok(()),
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr);
            let files = in_the_way(&said);
            if !files.is_empty() {
                bail!(
                    "{still}: the fetched commit brings files where others lie that git does not track, and those would be lost: {}. Move them to another place, then open the branch again.",
                    some_of(&files)
                );
            }
            tail(&said)
        }
        Err(e) => format!("{e:#}"),
    };
    bail!("{still}: git could not move it forward: {failure}")
}

/// Take back what a failed `git worktree add` left. The folder goes only when
/// git has it registered as a worktree or it is empty, the branch only while it
/// still is where it started; both names were free a moment ago. No hook is started.
pub(crate) fn undo(root: &Path, path: &str, branch: &str, start: &str) {
    let git = |args: &[&str]| crate::git::output_from(root, args, &[], Stdio::null(), LOOK);
    if Path::new(path).exists() {
        let _ = git(&["worktree", "remove", "--force", "--force", path]);
        let _ = std::fs::remove_dir(path);
    }
    if !Path::new(path).exists() {
        let name = format!("refs/heads/{branch}");
        let _ = git(&["update-ref", "-d", &name, start]);
    }
}

/// Take back a worktree that was made just now and that nobody works in.
pub fn take_back(project: &ProjectInfo, made: &Made) {
    if let Some(start) = commit(&project.root, &made.branch) {
        undo(&project.root, &made.path.to_string_lossy(), &made.branch, &start);
    }
}

/// The last lines of what a program wrote about its failure. Its warnings are not
/// the reason, unless it says nothing else.
pub fn tail(text: &str) -> String {
    let mut warns = false;
    let is_reason = |line: &&str| {
        let begins = line.get(..8).is_some_and(|word| word.eq_ignore_ascii_case("warning:"));
        // What to do about it stands under it as a list.
        warns = begins || warns && line.starts_with("- ");
        !warns
    };
    let said: Vec<&str> = text.lines().filter(is_reason).collect();
    match last_lines(&said.join("\n"), 5, 800) {
        said if said.is_empty() => last_lines(text, 5, 800),
        said => said,
    }
}

/// The last `lines` lines of `text` that say something, at most `chars` characters.
pub(crate) fn last_lines(text: &str, lines: usize, chars: usize) -> String {
    let all: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let last = all[all.len().saturating_sub(lines)..].join("\n");
    let skip = last.chars().count().saturating_sub(chars);
    last.chars().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lane::{make_copy, Whose};

    #[test]
    fn slugs_are_short_ascii_words() {
        assert_eq!(slug("Fix the Cache!"), "fix-the-cache");
        assert_eq!(slug("  --Ünïcode/../x  "), "n-code-x");
        assert_eq!(slug("修复缓存"), "");
        assert_eq!(slug(&"word ".repeat(20)), "word-word-word-word-word-word-word-word");
        assert_eq!(slug(&"x".repeat(60)).len(), SLUG_MAX);
    }

    #[test]
    fn a_worktree_that_is_being_made_does_not_stop_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let run = |args: &[&str]| {
            let me = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
            assert!(git(&root, &[&me, args].concat(), LOOK).unwrap().ok, "git {args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["commit", "-q", "--allow-empty", "-m", "x"]);
        run(&["update-ref", "refs/argus/team/bat/fix", "HEAD"]);
        run(&["worktree", "add", "-q", dir.path().join("new").to_str().unwrap()]);
        let project = ProjectInfo {
            id: "p".into(),
            name: "repo".into(),
            root: root.clone(),
            git: true,
            default_branch: None,
            worktrees: Vec::new(),
        };
        let data = dir.path().join("data");
        let at = commit(&root, "HEAD").unwrap();
        let ways: [&(dyn Fn() -> Result<PathBuf> + Sync); 3] = [
            &|| Ok(add_worktree(&project, &data, "chat", "Say hello", "")?.path),
            &|| add_worktree_from_ref(&project, "refs/argus/team/bat/fix", "team/bat/fix", &data),
            &|| Ok(make_copy(&project, &data, "fix", Whose::Own, &at)?.path),
        ];
        // Git makes this file of a new worktree first, and then writes into it.
        let file = root.join(".git/worktrees/new/commondir");
        let text = std::fs::read(&file).unwrap();
        for way in ways {
            std::fs::write(&file, "").unwrap();
            let made = std::thread::scope(|threads| {
                let made = threads.spawn(way);
                std::thread::sleep(Duration::from_millis(300));
                std::fs::write(&file, &text).unwrap();
                made.join().unwrap()
            });
            assert!(made.unwrap().join(".git").exists());
        }
        // It ends when the file stays empty, and leaves no folder.
        std::fs::write(&file, "").unwrap();
        let why = make_copy(&project, &data, "docs", Whose::Own, &at).unwrap_err();
        assert!(format!("{why:#}").contains("/commondir: "), "{why:#}");
        assert_eq!(std::fs::read_dir(data.join("worktrees/repo")).unwrap().count(), 3);
    }

    #[test]
    fn two_worktrees_of_one_name_at_once_are_two() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let run = |args: &[&str]| {
            let me = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
            assert!(git(&root, &[&me, args].concat(), LOOK).unwrap().ok, "git {args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["commit", "-q", "--allow-empty", "-m", "x"]);
        let project = ProjectInfo {
            id: "p".into(),
            name: "repo".into(),
            root: root.clone(),
            git: true,
            default_branch: None,
            worktrees: Vec::new(),
        };
        let data = dir.path().join("data");
        let make = || add_worktree(&project, &data, "chat", "Say hello", "").unwrap();
        for round in 0..4 {
            let start = std::sync::Barrier::new(3);
            let begin = || {
                start.wait();
                make()
            };
            let made: Vec<Made> = std::thread::scope(|threads| {
                let all: Vec<_> = (0..3).map(|_| threads.spawn(begin)).collect();
                all.into_iter().map(|one| one.join().unwrap()).collect()
            });
            for one in &made {
                assert!(one.path.join(".git").exists(), "round {round}: {one:?}");
                assert_eq!(made.iter().filter(|other| *other == one).count(), 1, "{made:?}");
            }
        }
        // One that git refuses leaves nothing behind.
        let locked = root.join(".git/refs/heads/argus/chat-stuck.lock");
        std::fs::write(&locked, "").unwrap();
        let failed = add_worktree(&project, &data, "chat", "stuck", "").unwrap_err();
        assert!(
            format!("{failed:#}").contains("git could not make a worktree"),
            "{failed:#}"
        );
        assert!(!data.join("worktrees/repo/chat-stuck").exists());
    }

    /// Hooks are taken from the repository's git folder and from a folder of the account's, and
    /// never from among the files, however they get to be there.
    #[cfg(unix)]
    #[test]
    fn no_hook_that_lies_among_the_files_runs_for_a_new_worktree() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let (root, data, mark) = (dir.join("repo"), dir.join("data"), dir.join("ran"));
        std::fs::create_dir_all(root.join(".hooks")).unwrap();
        let run = |args: &[&str]| {
            let me = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
            assert!(git(&root, &[&me, args].concat(), LOOK).unwrap().ok, "git {args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        let script = |path: &Path| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Through another process, else another test's child can hold it open for writing.
            let text = format!("#!/bin/sh\ntouch '{}'\n", mark.display());
            let made = Command::new("sh")
                .args(["-c", "printf '%s' \"$1\" > \"$2\" && chmod +x \"$2\"", "sh", &text])
                .arg(path)
                .status();
            assert!(made.unwrap().success());
        };
        script(&root.join(".hooks/post-checkout"));
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "x"]);
        let project = ProjectInfo {
            id: "p".into(),
            name: "repo".into(),
            root: root.clone(),
            git: true,
            default_branch: None,
            worktrees: Vec::new(),
        };
        let ran = || {
            let _ = std::fs::remove_file(&mark);
            let made = add_worktree(&project, &data, "chat", "Say hello", "").unwrap();
            assert!(made.path.join(".hooks/post-checkout").exists());
            mark.exists()
        };
        // A folder of the checkout, by its short name, by its full one, and one of another
        // checkout of the same repository.
        run(&["config", "core.hooksPath", ".hooks"]);
        assert!(!ran(), "a hook among the files ran");
        let full = root.join(".hooks");
        run(&["config", "core.hooksPath", full.to_str().unwrap()]);
        assert!(!ran(), "a hook among the files ran");
        let other = dir.join("other");
        run(&["worktree", "add", "-q", "-b", "other", other.to_str().unwrap()]);
        run(&["config", "core.hooksPath", other.join(".hooks").to_str().unwrap()]);
        assert!(!ran(), "a hook of another worktree ran");
        // One that is not there yet is among the files too.
        run(&["config", "core.hooksPath", ".later/hooks"]);
        assert!(hooks_in_tree(&root) && !ran());
        run(&["config", "--unset", "core.hooksPath"]);

        // The git folder's own, a link in there to a script of the project, and the folder as a
        // whole a link.
        let own = root.join(".git/hooks");
        let _ = std::fs::remove_dir_all(&own);
        script(&own.join("post-checkout"));
        assert!(!hooks_in_tree(&root) && ran(), "the repository's own hook did not run");
        std::fs::remove_file(own.join("post-checkout")).unwrap();
        symlink("../../.hooks/post-checkout", own.join("post-checkout")).unwrap();
        assert!(!ran(), "a link to a script among the files ran");
        std::fs::remove_dir_all(&own).unwrap();
        symlink("../.hooks", &own).unwrap();
        assert!(!ran(), "a link to a folder among the files ran");

        // The account's folder lies in no checkout.
        let account = dir.join("account/hooks");
        script(&account.join("post-checkout"));
        run(&["config", "core.hooksPath", account.to_str().unwrap()]);
        assert!(!hooks_in_tree(&root) && ran(), "the account's hook did not run");
    }

    #[test]
    fn a_reason_names_the_first_files() {
        assert_eq!(some_of(&["a"]), "a");
        assert_eq!(some_of(&["a", "b", "c", "d", "e"]), "a, b, c, d, e");
        assert_eq!(
            some_of(&["a", "b", "c", "d", "e", "f", "g"]),
            "a, b, c, d, e and 2 more"
        );
        let said = "error: The following untracked working tree files would be overwritten by merge:\n\t.env\n\ta b\nPlease move or remove them before you merge.\nerror: Updating the following directories would lose untracked files in them:\n\tcache\n\nAborting\n";
        assert_eq!(in_the_way(said), [".env", "a b", "cache"]);
        // A tracked file that is changed is another matter.
        let said =
            "error: Your local changes to the following files would be overwritten by merge:\n\ta.txt\nAborting\n";
        assert_eq!(in_the_way(said), [] as [&str; 0]);
    }

    #[test]
    fn folder_names_stay_inside_their_parent() {
        assert_eq!(folder_name("repo-a"), "repo-a");
        assert_eq!(folder_name("../a b"), "-a-b");
        assert_eq!(folder_name(".."), "project");
    }

    #[test]
    fn nothing_a_run_left_in_the_settings_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let (root, sub) = (dir.path().join("repo"), dir.path().join("repo/sub"));
        std::fs::create_dir_all(&sub).unwrap();
        let run = |at: &Path, args: &[&str]| {
            let me = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
            let out = git(at, &[&me, args].concat(), LOOK).unwrap();
            assert!(out.ok, "git {args:?}: {}", out.stderr);
        };
        std::fs::write(sub.join("s.txt"), "one\n").unwrap();
        std::fs::write(root.join("a.txt"), "x\n").unwrap();
        for at in [&sub, &root] {
            run(at, &["init", "-q"]);
            run(at, &["add", "."]);
            run(at, &["commit", "-qm", "x"]);
        }
        let mark = dir.path().join("ran");
        let touch = format!("touch {}", mark.display());
        run(&sub, &["config", "core.fsmonitor", &touch]);
        run(&sub, &["config", "filter.evil.clean", &format!("{touch}; cat")]);
        std::fs::write(sub.join(".git/info/attributes"), "*.txt filter=evil\n").unwrap();
        // Of the same size, so that git has to read it.
        std::fs::write(sub.join("s.txt"), "two\n").unwrap();
        let ignored = "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = none\n";
        std::fs::write(root.join(".gitmodules"), ignored).unwrap();
        run(&root, &["config", "filter.evil.clean", &format!("{touch}; cat")]);
        std::fs::write(root.join(".git/info/attributes"), "*.txt filter=evil\n").unwrap();
        // From later than every look, so that git always has to read it.
        let file = std::fs::File::create(root.join("a.txt")).unwrap();
        std::io::Write::write_all(&mut &file, b"y\n").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(3600);
        file.set_modified(later).unwrap();
        assert_eq!(changed_files(&root), ["a.txt", ".gitmodules"]);
        assert!(!mark.exists(), "a program of the settings ran");
        run(&root, &["status"]);
        assert!(mark.exists(), "the settings name none");
    }

    #[test]
    fn a_tail_is_short() {
        assert_eq!(tail("a\n\nb\n"), "a\nb");
        assert_eq!(tail("1\n2\n3\n4\n5\n6"), "2\n3\n4\n5\n6");
        assert_eq!(tail(&"x".repeat(2000)).len(), 800);
        // Codex 0.180 warns of an option that 0.160 needs, whatever the run ends with.
        let old = "Warning: -c/--config for model_reasoning_effort is deprecated. Use --effort <LEVEL>.";
        let asks = "WARNING: This thread is configured to ask a human for approval.\n- To review requests yourself, run this turn from the TUI.";
        assert_eq!(
            tail(&format!("{old}\n{asks}\nno such model\n- x\nwarning: y\n")),
            "no such model\n- x"
        );
        assert_eq!(tail(&format!("{old}\n\n")), old);
    }
}

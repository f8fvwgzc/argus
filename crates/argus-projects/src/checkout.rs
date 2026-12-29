//! The worktree and branch of an issue or a chat, and what changed there. Making
//! the two adds a branch and a checkout outside the repository's folder, and never
//! touches an existing one.

use crate::git::path_with_lfs;
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::{output, Output};
use argus_core::programs::clean_env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// For calls that only look.
const LOOK: Duration = Duration::from_secs(10);
/// For a checkout: a large repository with hooks or LFS files takes minutes.
const CHECKOUT: Duration = Duration::from_secs(300);
/// Longest slug, in characters.
const SLUG_MAX: usize = 40;
/// How many names are tried before giving up.
const NAMES: usize = 100;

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
fn worktrees_dir(data_dir: &Path) -> PathBuf {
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
fn folder_name(name: &str) -> String {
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

/// Check out a new branch `argus/<front>-<slug>` at
/// `<data dir>/worktrees/<repo>/<front>-<slug>`: `front` is the number of an
/// issue or `chat`, the slug comes from `title`. A name that is taken, as a
/// branch or a folder, gets a number behind it.
pub fn add_worktree(project: &ProjectInfo, data_dir: &Path, front: &str, title: &str, branch: &str) -> Result<Made> {
    let root = &project.root;
    let start = start_point(project, branch)?;
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    // The real path, as git will list it.
    let parent = std::fs::create_dir_all(&parent)
        .and_then(|()| parent.canonicalize())
        .with_context(|| format!("cannot make the folder {}", parent.display()))?;
    let name = match slug(title) {
        s if s.is_empty() => front.to_string(),
        s => format!("{front}-{s}"),
    };
    let mut names = std::iter::once(name.clone()).chain((2..=NAMES).map(|n| format!("{name}-{n}")));
    let (path, branch) = loop {
        let next = names.next();
        let next = next.ok_or_else(|| anyhow!("no free name for a branch argus/{name}, delete old ones"))?;
        let (path, branch) = (parent.join(&next), format!("argus/{next}"));
        let taken = format!("refs/heads/{branch}");
        if look(root, &["show-ref", "--verify", "--quiet", &taken]).is_some() {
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
    // No upstream: a plain `git push` there must not aim at the default branch.
    let args = [
        "worktree",
        "add",
        "--quiet",
        "--no-track",
        "-b",
        &branch,
        path_text,
        &start,
    ];
    let failure = match git(root, &args, CHECKOUT) {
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
/// project needs, would start the teammate's. Whoever runs its tests runs
/// that code.
///
/// Refused when the local branch or the folder is there already; nothing is
/// given another name, as the caller told its user this one.
pub fn add_worktree_from_ref(project: &ProjectInfo, team_ref: &str, branch: &str, data_dir: &Path) -> Result<PathBuf> {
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
    // The git of the looks: it starts no hook. With git-lfs where the user has it,
    // as a checkout of files it keeps fails without.
    let lfs = path_with_lfs();
    let env: [(&str, &std::ffi::OsStr); 1] = [("PATH", &lfs)];
    let made = crate::git::output_from(root, &args, &env, std::process::Stdio::null(), CHECKOUT);
    let failure = match made {
        Ok(out) if out.ok => return Ok(path),
        Ok(out) => tail(&String::from_utf8_lossy(&out.stderr)),
        Err(e) => format!("{e:#}"),
    };
    undo(root, path_text, branch, &start);
    bail!("git could not make a worktree: {failure}")
}

/// Move the worktree at `path`, which [`add_worktree_from_ref`] made for the local
/// branch `branch`, forward to where `team_ref` points after the teammate's branch was
/// fetched again. Nothing happens when it is there already.
///
/// It moves only when nothing can be lost: the worktree is one Argus made for this
/// project, it is on `branch`, no file git tracks is changed there, and the fetched
/// commit builds on the one it has (`git merge --ff-only`). Else it stays as it is, and
/// the error names the older commit it is at and says why. No hook runs, as when the
/// worktree was made: the files are a teammate's.
pub fn forward_worktree_to_ref(
    project: &ProjectInfo,
    team_ref: &str,
    branch: &str,
    path: &Path,
    data_dir: &Path,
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
        "--no-edit",
        "--quiet",
        &target,
    ];
    let lfs = path_with_lfs();
    let env: [(&str, &std::ffi::OsStr); 1] = [("PATH", &lfs)];
    let moved = crate::git::output_from(&path, &args, &env, std::process::Stdio::null(), CHECKOUT);
    let failure = match moved {
        Ok(out) if out.ok => return Ok(()),
        Ok(out) => tail(&String::from_utf8_lossy(&out.stderr)),
        Err(e) => format!("{e:#}"),
    };
    bail!("{still}: git could not move it forward: {failure}")
}

/// Take back what a failed `git worktree add` left. The folder goes only when
/// git has it registered as a worktree or it is empty, the branch only while it
/// still is where it started; both names were free a moment ago.
fn undo(root: &Path, path: &str, branch: &str, start: &str) {
    if Path::new(path).exists() {
        let _ = git(root, &["worktree", "remove", "--force", "--force", path], LOOK);
        let _ = std::fs::remove_dir(path);
    }
    if !Path::new(path).exists() {
        let name = format!("refs/heads/{branch}");
        let _ = git(root, &["update-ref", "-d", &name, start], LOOK);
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

    #[test]
    fn slugs_are_short_ascii_words() {
        assert_eq!(slug("Fix the Cache!"), "fix-the-cache");
        assert_eq!(slug("  --Ünïcode/../x  "), "n-code-x");
        assert_eq!(slug("修复缓存"), "");
        assert_eq!(slug(&"word ".repeat(20)), "word-word-word-word-word-word-word-word");
        assert_eq!(slug(&"x".repeat(60)).len(), SLUG_MAX);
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

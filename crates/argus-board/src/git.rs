//! The worktree and branch of an issue, and what changed there. Making the two
//! is all Argus changes in a repository: it adds a branch and a checkout outside
//! the repository's folder, and never touches an existing one.

use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::{output, Output};
use argus_core::programs::clean_env;
use argus_projects::ProjectInfo;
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
pub(crate) fn repository(dir: &Path) -> Option<PathBuf> {
    checkout(dir).map(|(common, _)| common)
}

/// The files that differ from the last commit in the worktree `dir`, new ones
/// among them; none when git cannot say. What is changed inside a submodule is
/// not looked at: git would start there with settings the run can have written,
/// and they can name a program, which no sandbox holds here.
pub(crate) fn changed_files(dir: &Path) -> Vec<String> {
    // A renamed file is listed under its new name and its old one.
    let args = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
    ];
    let Some(out) = git(dir, &args, LOOK).ok().filter(|o| o.ok) else {
        return Vec::new();
    };
    let names = out.stdout.split('\0').filter_map(|entry| entry.get(3..));
    names.map(String::from).collect()
}

/// Where Argus puts the worktrees of all projects.
fn worktrees_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("worktrees")
}

/// `path` as the project knows it: one of its worktrees, or one Argus made for
/// it that the project list does not show yet.
pub(crate) fn worktree_of(project: &ProjectInfo, data_dir: &Path, path: &str) -> Result<PathBuf> {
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
pub(crate) fn slug(title: &str) -> String {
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

/// The commit a new branch starts from: the issue's own `branch` when it has
/// one, else the default branch. Of the local default branch and its remote
/// one, the remote wins only when it has all local commits: a checkout that was
/// not pulled for a while is common, and unpushed commits must not be lost.
fn start_point(project: &ProjectInfo, branch: &str) -> Result<String> {
    let root = &project.root;
    if !branch.is_empty() {
        return commit(root, &format!("refs/heads/{branch}"))
            .or_else(|| commit(root, &format!("refs/remotes/{branch}")))
            .ok_or_else(|| {
                anyhow!(
                    "{} has no branch {branch}, choose another for the issue or clear it",
                    project.name
                )
            });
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

/// A new worktree of an issue.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Made {
    pub path: PathBuf,
    pub branch: String,
}

/// Check out a new branch `argus/<number>-<slug>` at
/// `<data dir>/worktrees/<repo>/<number>-<slug>`. A name that is taken, as a
/// branch or a folder, gets a number behind it.
pub(crate) fn add_worktree(
    project: &ProjectInfo,
    data_dir: &Path,
    number: i64,
    title: &str,
    branch: &str,
) -> Result<Made> {
    let root = &project.root;
    let start = start_point(project, branch)?;
    let parent = worktrees_dir(data_dir).join(folder_name(&project.name));
    // The real path, as git will list it.
    let parent = std::fs::create_dir_all(&parent)
        .and_then(|()| parent.canonicalize())
        .with_context(|| format!("cannot make the folder {}", parent.display()))?;
    let name = match slug(title) {
        s if s.is_empty() => number.to_string(),
        s => format!("{number}-{s}"),
    };
    let free = |name: &String| {
        let taken = format!("refs/heads/argus/{name}");
        std::fs::symlink_metadata(parent.join(name)).is_err()
            && look(root, &["show-ref", "--verify", "--quiet", &taken]).is_none()
    };
    let name = std::iter::once(name.clone())
        .chain((2..=NAMES).map(|n| format!("{name}-{n}")))
        .find(free)
        .ok_or_else(|| anyhow!("no free name for a branch argus/{name}, delete old ones"))?;
    let path = parent.join(&name);
    let branch = format!("argus/{name}");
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

/// Take back what a failed `git worktree add` left. The folder goes only when
/// git has it registered as a worktree, the branch only while it still is where
/// it started; both names were free a moment ago.
fn undo(root: &Path, path: &str, branch: &str, start: &str) {
    if Path::new(path).exists() {
        let _ = git(root, &["worktree", "remove", "--force", "--force", path], LOOK);
    }
    if !Path::new(path).exists() {
        let name = format!("refs/heads/{branch}");
        let _ = git(root, &["update-ref", "-d", &name, start], LOOK);
    }
}

/// The last lines of what a program wrote about its failure.
pub(crate) fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let last = lines[lines.len().saturating_sub(5)..].join("\n");
    let skip = last.chars().count().saturating_sub(800);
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
    fn folder_names_stay_inside_their_parent() {
        assert_eq!(folder_name("repo-a"), "repo-a");
        assert_eq!(folder_name("../a b"), "-a-b");
        assert_eq!(folder_name(".."), "project");
    }

    #[test]
    fn nothing_a_run_left_in_a_submodule_is_started() {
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
        std::fs::write(root.join("a.txt"), "y\n").unwrap();
        assert_eq!(changed_files(&root), ["a.txt", ".gitmodules"]);
        assert!(!mark.exists(), "a program of the submodule's settings ran");
    }

    #[test]
    fn a_tail_is_short() {
        assert_eq!(tail("a\n\nb\n"), "a\nb");
        assert_eq!(tail("1\n2\n3\n4\n5\n6"), "2\n3\n4\n5\n6");
        assert_eq!(tail(&"x".repeat(2000)).len(), 800);
    }
}

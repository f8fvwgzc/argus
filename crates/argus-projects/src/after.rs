//! What the work in a worktree has come to: how much it changed against the
//! default branch, whether the two merge, and the pull request of its branch.
//!
//! All of it only looks. The files are counted as "Review its work" counts them
//! ([`crate::review`]). The merge is tried with `git merge-tree --write-tree`,
//! which writes the merged files into the object store and nothing else: no file
//! of the worktree, no index and no ref changes, and nothing is fetched. The
//! pull request is looked up with the user's `gh`, which only reads.

use crate::actions::alone;
use crate::{git, review};
use argus_core::process::output;
use argus_core::programs::{clean_env, path_for};
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Files of a conflict that are named at most.
pub const CONFLICTS_MAX: usize = 1_000;

/// How much a worktree changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    pub files: usize,
    pub added: i64,
    pub removed: i64,
}

/// What git says about the work in a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Local {
    /// Against the commit the work began at, work that is not committed included.
    /// `None` when git cannot say.
    pub changes: Option<Changes>,
    /// The files that do not merge with the default branch, none when it merges
    /// cleanly. `None` when that was not tried.
    pub conflicts: Option<Vec<String>>,
}

/// A pull request, as GitHub knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub url: String,
    /// `open`, `merged` or `closed`.
    pub state: &'static str,
    /// `yes`, `no` or `unknown`.
    pub mergeable: &'static str,
}

/// The commit `name` points to in the repository of `dir`.
fn commit(dir: &Path, name: &str) -> Option<String> {
    let args = ["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")];
    git::text(dir, &args).filter(|sha| !sha.is_empty())
}

/// The ref the work is compared with and its commit: the one the project list
/// found (`origin/main`), else `origin/<branch>`, else `<branch>`, whichever is
/// there. Nothing is fetched for it.
pub(crate) fn base_ref(dir: &Path, default: &(String, String)) -> Option<(String, String)> {
    let (branch, known) = default;
    [known.clone(), format!("origin/{branch}"), branch.clone()]
        .into_iter()
        .filter(|name| !name.is_empty() && !name.starts_with('-'))
        .find_map(|name| commit(dir, &name).map(|tip| (name, tip)))
}

/// Whether the settings of the repository at `dir` name a program that merges
/// files. Whoever could write them chose it, and a look starts no such program.
/// `None` when git cannot say.
fn names_merge_program(dir: &Path) -> Option<bool> {
    let args = ["config", "--show-scope", "-z", "--get-regexp", r"^merge\..*\.driver$"];
    let out = git::output(dir, &args, &[]).ok()?;
    // Git says nothing when there are none.
    if !out.ok {
        return out.stderr.is_empty().then_some(false);
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut fields = text.split('\0');
    let mut found = false;
    while let (Some(scope), Some(_setting)) = (fields.next(), fields.next()) {
        found |= matches!(scope, "local" | "worktree");
    }
    Some(found)
}

/// The files that do not merge when `head` is merged with `tip`, which have the
/// common commit `start`. `None` when git cannot try: it is older than 2.38, it
/// fails, or the repository names a program for merging.
fn conflicts(dir: &Path, tip: &str, head: &str, start: &str) -> Option<Vec<String>> {
    // Nothing of its own is committed, or the default branch has not moved.
    if start == head || start == tip {
        return Some(Vec::new());
    }
    if names_merge_program(dir)? {
        return None;
    }
    let args = [
        // Else the files go through the filters of the repository first.
        "-c",
        "merge.renormalize=false",
        "merge-tree",
        "--write-tree",
        "--name-only",
        "-z",
        "--no-messages",
        tip,
        head,
    ];
    let out = git::output(dir, &args, &[]).ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut fields = text.split('\0');
    // The merged tree comes first, also with conflicts. An older git, or one that
    // fails, names none.
    let tree = fields.next()?.trim();
    if tree.len() < 40 || !tree.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let files: Vec<String> = fields.take_while(|name| !name.is_empty()).map(String::from).collect();
    match (out.ok, files.is_empty()) {
        (true, _) => Some(Vec::new()),
        (false, true) => None,
        (false, false) => Some(files.into_iter().take(CONFLICTS_MAX).collect()),
    }
}

/// What git says about the work in `worktree`, compared with `default`, the
/// default branch of its project and the ref the project list compares with
/// (`main`, `origin/main`).
pub fn local(worktree: &Path, default: Option<&(String, String)>) -> Local {
    let base = default.and_then(|default| base_ref(worktree, default));
    let Ok(changed) = review::changed(worktree, base.as_ref().map(|(name, _)| name.as_str())) else {
        return Local::default();
    };
    let changes = Changes {
        files: changed.files.len(),
        added: changed.files.iter().map(|f| f.additions).sum(),
        removed: changed.files.iter().map(|f| f.deletions).sum(),
    };
    // Without a common commit there is nothing the two could be merged over.
    let conflicts = match (&base, &changed.st.oid, &changed.base_ref) {
        (Some((_, tip)), Some(head), Some(_)) => conflicts(worktree, tip, head, &changed.base),
        _ => None,
    };
    Local {
        changes: Some(changes),
        conflicts,
    }
}

/// Where the work in a worktree stands: what a question about its branch is answered from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// Empty when no branch is checked out.
    pub branch: String,
    /// The ref it is compared with (`origin/main`), and the commits since then.
    pub since: Option<(String, usize)>,
    /// Files that differ from the last commit.
    pub open: usize,
    /// The branch at the remote, and the commits that are not there yet. `None`: it was not pushed,
    /// as far as this repository knows. Nobody is asked.
    pub pushed: Option<(String, usize)>,
}

/// Where the work in `worktree` stands, `None` when git cannot say. `default` as in [`local`].
pub fn standing(worktree: &Path, default: Option<&(String, String)>) -> Option<Standing> {
    commit(worktree, "HEAD")?;
    let text = |args: &[&str]| git::text(worktree, args).map(|text| text.trim().to_string());
    let branch = text(&["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_default();
    let behind = |name: &str| text(&["rev-list", "--count", &format!("{name}..HEAD")])?.parse().ok();
    let base = default.and_then(|default| base_ref(worktree, default));
    let pushed = (!branch.is_empty()).then(|| format!("origin/{branch}"));
    Some(Standing {
        since: base.and_then(|(name, _)| behind(&name).map(|count| (name, count))),
        open: crate::checkout::changed_files(worktree).len(),
        pushed: pushed
            .filter(|name| commit(worktree, name).is_some())
            .and_then(|name| behind(&name).map(|count| (name, count))),
        branch,
    })
}

/// The newest pull request of `branch` in the repository of `dir`, open or not,
/// as `gh` at `gh` finds it within `limit`. `None` without one, and whenever `gh`
/// cannot say: nobody is signed in, there is no remote, the network is away, it
/// takes too long.
pub fn pull_request(dir: &Path, gh: &Path, branch: &str, limit: Duration) -> Option<Pull> {
    if branch.is_empty() {
        return None;
    }
    let mut command = Command::new(gh);
    clean_env(&mut command);
    command.env("PATH", path_for(gh)).env("GIT_TERMINAL_PROMPT", "0");
    let args = [
        "pr",
        "list",
        "--head",
        branch,
        "--state",
        "all",
        "--json",
        "number,url,state,mergeable",
        "--limit",
        "1",
    ];
    let out = output(alone(command, dir, &args), limit).ok().filter(|out| out.ok)?;
    let found: Value = serde_json::from_str(&out.stdout).ok()?;
    let pull = found.as_array()?.first()?;
    let text = |key: &str| pull[key].as_str().unwrap_or_default();
    let state = match text("state").to_ascii_uppercase().as_str() {
        "OPEN" => "open",
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => return None,
    };
    let mergeable = match text("mergeable").to_ascii_uppercase().as_str() {
        "MERGEABLE" => "yes",
        "CONFLICTING" => "no",
        _ => "unknown",
    };
    let url = text("url");
    let is_address = (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(|c: char| c.is_control() || c.is_whitespace());
    Some(Pull {
        number: pull["number"].as_u64().filter(|number| *number > 0)?,
        url: is_address.then(|| url.to_string())?,
        state,
        mergeable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::time::Instant;

    fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Dev")
            .env("GIT_AUTHOR_EMAIL", "dev@example.com")
            .env("GIT_COMMITTER_NAME", "Dev")
            .env("GIT_COMMITTER_EMAIL", "dev@example.com")
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8_lossy(&said).trim().to_string())
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let (ok, said) = try_git(dir, args);
        assert!(ok, "git {args:?}: {said}");
        said
    }

    /// A repository with one commit on `main`, and a worktree of it on the branch
    /// `work`, both in a folder of their own.
    struct Place {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        work: PathBuf,
    }

    const FIRST: &str = "one\ntwo\nthree\nfour\nfive\n";

    impl Place {
        fn new() -> Place {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().canonicalize().unwrap();
            let (repo, work) = (dir.join("repo"), dir.join("work"));
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            std::fs::write(repo.join("a.txt"), FIRST).unwrap();
            std::fs::write(repo.join("b.txt"), "b\n").unwrap();
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-qm", "First"]);
            git(&repo, &["worktree", "add", "-q", "-b", "work", work.to_str().unwrap()]);
            Place {
                _temp: temp,
                repo,
                work,
            }
        }

        fn commit(&self, dir: &Path, file: &str, text: &str) {
            std::fs::write(dir.join(file), text).unwrap();
            git(dir, &["add", "."]);
            git(dir, &["commit", "-qm", "Change"]);
        }

        /// Everything a look must leave as it is: the refs, both heads, what is staged
        /// and changed in both checkouts, the stashes and the bytes of both indexes.
        fn state(&self) -> Vec<String> {
            let index = |dir: &Path| {
                let file = git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]);
                format!("{:?}", std::fs::read(file).unwrap())
            };
            let mut state = vec![git(&self.repo, &["for-each-ref"]), git(&self.repo, &["stash", "list"])];
            for dir in [&self.repo, &self.work] {
                state.push(git(dir, &["rev-parse", "HEAD"]));
                state.push(git(dir, &["symbolic-ref", "HEAD"]));
                state.push(git(dir, &["status", "--porcelain=v1", "--untracked-files=all"]));
                state.push(git(dir, &["diff"]));
                state.push(git(dir, &["diff", "--cached"]));
                state.push(index(dir));
                let mut files: Vec<_> = std::fs::read_dir(dir)
                    .unwrap()
                    .map(|f| f.unwrap().file_name())
                    .collect();
                files.sort();
                state.push(format!("{files:?}"));
            }
            state
        }
    }

    fn main() -> (String, String) {
        ("main".to_string(), "main".to_string())
    }

    fn changes(files: usize, added: i64, removed: i64) -> Option<Changes> {
        Some(Changes { files, added, removed })
    }

    #[test]
    fn where_the_work_stands_is_read_without_a_change() {
        let place = Place::new();
        let main = ("main".to_string(), "main".to_string());
        std::fs::write(place.work.join("new.txt"), "x\n").unwrap();
        let before = place.state();
        let now = standing(&place.work, Some(&main)).unwrap();
        assert_eq!(place.state(), before);
        let want = Standing {
            branch: "work".into(),
            since: Some(("main".into(), 0)),
            open: 1,
            pushed: None,
        };
        assert_eq!(now, want);

        place.commit(&place.work, "new.txt", "y\n");
        let tip = git(&place.work, &["rev-parse", "HEAD"]);
        git(&place.repo, &["update-ref", "refs/remotes/origin/work", &tip]);
        place.commit(&place.work, "new.txt", "z\n");
        let now = standing(&place.work, Some(&main)).unwrap();
        assert_eq!((now.since, now.open), (Some(("main".into(), 2)), 0));
        assert_eq!(now.pushed, Some(("origin/work".into(), 1)));

        git(&place.work, &["checkout", "-q", "--detach"]);
        let now = standing(&place.work, None).unwrap();
        assert_eq!((now.branch.as_str(), now.since, now.pushed), ("", None, None));
        assert_eq!(standing(&place.work.join("none"), None), None);
    }

    #[test]
    fn work_that_merges_cleanly_is_counted_and_has_no_conflicts() {
        let p = Place::new();
        // Nothing done yet.
        let nothing = Local {
            changes: changes(0, 0, 0),
            conflicts: Some(Vec::new()),
        };
        assert_eq!(local(&p.work, Some(&main())), nothing);
        // Committed work, work that is not committed and a new file count together.
        p.commit(&p.work, "a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n");
        std::fs::write(p.work.join("b.txt"), "b changed\n").unwrap();
        std::fs::write(p.work.join("new.txt"), "1\n2\n3\n").unwrap();
        let done = Local {
            changes: changes(3, 5, 1),
            conflicts: Some(Vec::new()),
        };
        assert_eq!(local(&p.work, Some(&main())), done);
        // The default branch moves on in another file, and in another place of the same one.
        p.commit(&p.repo, "c.txt", "c\n");
        p.commit(&p.repo, "a.txt", "zero\none\ntwo\nthree\nfour\nfive\n");
        let before = p.state();
        assert_eq!(local(&p.work, Some(&main())), done, "counted from where the work began");
        assert_eq!(p.state(), before);
    }

    #[test]
    fn a_conflict_names_its_files_and_changes_nothing() {
        let p = Place::new();
        p.commit(&p.work, "a.txt", "one\ntwo\nTHREE\nfour\nfive\n");
        p.commit(&p.work, "b.txt", "mine\n");
        p.commit(&p.repo, "a.txt", "one\ntwo\n3\nfour\nfive\n");
        p.commit(&p.repo, "b.txt", "theirs\n");
        p.commit(&p.repo, "c.txt", "c\n");
        // Work that is not committed is in nobody's merge.
        std::fs::write(p.work.join("c.txt"), "mine too\n").unwrap();
        git(&p.work, &["add", "c.txt"]);
        std::fs::write(p.work.join("d.txt"), "d\n").unwrap();
        let before = p.state();
        let found = local(&p.work, Some(&main()));
        assert_eq!(found.conflicts, Some(vec!["a.txt".to_string(), "b.txt".to_string()]));
        assert_eq!(found.changes, changes(4, 4, 2));
        assert_eq!(p.state(), before, "no ref, no index and no file changed");
        assert!(!try_git(&p.work, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).0);
        // Once the work has the default branch in it, nothing conflicts.
        std::fs::remove_file(p.work.join("d.txt")).unwrap();
        git(&p.work, &["reset", "-q", "--hard"]);
        let (merged, _) = try_git(&p.work, &["merge", "-q", "main"]);
        assert!(!merged);
        std::fs::write(p.work.join("a.txt"), "one\ntwo\n3 and THREE\nfour\nfive\n").unwrap();
        std::fs::write(p.work.join("b.txt"), "ours\n").unwrap();
        git(&p.work, &["add", "."]);
        git(&p.work, &["commit", "-qm", "Merge"]);
        assert_eq!(local(&p.work, Some(&main())).conflicts, Some(Vec::new()));
    }

    #[test]
    fn without_a_base_nothing_is_merged() {
        let p = Place::new();
        p.commit(&p.work, "a.txt", "changed\n");
        std::fs::write(p.work.join("b.txt"), "b\nmore\n").unwrap();
        // No default branch is known: only what is not committed can be counted.
        let found = local(&p.work, None);
        assert_eq!((found.changes, found.conflicts), (changes(1, 1, 0), None));
        // One that is named and not there is the same.
        let gone = ("trunk".to_string(), "origin/trunk".to_string());
        let found = local(&p.work, Some(&gone));
        assert_eq!((found.changes, found.conflicts), (changes(1, 1, 0), None));
        // A branch that shares no commit with the default one.
        git(&p.work, &["checkout", "-q", "--orphan", "alone"]);
        git(&p.work, &["commit", "-qm", "Alone"]);
        let found = local(&p.work, Some(&main()));
        assert_eq!((found.changes, found.conflicts), (changes(1, 1, 0), None));
    }

    #[test]
    fn the_ref_of_the_remote_is_compared_with_when_it_is_there() {
        let p = Place::new();
        p.commit(&p.work, "a.txt", "one\ntwo\nTHREE\nfour\nfive\n");
        // What was fetched last is ahead of the local branch, and conflicts.
        git(&p.repo, &["checkout", "-q", "-b", "ahead"]);
        p.commit(&p.repo, "a.txt", "one\ntwo\n3\nfour\nfive\n");
        git(&p.repo, &["update-ref", "refs/remotes/origin/main", "ahead"]);
        git(&p.repo, &["checkout", "-q", "main"]);
        let conflicts = Some(vec!["a.txt".to_string()]);
        let of_remote = ("main".to_string(), "origin/main".to_string());
        assert_eq!(local(&p.work, Some(&of_remote)).conflicts, conflicts);
        // The project list may not have seen it yet.
        assert_eq!(local(&p.work, Some(&main())).conflicts, Some(Vec::new()));
        let stale = ("main".to_string(), "origin/gone".to_string());
        assert_eq!(local(&p.work, Some(&stale)).conflicts, conflicts);
        // Without it the local branch is.
        git(&p.repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(local(&p.work, Some(&of_remote)).conflicts, Some(Vec::new()));
    }

    #[test]
    fn a_folder_that_is_gone_or_no_repository_says_nothing() {
        let p = Place::new();
        let plain = p.repo.parent().unwrap().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert_eq!(local(&plain, Some(&main())), Local::default());
        std::fs::remove_dir_all(&p.work).unwrap();
        assert_eq!(local(&p.work, Some(&main())), Local::default());
    }

    #[test]
    fn a_program_the_repository_names_for_merging_is_not_started() {
        let p = Place::new();
        let ran = p.repo.parent().unwrap().join("ran");
        std::fs::write(p.repo.join(".gitattributes"), "*.txt merge=mine\n").unwrap();
        git(&p.repo, &["add", "."]);
        git(&p.repo, &["commit", "-qm", "Attributes"]);
        git(&p.work, &["merge", "-q", "main"]);
        p.commit(&p.work, "a.txt", "one\ntwo\nTHREE\nfour\nfive\n");
        p.commit(&p.repo, "a.txt", "one\ntwo\n3\nfour\nfive\n");
        let driver = format!("touch '{}'; exit 1", ran.display());
        git(&p.repo, &["config", "merge.mine.driver", &driver]);
        assert_eq!(names_merge_program(&p.work), Some(true));
        let found = local(&p.work, Some(&main()));
        assert_eq!((found.changes, found.conflicts), (changes(1, 1, 1), None));
        assert!(!ran.exists(), "the program ran");
        // Without the setting the attribute names nothing, and git merges as always.
        git(&p.repo, &["config", "--unset", "merge.mine.driver"]);
        assert_eq!(names_merge_program(&p.work), Some(false));
        assert_eq!(local(&p.work, Some(&main())).conflicts, Some(vec!["a.txt".to_string()]));
    }

    #[test]
    fn many_conflicts_are_cut() {
        let p = Place::new();
        let write = |dir: &Path, text: &str| {
            for n in 0..CONFLICTS_MAX + 5 {
                std::fs::write(dir.join(format!("f{n:04}.txt")), text).unwrap();
            }
            git(dir, &["add", "."]);
            git(dir, &["commit", "-qm", "Many"]);
        };
        write(&p.work, "mine\n");
        write(&p.repo, "theirs\n");
        let files = local(&p.work, Some(&main())).conflicts.unwrap();
        assert_eq!(files.len(), CONFLICTS_MAX);
        assert_eq!((files[0].as_str(), files[999].as_str()), ("f0000.txt", "f0999.txt"));
    }

    /// Write a program through another process: this one must not hold it open for
    /// writing while a test in another thread forks (Linux refuses to run it then).
    fn program(path: &Path, text: &str) {
        let mut sh = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
    }

    /// A `gh` that writes down how it was called and then does `does`.
    fn gh(dir: &Path, does: &str) -> PathBuf {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let text = format!(
            "#!/bin/sh\nhere=$(cd \"$(dirname \"$0\")\" && pwd)\nprintf '%s\\n' \"$@\" > \"$here/args\"\n\
             pwd -P > \"$here/cwd\"\nenv > \"$here/env\"\n{does}\n"
        );
        program(&bin.join("gh"), &text);
        bin.join("gh")
    }

    const WAIT: Duration = Duration::from_secs(20);

    #[test]
    fn the_pull_request_is_read_from_gh() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let answer = |json: &str| {
            let gh = gh(&dir, &format!("cat <<'JSON'\n{json}\nJSON"));
            pull_request(&dir, &gh, "argus/1-fix", WAIT)
        };
        let pull = |state, mergeable| {
            Some(Pull {
                number: 12,
                url: "https://github.com/o/r/pull/12".to_string(),
                state,
                mergeable,
            })
        };
        let one = |state: &str, mergeable: &str| {
            format!(
                r#"[{{"mergeable":"{mergeable}","number":12,"state":"{state}","url":"https://github.com/o/r/pull/12"}}]"#
            )
        };
        assert_eq!(answer(&one("OPEN", "MERGEABLE")), pull("open", "yes"));
        // Asked in the folder, for this branch, whatever its state, and for nothing but these facts.
        let read = |name: &str| std::fs::read_to_string(dir.join("bin").join(name)).unwrap();
        assert_eq!(
            read("args").lines().collect::<Vec<_>>(),
            [
                "pr",
                "list",
                "--head",
                "argus/1-fix",
                "--state",
                "all",
                "--json",
                "number,url,state,mergeable",
                "--limit",
                "1"
            ]
        );
        assert_eq!(read("cwd").trim(), dir.to_str().unwrap());
        let env = read("env");
        assert!(
            env.contains("GH_PROMPT_DISABLED=1") && env.contains("GIT_TERMINAL_PROMPT=0"),
            "{env}"
        );
        assert_eq!(answer(&one("OPEN", "CONFLICTING")), pull("open", "no"));
        assert_eq!(answer(&one("OPEN", "UNKNOWN")), pull("open", "unknown"));
        assert_eq!(answer(&one("MERGED", "UNKNOWN")), pull("merged", "unknown"));
        assert_eq!(answer(&one("CLOSED", "CONFLICTING")), pull("closed", "no"));
        // None, and what is no answer.
        assert_eq!(answer("[]"), None);
        assert_eq!(answer(""), None);
        assert_eq!(answer("not JSON"), None);
        assert_eq!(answer("{}"), None);
        assert_eq!(answer(&one("DRAFT", "MERGEABLE")), None);
        assert_eq!(
            answer(r#"[{"number":0,"state":"OPEN","url":"https://github.com/o/r/pull/0"}]"#),
            None
        );
        assert_eq!(
            answer(r#"[{"number":3,"state":"OPEN","url":"file:///etc/passwd"}]"#),
            None
        );
        assert_eq!(answer(r#"[{"number":3,"state":"OPEN"}]"#), None);
    }

    #[test]
    fn a_gh_that_fails_or_is_slow_or_missing_gives_no_pull_request() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        // Nobody is signed in: it says so and still prints something.
        let signed_out = gh(
            &dir,
            "echo '[{\"number\":1,\"state\":\"OPEN\",\"url\":\"https://github.com/o/r/pull/1\"}]'\n\
             echo 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4",
        );
        assert_eq!(pull_request(&dir, &signed_out, "work", WAIT), None);
        let no_remote = gh(&dir, "echo 'no git remotes found' >&2\nexit 1");
        assert_eq!(pull_request(&dir, &no_remote, "work", WAIT), None);
        // No branch: nothing is asked.
        std::fs::remove_file(dir.join("bin/args")).unwrap();
        assert_eq!(pull_request(&dir, &no_remote, "", WAIT), None);
        assert!(!dir.join("bin/args").exists());
        // It is ended when it takes too long, with what it started.
        let slow = gh(&dir, "sleep 30 &\nwait\necho '[]'");
        let began = Instant::now();
        assert_eq!(pull_request(&dir, &slow, "work", Duration::from_millis(300)), None);
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        // Not installed, or the folder is gone.
        assert_eq!(pull_request(&dir, &dir.join("bin/nothing"), "work", WAIT), None);
        let answers = gh(&dir, "echo '[]'");
        assert_eq!(pull_request(&dir.join("gone"), &answers, "work", WAIT), None);
    }
}

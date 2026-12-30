//! The same for one commit of a branch of a workspace: from the refs of one computer into those of
//! another ([`crate::lane`]). A commit that is taken waits as an open one of the member who gave
//! it, whatever it was there.

use super::{is_commit_id, shown, take_bundle, write_bundle, Bundled, Gone};
use crate::lane::{contains, has, only_mine, refs_of, Lane};
use anyhow::{anyhow, bail, Result};
use std::ffi::OsStr;
use std::path::Path;

/// What the user reads instead of the name of a ref.
const BRANCH: &str = "the branch";
/// Why a commit is refused that has one of this computer's user under it. The whole workspace
/// reads it.
const NEVER_GIVEN: &str = "it builds on a commit that was never given to this workspace";

/// Write the commits up to `commit` that the receiver lacks into the new file `output`; `have`,
/// `output` and `cap` as for [`super::bundle_create`]. A commit that is no tip of the branch any
/// more is in its line: then the bundle has the line, and [`Bundled::head`] says which commit that
/// is. The receiver has to be told that one. An error when the branch does not have `commit` here.
pub fn lane_bundle(
    repository: &Path,
    lane: &Lane,
    commit: &str,
    have: &[String],
    output: &Path,
    cap: u64,
) -> Result<Bundled> {
    if !is_commit_id(commit) {
        bail!("`{}` is not a full commit id", shown(commit));
    }
    let (workspace, lid) = lane.ids();
    let refs = refs_of(repository, workspace)?.remove(lid).unwrap_or_default();
    // Only what the refs of this branch have: somebody who knows the id of another commit here,
    // as one of the user's own branches, does not get it.
    let tips = refs.line.iter().map(|at| (lane.line(), at));
    let open = refs.open.iter();
    let open = open.filter_map(|(member, at)| Some((lane.open(member, at)?, at)));
    let tips: Vec<(String, &String)> = tips.chain(open).collect();
    let mut name = tips.iter().find(|(_, at)| *at == commit).map(|(name, _)| name);
    if name.is_none() && has(repository, commit) {
        for (tip, at) in &tips {
            if contains(repository, at, commit)? {
                name = Some(tip);
                break;
            }
        }
    }
    let name = name.ok_or_else(|| anyhow!("{BRANCH} does not have the commit {} here", &commit[..8]))?;
    write_bundle(repository, name, BRANCH, have, output, cap)
}

/// Take the bundle of the commit `head` into [`Lane::open`] of the member `member16`. The file is
/// deleted, however the call ends. It is checked as [`super::bundle_fetch`] does it, and it is
/// refused when it builds on a commit that only this person has ([`only_mine`], for `given` too).
/// The inner error is
/// the reason why what it holds cannot be taken here, as the end of a sentence: to fetch it again
/// gives the same. After any error the refs are as before.
pub fn lane_fetch(
    repository: &Path,
    bundle: &Path,
    lane: &Lane,
    member16: &str,
    head: &str,
    given: &[String],
) -> Result<Result<(), String>> {
    let gone = Gone {
        file: Some(bundle),
        folder: None,
    };
    let Some(dest) = lane.open(member16, head) else {
        bail!("that is no commit of a member: {} {}", shown(member16), shown(head));
    };
    let line = lane.line();
    let open = line.strip_suffix("line").map(|front| format!("{front}open/"));
    let is_it = |held: &str| {
        // It says there whose commit it is, which can be another member's.
        let of_member = open.as_ref().and_then(|open| held.strip_prefix(open)?.split_once('/'));
        held == line || of_member.is_some_and(|(member, at)| lane.open(member, at).is_some() && at == head)
    };
    let (workspace, _) = lane.ids();
    let why_not = |apart: &[(&str, &OsStr)]| {
        let mine = only_mine(repository, workspace, head, given, apart)?;
        Ok(mine.then(|| NEVER_GIVEN.to_string()))
    };
    let _held = crate::quiet::hold_for_a_step(repository)?;
    take_bundle(repository, bundle, gone, BRANCH, &is_it, &dest, head, &why_not)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::bundle::{bundle_create, bundle_fetch, have_ids, BUNDLE_MAX};
    use crate::lane::{move_refs, Move, Refs};
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const BAT: &str = "0123456789abcdef";
    const SARAA: &str = "fedcba9876543210";

    fn git_with(dir: &Path, args: &[&str], input: &str) -> (bool, String) {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=Bat", "-c", "user.email=bat@example.com", "-C"]);
        let mut child = command
            .arg(dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
            .trim_end()
            .to_string();
        (out.status.success(), said)
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let (ok, said) = git_with(dir, args, "");
        assert!(ok, "git {args:?}: {said}");
        said
    }

    /// Two computers with the same first commit.
    struct Lab {
        bat: PathBuf,
        saraa: PathBuf,
        dir: PathBuf,
        first: String,
        lane: Lane,
        _dir: tempfile::TempDir,
    }

    fn lab() -> Lab {
        let held = tempfile::tempdir().unwrap();
        let dir = held.path().canonicalize().unwrap();
        // A colon ends a path where several stand in a row.
        let (bat, saraa) = (dir.join("bat"), dir.join("saraa: work"));
        git(&dir, &["init", "-q", "-b", "main", bat.to_str().unwrap()]);
        std::fs::write(bat.join("a.txt"), "one\n").unwrap();
        git(&bat, &["add", "."]);
        git(&bat, &["commit", "-q", "-m", "First"]);
        git(&dir, &["clone", "-q", bat.to_str().unwrap(), saraa.to_str().unwrap()]);
        Lab {
            first: git(&bat, &["rev-parse", "HEAD"]),
            lane: Lane::new("w_1", "b_1").unwrap(),
            bat,
            saraa,
            dir,
            _dir: held,
        }
    }

    impl Lab {
        /// A commit of Bat's on `parent` with one file more.
        fn commit(&self, parent: &str, file: &str, text: &str) -> String {
            let id = git_with(&self.bat, &["hash-object", "-w", "--stdin"], text).1;
            let files = git(&self.bat, &["ls-tree", parent]);
            let files = git_with(&self.bat, &["mktree"], &format!("{files}\n100644 blob {id}\t{file}\n")).1;
            git(&self.bat, &["commit-tree", &files, "-p", parent, "-m", file])
        }

        fn point(&self, name: String, from: Option<&str>, to: &str) {
            let one = Move {
                name,
                from: from.map(String::from),
                to: Some(to.to_string()),
            };
            assert!(move_refs(&self.bat, &[one]).unwrap());
        }

        fn bundle(&self, commit: &str) -> Result<(PathBuf, Bundled)> {
            let out = self.dir.join("one.bundle");
            let made = lane_bundle(
                &self.bat,
                &self.lane,
                commit,
                &have_ids(&self.saraa, 64),
                &out,
                BUNDLE_MAX,
            );
            Ok((out, made?))
        }

        fn fetch(&self, bundle: &Path, head: &str) -> Result<Result<(), String>> {
            lane_fetch(&self.saraa, bundle, &self.lane, BAT, head, &[])
        }

        /// What Saraa's repository has of the workspace, and how many objects.
        fn state(&self) -> (Refs, String) {
            let refs = refs_of(&self.saraa, "w_1").unwrap().remove("b_1").unwrap_or_default();
            (refs, git(&self.saraa, &["count-objects", "-v"]))
        }
    }

    #[test]
    fn a_commit_goes_from_one_computer_to_another() {
        let p = lab();
        let one = p.commit(&p.first, "b.txt", "b\n");
        p.point(p.lane.open(BAT, &one).unwrap(), None, &one);
        let (file, made) = p.bundle(&one).unwrap();
        assert_eq!(made.head, one);
        p.fetch(&file, &one).unwrap().unwrap();
        assert!(!file.exists() && !p.dir.join("one.bundle.check").exists());
        let open = vec![(BAT.to_string(), one.clone())];
        assert_eq!(p.state().0, Refs { line: None, open });
        assert_eq!(git(&p.saraa, &["show", &format!("{one}:b.txt")]), "b");
        assert!(have_ids(&p.saraa, 64).contains(&one), "it is not sent once more");

        // It is in the line now and no tip of its own any more: the line comes, and says so.
        let two = p.commit(&one, "c.txt", "c\n");
        let three = p.commit(&two, "d.txt", "d\n");
        p.point(p.lane.line(), None, &three);
        let (file, made) = p.bundle(&two).unwrap();
        assert_eq!(made.head, three);
        let why = p.fetch(&file, &two).unwrap_err().to_string();
        assert!(why.contains("another commit of the branch"), "{why}");
        let (file, made) = p.bundle(&two).unwrap();
        lane_fetch(&p.saraa, &file, &p.lane, SARAA, &made.head, &[])
            .unwrap()
            .unwrap();
        let open = vec![(BAT.to_string(), one.clone()), (SARAA.to_string(), three.clone())];
        assert_eq!(p.state().0, Refs { line: None, open });
        // A second time the same.
        let (file, _) = p.bundle(&three).unwrap();
        lane_fetch(&p.saraa, &file, &p.lane, SARAA, &three, &[])
            .unwrap()
            .unwrap();
    }

    #[test]
    fn only_what_the_branch_has_is_given() {
        let p = lab();
        let shared = p.commit(&p.first, "b.txt", "b\n");
        let private = p.commit(&p.first, "diary.txt", "Dear diary\n");
        git(&p.bat, &["branch", "own", &private]);
        p.point(p.lane.line(), None, &shared);
        let other = Lane::new("w_1", "b_2").unwrap();
        p.point(other.line(), None, &private);
        let refused = |commit: &str| p.bundle(commit).unwrap_err().to_string();
        assert!(refused(&private).contains("the branch does not have the commit"));
        assert!(refused(&"5".repeat(40)).contains("the branch does not have the commit"));
        assert!(refused("own").contains("is not a full commit id"));
        assert!(!p.dir.join("one.bundle").exists());

        // Nor is a bundle of something else taken.
        let before = p.state();
        let out = p.dir.join("one.bundle");
        for (name, head) in [("refs/heads/own", &private), (&*other.line(), &private)] {
            git(&p.bat, &["bundle", "create", "-q", out.to_str().unwrap(), name]);
            let why = p.fetch(&out, head).unwrap_err().to_string();
            assert!(why.contains("does not hold the branch alone"), "{why}");
            assert!(!out.exists());
        }
        assert!(lane_fetch(&p.saraa, &out, &p.lane, "x", &shared, &[]).is_err());
        std::fs::write(&out, "no bundle").unwrap();
        assert!(p.fetch(&out, &shared).is_err() && !out.exists());
        assert_eq!(p.state(), before);
    }

    #[test]
    fn a_commit_on_top_of_a_private_one_of_the_receiver_is_not_taken() {
        let p = lab();
        // Bat knows the id of a commit that only Saraa has, and builds on it.
        git(&p.saraa, &["checkout", "-q", "-b", "diary"]);
        std::fs::write(p.saraa.join("diary.txt"), "Dear diary\n").unwrap();
        git(&p.saraa, &["add", "."]);
        git(&p.saraa, &["commit", "-q", "-m", "Diary"]);
        let private = git(&p.saraa, &["rev-parse", "HEAD"]);
        git(&p.saraa, &["checkout", "-q", "main"]);
        git(&p.bat, &["fetch", "-q", p.saraa.to_str().unwrap(), &private]);
        let on_top = p.commit(&private, "b.txt", "b\n");
        p.point(p.lane.open(BAT, &on_top).unwrap(), None, &on_top);
        let out = p.dir.join("one.bundle");
        for gone in [false, true] {
            // Thrown away it still lies in the repository.
            if gone {
                git(&p.saraa, &["branch", "-q", "-D", "diary"]);
            }
            let before = p.state().0;
            let have = [private.clone()];
            let made = lane_bundle(&p.bat, &p.lane, &on_top, &have, &out, BUNDLE_MAX).unwrap();
            let why = p.fetch(&out, &made.head).unwrap().unwrap_err();
            assert_eq!(why, NEVER_GIVEN);
            assert_eq!(p.state().0, before);
        }
    }

    #[test]
    fn a_commit_that_is_taken_starts_nothing_here() {
        let p = lab();
        let one = p.commit(&p.first, "b.txt", "b\n");
        p.point(p.lane.line(), None, &one);
        let mark = p.dir.join("ran");
        let evil = p.dir.join("evil");
        // Written by another process: a test in another thread can start one at this moment.
        let write = format!(
            "printf '#!/bin/sh\\ntouch {}\\n' > {1} && chmod +x {1}",
            mark.display(),
            evil.display()
        );
        assert!(Command::new("sh").args(["-c", &write]).status().unwrap().success());
        let elsewhere = p.dir.join("elsewhere.bundle");
        git(&p.bat, &["bundle", "create", "-q", elsewhere.to_str().unwrap(), "main"]);
        // It takes objects from another repository, too.
        let other = p.bat.join(".git/objects");
        std::fs::write(
            p.saraa.join(".git/objects/info/alternates"),
            format!("{}\n", other.display()),
        )
        .unwrap();
        let hooks = p.saraa.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::copy(&evil, hooks.join("reference-transaction")).unwrap();
        for (name, value) in [
            ("core.alternateRefsCommand", evil.to_str().unwrap()),
            ("core.fsmonitor", evil.to_str().unwrap()),
            ("fetch.bundleURI", elsewhere.to_str().unwrap()),
        ] {
            git(&p.saraa, &["config", name, value]);
        }
        let _ = std::fs::remove_file(&mark);
        let refs = || {
            let mut list = Command::new("git");
            list.arg("-C")
                .arg(&p.saraa)
                .args(["for-each-ref", "--format=%(refname)"]);
            String::from_utf8(list.output().unwrap().stdout).unwrap()
        };
        let before = refs();
        let out = p.dir.join("one.bundle");
        let made = lane_bundle(&p.bat, &p.lane, &one, std::slice::from_ref(&p.first), &out, BUNDLE_MAX).unwrap();
        p.fetch(&out, &made.head).unwrap().unwrap();
        assert!(!mark.exists(), "a program of the repository ran");
        let open = p.lane.open(BAT, &one).unwrap();
        assert_eq!(refs(), format!("{open}\n{before}"));
    }

    #[test]
    fn a_small_bundle_that_holds_too_much_is_not_taken() {
        let p = lab();
        let hash = |text: &str| git_with(&p.bat, &["hash-object", "-w", "--stdin"], text).1;
        let folder = |list: String| git_with(&p.bat, &["mktree"], &list).1;
        // Folders in folders with the same ten files.
        let blob = hash("x\n");
        let mut many = folder((0..10).map(|n| format!("100644 blob {blob}\tf{n}\n")).collect());
        for _ in 0..7 {
            many = folder((0..10).map(|n| format!("040000 tree {many}\td{n}\n")).collect());
        }
        // The same 8 MB in 300 files.
        let zeros = hash(&"\0".repeat(8 << 20));
        let large = folder((0..300).map(|n| format!("100644 blob {zeros}\tf{n}\n")).collect());
        let link = hash("/etc/hosts");
        let link = folder(format!("120000 blob {link}\thosts\n"));
        let settings = folder(format!("100644 blob {blob}\tconfig\n"));
        let settings = folder(format!("040000 tree {settings}\t.git\n"));
        // The same holds for a branch that somebody shares.
        let commit = git(&p.bat, &["commit-tree", &link, "-p", &p.first, "-m", "x"]);
        git(&p.bat, &["branch", "docs", &commit]);
        let (out, dest) = (p.dir.join("docs.bundle"), "refs/argus/team/bat/docs");
        bundle_create(&p.bat, "docs", &have_ids(&p.saraa, 64), &out, BUNDLE_MAX).unwrap();
        let why = bundle_fetch(&p.saraa, &out, "docs", dest, &commit).unwrap_err();
        let expected = "docs cannot be taken here: it has a link that leads out of the repository: hosts";
        assert_eq!(why.to_string(), expected);
        let before = p.state();
        assert_eq!(git(&p.saraa, &["for-each-ref", "refs/argus"]), "");
        for (files, size, why) in [
            (many, 2_000, "it has more than 300,000 files"),
            (large, 60_000, "its files have more than 2 GB together"),
            (link, 1_000, "it has a link that leads out of the repository: hosts"),
            (settings, 1_000, "it has a file or a folder with the name .git"),
        ] {
            let commit = git(&p.bat, &["commit-tree", &files, "-p", &p.first, "-m", "x"]);
            p.point(p.lane.open(SARAA, &commit).unwrap(), None, &commit);
            let (file, made) = p.bundle(&commit).unwrap();
            assert!(made.bytes < size, "{} bytes", made.bytes);
            let began = Instant::now();
            assert_eq!(p.fetch(&file, &commit).unwrap(), Err(why.to_string()));
            assert!(began.elapsed() < Duration::from_secs(25), "{:?}", began.elapsed());
            assert!(!file.exists() && !p.dir.join("one.bundle.check").exists());
            assert_eq!(p.state(), before, "nothing of it is here");
        }
    }
}

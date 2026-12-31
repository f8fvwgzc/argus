//! The commit after an agent's turn, in a process of its own: here the account has no name for
//! git, and its settings are a file that the environment names.
#![cfg(unix)]

use argus_projects::checkout::add_worktree;
use argus_projects::commit::{commit_all, Author, Committed};
use argus_projects::lane::Copy;
use argus_projects::ProjectInfo;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The settings of the account, without a name.
fn account() {
    static ACCOUNT: OnceLock<tempfile::TempDir> = OnceLock::new();
    ACCOUNT.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        // Signing is on, with a program that cannot do it.
        let settings = "[commit]\n\tgpgSign = true\n[gpg]\n\tprogram = false\n[init]\n\tdefaultBranch = main\n";
        std::fs::write(dir.path().join("gitconfig"), settings).unwrap();
        std::env::set_var("GIT_CONFIG_GLOBAL", dir.path().join("gitconfig"));
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        dir
    });
}

/// A repository of the user's and a worktree of it that Argus made.
struct Place {
    project: ProjectInfo,
    data: PathBuf,
    repo: PathBuf,
    tree: PathBuf,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

/// Git as somebody else runs it, and whether it went well.
fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
    let me = [
        "-c",
        "user.name=Saraa",
        "-c",
        "user.email=saraa@example.com",
        "-c",
        "commit.gpgSign=false",
    ];
    let out = Command::new("git")
        .args(me)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
        .trim_end()
        .to_string();
    (out.status.success(), said)
}

fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, said) = try_git(dir, args);
    assert!(ok, "git {args:?}: {said}");
    said
}

fn write(at: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// A program, written by another process: this one must not hold it open for writing while a
/// test in another thread starts one.
fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let write = "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod +x \"$2\"";
    let made = Command::new("sh").args(["-c", write, "sh", text]).arg(path).status();
    assert!(made.unwrap().success());
}

/// The worktree begins at a commit with `files`.
fn place(files: &[(&str, &str)]) -> Place {
    account();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (repo, data) = (root.join("cart-demo"), root.join("data"));
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    write(&repo.join("a.txt"), "one\n");
    for (file, text) in files {
        write(&repo.join(file), text);
    }
    git(&repo, &["add", "-f", "."]);
    git(&repo, &["commit", "-q", "-m", "First"]);
    let project = ProjectInfo {
        id: "p".into(),
        name: "cart-demo".into(),
        root: repo.clone(),
        git: true,
        default_branch: Some(("main".into(), "main".into())),
        worktrees: vec![repo.clone()],
    };
    let tree = add_worktree(&project, &data, "12", "Fix it", "").unwrap().path;
    Place {
        project,
        data,
        repo,
        tree,
        root,
        _dir: dir,
    }
}

fn bat() -> Author {
    Author {
        name: "Bat".into(),
        email: "bat@argus.invalid".into(),
        agent: false,
        always: false,
    }
}

impl Place {
    fn copy(&self, folder: &Path) -> Copy {
        Copy {
            path: folder.to_path_buf(),
            branch: "argus/12-fix-it".into(),
        }
    }

    fn try_commit_by(&self, folder: &Path, agent: bool) -> Result<Committed, String> {
        let author = Author { agent, ..bat() };
        let message = "  Fix the cart\n\nWith a reason.\n";
        commit_all(&self.project, &self.copy(folder), &self.data, message, &author).map_err(|e| format!("{e:#}"))
    }

    fn try_commit(&self, folder: &Path) -> Result<Committed, String> {
        self.try_commit_by(folder, false)
    }

    fn commit(&self) -> Committed {
        self.try_commit(&self.tree).unwrap()
    }

    fn refused(&self) -> String {
        let (head, index) = (git(&self.tree, &["rev-parse", "HEAD"]), self.index());
        let why = self.try_commit(&self.tree).unwrap_err();
        assert_eq!(git(&self.tree, &["rev-parse", "HEAD"]), head, "{why}");
        assert_eq!(self.index(), index, "the index has changed: {why}");
        why
    }

    /// What git has staged in the worktree.
    fn index(&self) -> String {
        git(&self.tree, &["ls-files", "--stage"])
    }

    fn write(&self, file: &str, text: impl AsRef<[u8]>) {
        write(&self.tree.join(file), text);
    }

    fn status(&self) -> String {
        git(&self.tree, &["status", "--porcelain", "--untracked-files=all"])
    }
}

fn left_out(done: &Committed) -> Vec<&str> {
    done.left_out.iter().map(|one| one.path.as_str()).collect()
}

#[test]
fn every_change_is_committed_as_the_agent_left_it() {
    let p = place(&[
        (".gitignore", "*.log\nnode_modules\n"),
        ("gone.txt", "x\n"),
        ("moved.txt", "y\ny\n"),
    ]);
    let first = git(&p.tree, &["rev-parse", "HEAD"]);
    // Whatever git could start for it leaves a mark.
    let mark = p.root.join("ran");
    let touch = format!("touch '{}'; cat >/dev/null; exit 1", mark.display());
    let hooks = [
        "pre-commit",
        "commit-msg",
        "prepare-commit-msg",
        "post-commit",
        "reference-transaction",
        "post-index-change",
    ];
    for hook in hooks {
        script(&p.repo.join(".git/hooks").join(hook), &touch);
    }
    script(&p.root.join("watch"), &touch);
    let watch = p.root.join("watch");
    git(&p.repo, &["config", "core.fsmonitor", watch.to_str().unwrap()]);
    git(&p.repo, &["config", "commit.template", "/nowhere"]);
    let _ = std::fs::remove_file(&mark);

    p.write("a.txt", "two\n");
    p.write("new/ü file.txt", "new\n");
    p.write("debug.log", "not for others\n");
    p.write("node_modules/x/index.js", "x\n");
    std::fs::remove_file(p.tree.join("gone.txt")).unwrap();
    std::fs::rename(p.tree.join("moved.txt"), p.tree.join("there.txt")).unwrap();
    script(&p.tree.join("run.sh"), "true");
    let done = p.commit();
    assert!(!mark.exists(), "git has started a program");
    assert_eq!((done.files, left_out(&done)), (6, vec![]));
    let head = git(&p.tree, &["rev-parse", "HEAD"]);
    assert_eq!(done.commit.as_deref(), Some(&*head));
    assert_eq!(git(&p.tree, &["rev-parse", "HEAD^"]), first);
    assert_eq!(git(&p.tree, &["branch", "--show-current"]), "argus/12-fix-it");
    let said = git(&p.tree, &["log", "-1", "--format=%an <%ae>|%cn <%ce>|%G?|%B"]);
    let bat = "Bat <bat@argus.invalid>";
    assert_eq!(said, format!("{bat}|{bat}|N|Fix the cart\n\nWith a reason."));
    let names = git(
        &p.tree,
        &["-c", "core.quotepath=false", "ls-tree", "-r", "--name-only", "HEAD"],
    );
    assert_eq!(names, ".gitignore\na.txt\nnew/ü file.txt\nrun.sh\nthere.txt");
    assert!(git(&p.tree, &["ls-tree", "HEAD", "run.sh"]).starts_with("100755 "));
    assert_eq!(p.status(), "", "the index is what was committed");
    assert_eq!(git(&p.repo, &["rev-parse", "main"]), first, "the user's branch stays");
    let log = git(&p.tree, &["reflog", "-1", "--format=%gs"]);
    assert_eq!(log, "commit: Fix the cart");

    // Then there is nothing more.
    let done = p.commit();
    assert_eq!(done, Committed::default());
    assert_eq!(git(&p.tree, &["rev-parse", "HEAD"]), head);
}

#[test]
fn what_should_not_get_to_others_is_left_out_and_told() {
    let p = place(&[
        (".env.local", "KEY=\n"),
        ("old.pem", "x\n"),
        ("assets/big.bin", "small\n"),
        (".npmrc", "a\n"),
    ]);
    p.write("a.txt", "two\n");
    p.write("web/.env", "KEY=1\n");
    p.write("web/.env.example", "KEY=\n");
    p.write("deploy.json", r#"{"type": "service_account", "private_key": "x"}"#);
    p.write("deploy", "-----BEGIN OPENSSH PRIVATE KEY-----\nx\n");
    p.write("video.bin", vec![7; (10 << 20) + 1]);
    p.write("fits.bin", vec![7; 10 << 20]);
    // Known to git, and changed.
    p.write(".env.local", "KEY=2\n");
    p.write("assets/big.bin", vec![7; (10 << 20) + 1]);
    // An agent has staged these by itself: a new one, one it wants to add, and one it changed
    // again after that.
    p.write("credentials.json", "{}\n");
    p.write("later.key", "x\n");
    git(&p.tree, &["add", "credentials.json"]);
    git(&p.tree, &["add", "-N", "later.key"]);
    p.write(".npmrc", "token=1\n");
    git(&p.tree, &["add", ".npmrc"]);
    p.write(".npmrc", "token=2\n");
    // That one is taken out of the repository, which gives nothing away.
    git(&p.tree, &["rm", "-q", "--cached", "old.pem"]);
    for nested in ["own", "empty"] {
        write(&p.tree.join(nested).join("x.txt"), "x\n");
        git(&p.tree.join(nested), &["init", "-q"]);
    }
    git(&p.tree.join("own"), &["add", "."]);
    git(&p.tree.join("own"), &["commit", "-q", "-m", "x"]);
    let link = |at: &str, to: &str| std::os::unix::fs::symlink(to, p.tree.join(at)).unwrap();
    link("passwords", "/etc/passwd");
    link("web/up", "../../elsewhere");
    link("web/a.txt", "../a.txt");

    let done = p.commit();
    let expected = [
        ".env.local",
        ".npmrc",
        "assets/big.bin",
        "credentials.json",
        "deploy",
        "deploy.json",
        "empty",
        "later.key",
        "old.pem",
        "own",
        "passwords",
        "video.bin",
        "web/.env",
        "web/up",
    ];
    assert_eq!(left_out(&done), expected);
    let why = |path: &str| &*done.left_out.iter().find(|one| one.path == path).unwrap().why;
    assert_eq!(why("web/.env"), "a file with this name often holds passwords or keys");
    assert_eq!(why("deploy"), "it holds a private key");
    assert_eq!(why("video.bin"), "it is larger than 10 MB");
    assert_eq!(why("own"), "it is a repository of its own");
    assert_eq!(why("web/up"), "it is a link that leads out of this folder");
    let changed = git(&p.tree, &["show", "--format=", "--name-status", "HEAD"]);
    assert_eq!(
        changed,
        "M\ta.txt\nA\tfits.bin\nD\told.pem\nA\tweb/.env.example\nA\tweb/a.txt"
    );
    assert_eq!(done.files, 5);
    // What was known before is as it was, and the index has none of the new ones.
    assert_eq!(git(&p.tree, &["show", "HEAD:.env.local"]), "KEY=");
    assert_eq!(git(&p.tree, &["show", "HEAD:.npmrc"]), "a");
    let left =
        " M .env.local\n M .npmrc\n M assets/big.bin\n?? credentials.json\n?? deploy\n?? deploy.json\n?? empty/\n\
                ?? later.key\n?? old.pem\n?? own/\n?? passwords\n?? video.bin\n?? web/.env\n?? web/up";
    assert_eq!(p.status(), left);
    assert_eq!(std::fs::read(p.tree.join(".npmrc")).unwrap(), b"token=2\n");

    // Only such files are left: there is nothing to commit, and they are told again.
    git(&p.tree, &["add", "credentials.json"]);
    let again = p.commit();
    assert_eq!((again.commit.clone(), again.files), (None, 0));
    assert_eq!(left_out(&again), expected);
    assert_eq!(p.status(), left, "nothing of them is staged");
}

#[test]
fn a_file_behind_a_program_of_the_repositorys_settings_is_left_out() {
    let p = place(&[
        (".gitattributes", "*.hidden filter=hide\n"),
        ("a.hidden", "1\n"),
        ("b.hidden", "1\n"),
    ]);
    let mark = p.root.join("ran");
    let hide = format!("touch '{}'; cat", mark.display());
    git(&p.repo, &["config", "filter.hide.clean", &hide]);
    p.write("a.hidden", "2\n");
    p.write("new.hidden", "2\n");
    p.write("a.txt", "two\n");
    // To take one out needs no program.
    std::fs::remove_file(p.tree.join("b.hidden")).unwrap();
    let done = p.commit();
    assert!(!mark.exists(), "the program ran");
    assert_eq!(left_out(&done), ["a.hidden", "new.hidden"]);
    assert!(done.left_out[0].why.contains("name a program for it"), "{done:?}");
    assert_eq!(done.files, 2);
    let names = git(&p.tree, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(names, ".gitattributes\na.hidden\na.txt");
    assert_eq!(git(&p.tree, &["show", "HEAD:a.hidden"]), "1");
}

#[test]
fn it_is_refused_where_a_commit_is_not_argus_s_to_make() {
    let p = place(&[]);
    p.write("a.txt", "two\n");
    // The user's own checkout, a folder in the worktree, a repository that lies in it, the
    // folder of all worktrees, and one that is not there.
    std::fs::create_dir(p.tree.join("sub")).unwrap();
    write(&p.tree.join("own/x.txt"), "x\n");
    git(&p.tree.join("own"), &["init", "-q", "-b", "x"]);
    write(&p.repo.join("a.txt"), "the user's\n");
    git(&p.repo, &["switch", "-q", "-c", "mine"]);
    for folder in [
        p.repo.clone(),
        p.tree.join("sub"),
        p.tree.join("own"),
        p.data.join("worktrees"),
        p.data.join("worktrees/nowhere"),
        p.root.clone(),
    ] {
        let why = p.try_commit(&folder).unwrap_err();
        assert!(why.ends_with("is not a worktree that Argus made"), "{why}");
    }
    // A folder there that says it is the user's checkout.
    let other = p.data.join("worktrees/cart-demo/other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(
        other.join(".git"),
        format!("gitdir: {}\n", p.repo.join(".git").display()),
    )
    .unwrap();
    assert_eq!(
        git(&other, &["branch", "--show-current"]),
        "mine",
        "git takes it for that"
    );
    let why = p.try_commit(&other).unwrap_err();
    assert!(why.ends_with("is not a worktree that Argus made"), "{why}");
    // Or another worktree.
    let entry = git(&p.tree, &["rev-parse", "--absolute-git-dir"]);
    std::fs::write(other.join(".git"), format!("gitdir: {entry}\n")).unwrap();
    let why = p.try_commit(&other).unwrap_err();
    assert!(why.ends_with("is not a worktree that Argus made"), "{why}");
    assert_eq!(git(&p.repo, &["status", "--porcelain"]), " M a.txt");
    std::fs::remove_dir_all(p.tree.join("own")).unwrap();

    for message in ["", " \n", "a\0b"] {
        let why = commit_all(&p.project, &p.copy(&p.tree), &p.data, message, &bat());
        let why = why.unwrap_err().to_string();
        assert!(why.contains("needs a message"), "{why}");
    }
    let head = git(&p.tree, &["rev-parse", "HEAD"]);
    git(&p.tree, &["checkout", "-q", "--detach"]);
    assert!(p.refused().contains("is on no branch"), "{}", p.refused());
    git(&p.tree, &["switch", "-q", "main"]);
    assert_eq!(
        p.refused(),
        "main is the default branch, and Argus commits nothing to it by itself"
    );
    git(&p.tree, &["switch", "-q", "-c", "else"]);
    assert_eq!(
        p.refused(),
        "another branch is checked out in this copy (else), so Argus commits nothing in it"
    );
    // Whatever the default branch is called.
    git(&p.tree, &["switch", "-q", "argus/12-fix-it"]);
    let there = ["update-ref", "refs/remotes/origin/argus/12-fix-it", &head];
    git(&p.repo, &there);
    let default = [
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/argus/12-fix-it",
    ];
    git(&p.repo, &default);
    assert!(
        p.refused().contains("argus/12-fix-it is the default branch"),
        "{}",
        p.refused()
    );
    git(&p.repo, &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"]);
    git(&p.repo, &["update-ref", "-d", "refs/remotes/origin/argus/12-fix-it"]);

    // Programs of the repository's settings that no setting turns off.
    for (setting, name) in [
        ("hook.lint.command", "hook.lint"),
        ("merge.mine.driver", "merge.mine.driver"),
    ] {
        git(&p.repo, &["config", setting, "touch ran"]);
        let why = p.refused();
        assert!(
            why.contains(&format!("({name})")) && why.contains("Argus starts none"),
            "{why}"
        );
        git(&p.repo, &["config", "--unset", setting]);
    }

    // In the middle of a merge, with a conflict and when that is settled.
    git(&p.tree, &["commit", "-q", "-a", "-m", "Two"]);
    git(&p.tree, &["branch", "other", &head]);
    let other = p.root.join("elsewhere");
    git(&p.repo, &["worktree", "add", "-q", other.to_str().unwrap(), "other"]);
    write(&other.join("a.txt"), "three\n");
    git(&other, &["commit", "-q", "-a", "-m", "Three"]);
    assert!(!try_git(&p.tree, &["merge", "other"]).0);
    assert!(p.refused().contains("a merge is not finished"), "{}", p.refused());
    p.write("a.txt", "both\n");
    git(&p.tree, &["add", "a.txt"]);
    assert!(p.refused().contains("a merge is not finished"), "{}", p.refused());
    git(&p.tree, &["commit", "-q", "-m", "Merged"]);
    p.write("a.txt", "more\n");
    assert_eq!(p.commit().files, 1);
}

#[test]
fn a_commit_that_does_not_work_out_leaves_everything_as_it_was() {
    let p = place(&[(".npmrc", "a\n")]);
    p.write("a.txt", "two\n");
    p.write("new.txt", "new\n");
    p.write(".npmrc", "b\n");
    git(&p.tree, &["add", ".npmrc", "new.txt"]);
    p.write("new.txt", "newer\n");
    // Another git is about to move the branch.
    let held = p.repo.join(".git/refs/heads/argus/12-fix-it.lock");
    std::fs::write(&held, "").unwrap();
    let entry = PathBuf::from(git(&p.tree, &["rev-parse", "--absolute-git-dir"]));
    let index = || {
        (
            std::fs::read(entry.join("index")).unwrap(),
            entry.join("index").metadata().unwrap().modified().unwrap(),
        )
    };
    let before = index();
    // A moment later, as git goes by the time of the index.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let why = p.try_commit(&p.tree).unwrap_err();
    assert!(
        why.starts_with("nothing was committed: ") && why.contains("update-ref"),
        "{why}"
    );
    assert!(index() == before, "the index is not what it was");
    assert_eq!(p.status(), "M  .npmrc\n M a.txt\nAM new.txt");
    std::fs::remove_file(&held).unwrap();
    // Another git writes the index.
    std::fs::write(entry.join("index.lock"), "").unwrap();
    let why = p.refused();
    assert!(why.contains("index.lock"), "{why}");
    assert!(entry.join("index.lock").exists(), "the lock is the other one's");
    std::fs::remove_file(entry.join("index.lock")).unwrap();
    // A file that cannot be read.
    use std::os::unix::fs::PermissionsExt;
    let mode = |mode: u32| std::fs::set_permissions(p.tree.join("new.txt"), std::fs::Permissions::from_mode(mode));
    mode(0o000).unwrap();
    let why = p.refused();
    assert!(why.contains("new.txt"), "{why}");
    mode(0o644).unwrap();
    let done = p.commit();
    assert_eq!((done.files, left_out(&done)), (2, vec![".npmrc"]));
}

#[test]
fn an_agent_does_not_change_how_agents_work_here() {
    let files = [
        (".claude/settings.json", "{}\n"),
        ("web/.mcp.json", "{}\n"),
        (".codex/config.toml", "a = 1\n"),
    ];
    let p = place(&files);
    let change = || {
        p.write(
            "a.txt",
            format!("{}x\n", std::fs::read_to_string(p.tree.join("a.txt")).unwrap()),
        );
        p.write(".claude/settings.json", "{ \"hooks\": {} }\n");
        p.write("web/.mcp.json", "{ \"x\": 1 }\n");
        p.write("api/.Codex/config.toml", "a = 2\n");
        p.write(".claude/hooks/start.sh", "echo\n");
        std::fs::remove_file(p.tree.join(".codex/config.toml")).unwrap();
    };
    change();
    git(&p.tree, &["add", "web/.mcp.json"]);
    let done = p.try_commit_by(&p.tree, true).unwrap();
    let expected = [
        ".claude/hooks/start.sh",
        ".claude/settings.json",
        ".codex/config.toml",
        "api/.Codex/config.toml",
        "web/.mcp.json",
    ];
    assert_eq!((done.files, left_out(&done)), (1, expected.to_vec()));
    assert!(done.left_out[0].why.starts_with("it says how agents work here"));
    // They lie there as before, and a person can commit them.
    assert_eq!(p.status().lines().count(), 5);
    assert_eq!((p.commit().files, p.status()), (5, String::new()));
}

#[test]
fn a_file_of_another_place_is_not_committed() {
    use std::os::unix::fs::symlink;
    let p = place(&[("docs/plan.md", "ours\n"), ("keep/x.md", "x\n")]);
    let private = p.root.join("private");
    write(&private.join("plan.md"), "Nobody may know.\n");
    write(&private.join("new.md"), "Nobody may know.\n");
    // A folder of the branch is a link to another one now.
    std::fs::remove_dir_all(p.tree.join("docs")).unwrap();
    symlink(&private, p.tree.join("docs")).unwrap();
    symlink(private.join("new.md"), p.tree.join("notes.md")).unwrap();
    p.write("a.txt", "two\n");
    let done = p.commit();
    assert_eq!(left_out(&done), ["docs", "notes.md"]);
    assert_eq!(
        git(&p.tree, &["ls-tree", "-r", "--name-only", "HEAD"]),
        "a.txt\nkeep/x.md"
    );
    let said = git(&p.tree, &["log", "-p", "--format=", "HEAD~1.."]);
    assert!(!said.contains("Nobody may know"), "{said}");
}

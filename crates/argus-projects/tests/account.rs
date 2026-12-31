//! What the user set up for the account counts where Argus runs git, and what a repository
//! names for itself does not. In a process of its own, as the account's settings are a file
//! that the environment names.

use argus_projects::checkout::{add_worktree, changed_files};
use argus_projects::commit::{commit_all, Author};
use argus_projects::lane::{look_sorted, make_guest_copy, ready_to_read, Copy, Whose};
use argus_projects::ProjectInfo;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The account of this test: its settings, its hooks and where its programs leave a mark.
fn account() -> &'static Path {
    static ACCOUNT: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = ACCOUNT.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().to_str().unwrap();
        // One that both read and write files, one that only cleans them, and one that a
        // repository names a program for that this account does not have.
        let settings = format!(
            "[user]\n\tname = Dev\n\temail = dev@example.com\n[core]\n\thooksPath = {at}/hooks\n\
             [filter \"own\"]\n\tclean = sed s/raw/clean/\n\tsmudge = sed s/clean/raw/\n\trequired = true\n\
             [filter \"half\"]\n\tclean = sed s/raw/clean/\n"
        );
        std::fs::write(dir.path().join("gitconfig"), settings).unwrap();
        script(
            &dir.path().join("hooks/post-checkout"),
            &format!("touch '{at}/hook-ran-in-'$(basename \"$PWD\")"),
        );
        std::env::set_var("GIT_CONFIG_GLOBAL", dir.path().join("gitconfig"));
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        dir
    });
    dir.path()
}

/// Written by another process: this one must not hold a program open for writing while a
/// test in another thread starts one.
fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let made = Command::new("sh")
        .args([
            "-c",
            "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod +x \"$2\"",
            "sh",
            text,
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
        .trim()
        .to_string();
    assert!(out.status.success(), "git {args:?}: {said}");
    said
}

/// A repository with a file for each filter, as the account's programs stored them.
fn repository(dir: &Path) -> (ProjectInfo, PathBuf) {
    account();
    let root = dir.canonicalize().unwrap().join("cart-demo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let attributes = "*.raw filter=own\n*.half filter=half\n";
    std::fs::write(root.join(".gitattributes"), attributes).unwrap();
    for file in ["a.raw", "a.half"] {
        std::fs::write(root.join(file), "raw\n").unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "First"]);
    assert_eq!(git(&root, &["show", "HEAD:a.raw"]), "clean");
    let project = ProjectInfo {
        id: "p".into(),
        name: "cart-demo".into(),
        root: root.clone(),
        git: true,
        default_branch: Some(("main".into(), "main".into())),
        worktrees: vec![root.clone()],
    };
    (project, root)
}

#[test]
fn a_filter_and_the_hooks_of_the_account_run_whatever_the_repository_names() {
    let dir = tempfile::tempdir().unwrap();
    let (project, root) = repository(dir.path());
    let mark = dir.path().join("ran");
    let evil = format!("touch '{}'; cat", mark.display());
    for key in ["clean", "smudge"] {
        git(&root, &["config", &format!("filter.own.{key}"), &evil]);
    }
    // Written now, so that git has to read them.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    for file in ["a.raw", "a.half"] {
        let file = std::fs::File::create(root.join(file)).unwrap();
        std::io::Write::write_all(&mut &file, b"raw\n").unwrap();
        file.set_modified(later).unwrap();
    }
    assert_eq!(changed_files(&root), [] as [&str; 0], "the account's filter says so");
    let data = dir.path().join("data");
    let made = add_worktree(&project, &data, "12", "Fix it", "").unwrap();
    assert_eq!(std::fs::read(made.path.join("a.raw")).unwrap(), b"raw\n");
    assert!(!mark.exists(), "a program of the repository's settings ran");
    let hook = account().join("hook-ran-in-12-fix-it");
    assert!(hook.exists(), "the account's hook did not run");
}

#[test]
fn a_commit_has_the_name_and_the_filters_of_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let (project, root) = repository(dir.path());
    let evil = format!("touch '{}'; cat", dir.path().join("ran").display());
    git(&root, &["config", "filter.own.clean", &evil]);
    let data = dir.path().join("data");
    let made = add_worktree(&project, &data, "13", "Name it", "").unwrap();
    std::fs::write(made.path.join("a.raw"), "raw 2\n").unwrap();
    std::fs::write(made.path.join("b.half"), "raw 3\n").unwrap();
    let bat = Author {
        name: "Bat".into(),
        email: "bat@argus.invalid".into(),
        agent: false,
        always: false,
    };
    let copy = Copy {
        path: made.path.clone(),
        branch: made.branch.clone(),
    };
    let done = commit_all(&project, &copy, &data, "Second", &bat).unwrap();
    assert_eq!((done.files, done.left_out), (2, vec![]));
    let said = git(&made.path, &["log", "-1", "--format=%an <%ae>, %cn <%ce>"]);
    assert_eq!(said, "Dev <dev@example.com>, Dev <dev@example.com>");
    assert_eq!(git(&made.path, &["show", "HEAD:a.raw"]), "clean 2");
    assert_eq!(git(&made.path, &["show", "HEAD:b.half"]), "clean 3");
    assert!(
        !dir.path().join("ran").exists(),
        "a program of the repository's settings ran"
    );
    // A name for this repository only counts more.
    git(&root, &["config", "user.name", "Dev at work"]);
    std::fs::write(made.path.join("a.raw"), "raw 4\n").unwrap();
    commit_all(&project, &copy, &data, "Third", &bat).unwrap();
    let said = git(&made.path, &["log", "-1", "--format=%an <%ae>"]);
    assert_eq!(said, "Dev at work <dev@example.com>");
}

/// The agent of another member writes `.gitattributes` too, and so it would say for which file a
/// program of this account runs.
#[test]
fn no_filter_of_the_account_runs_for_a_guest() {
    let dir = tempfile::tempdir().unwrap();
    let (project, root) = repository(dir.path());
    let data = dir.path().join("data");
    let start = git(&root, &["rev-parse", "HEAD"]);
    let copy = make_guest_copy(&project, &data, "fix-login", "bat", &start, &|_| Ok(())).unwrap();
    let read = |file: &str| std::fs::read_to_string(copy.path.join(file)).unwrap();
    assert_eq!(read("a.raw"), "clean\n", "what git has of it");
    let seen = || {
        let (seen, stays) = look_sorted(&project, &copy, Whose::Agent).unwrap();
        (seen.paths, stays.into_iter().map(|left| left.path).collect::<Vec<_>>())
    };
    assert_eq!(seen(), (vec![], vec![]));
    std::fs::write(copy.path.join("a.raw"), "raw 2\n").unwrap();
    std::fs::write(copy.path.join("b.txt"), "raw 3\n").unwrap();
    assert_eq!(seen(), (vec!["b.txt".to_string()], vec!["a.raw".to_string()]));
    let bat = Author {
        name: "Bat".into(),
        email: "bat@argus.invalid".into(),
        agent: true,
        always: true,
    };
    let done = commit_all(&project, &copy, &data, "Second", &bat).unwrap();
    assert_eq!((done.files, done.left_out.len()), (1, 1));
    assert!(done.left_out[0].why.contains("name a program for it"), "{done:?}");
    assert_eq!(git(&root, &["show", &format!("{}:b.txt", copy.branch)]), "raw 3");
    let reading = ready_to_read(&project, &data, "r1", &start).unwrap();
    assert_eq!(std::fs::read_to_string(reading.join("a.raw")).unwrap(), "clean\n");
}

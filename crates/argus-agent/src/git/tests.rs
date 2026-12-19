use super::*;
use crate::tests::support::{git, repository};

#[test]
fn paths_stay_inside() {
    assert_eq!(clean_path("./src//a.rs").unwrap(), "src/a.rs");
    assert_eq!(clean_path("-rf").unwrap(), "-rf");
    for bad in [
        "",
        "/etc/passwd",
        "../x",
        "a/../../x",
        "~/.ssh/id",
        ".git/config",
        "a/.GIT/x",
        "a\0b",
        "a\nb",
        "a\\b",
        ".",
    ] {
        assert!(clean_path(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn names_that_are_not_names() {
    for good in ["main", "feat/x-1", "v1.2.3", "0123abcd", "user@host"] {
        assert!(is_ref_name(good), "{good}");
    }
    for bad in [
        "", "-x", "--all", "a..b", "a b", "HEAD~1", "a^", "a:b", "a@{1}", "a*", "a\nb", "/a", "a/", "../x",
    ] {
        assert!(!is_ref_name(bad), "{bad:?}");
    }
}

#[test]
fn diff_lines_are_numbered_by_the_hunk_counts() {
    let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@ fn\n a\n--- old comment\n+B\n c\n\\ No newline at end of file\n@@ -9 +9,0 @@\n-z\n";
    assert_eq!(
        parse_diff(text),
        vec![
            DiffLine::Hunk("@@ -1,3 +1,3 @@ fn".into()),
            DiffLine::Same(1, 1, "a".into()),
            DiffLine::Removed(2, "-- old comment".into()),
            DiffLine::Added(2, "B".into()),
            DiffLine::Same(3, 3, "c".into()),
            DiffLine::Hunk("@@ -9 +9,0 @@".into()),
            DiffLine::Removed(9, "z".into()),
        ]
    );
}

#[test]
fn changes_join_names_and_counts() {
    let changes = parse_changes(
        "M\0src/a.rs\0R090\0old.rs\0new.rs\0A\0logo.png\0D\0Cargo.lock\0",
        "4\t1\tsrc/a.rs\x002\t0\t\x00old.rs\x00new.rs\x00-\t-\tlogo.png\x000\t9\tCargo.lock\x00",
    );
    assert_eq!(changes.len(), 4);
    assert_eq!((changes[0].additions, changes[0].deletions), (4, 1));
    assert_eq!(changes[1].old_path.as_deref(), Some("old.rs"));
    assert_eq!((changes[1].status, changes[1].additions), ('R', 2));
    assert!(changes[2].binary);
    assert!(generated_name("web/dist/app.js") && generated_name("Cargo.lock") && !generated_name("build.rs"));
}

#[cfg(unix)]
#[test]
fn nothing_of_the_repository_runs_and_no_name_is_an_option() {
    let dir = repository(&[("a.txt", "one\ntwo\n"), (".gitattributes", "*.txt diff=evil\n")]);
    let root = dir.path();
    let mark = root.join("ran");
    let touch = format!("sh -c 'touch {}; cat \"$1\"' x", mark.display());
    git(root, &["config", "diff.evil.textconv", &touch]);
    git(root, &["config", "diff.evil.command", &touch]);
    git(root, &["config", "core.fsmonitor", &touch]);
    let base = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("a.txt"), "one\nTWO\n").unwrap();
    git(root, &["-c", "core.fsmonitor=false", "commit", "-qam", "two"]);
    let repo = Repo::new(root, Cancel::default());
    let head = repo.resolve("main").unwrap();
    let changes = repo.changes(&base, &head).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(repo.diff(&base, &head, &changes[0], 3).unwrap().len(), 4);
    assert_eq!(repo.grep(&head, "TWO", false, false, None).unwrap(), ["a.txt:2|TWO"]);
    assert_eq!(
        repo.grep(&head, "--open-files-in-pager=x", false, false, None)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(repo.log(&head, Some("a.txt"), 5).unwrap().len(), 2);
    assert_eq!(repo.blame(&head, "a.txt", 1, 2).unwrap().len(), 2);
    // An index is written for the snapshot, which would call this hook.
    let hook = root.join(".git/hooks/post-index-change");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", mark.display())).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(root.join("a.txt"), "one\nthree\n").unwrap();
    assert!(repo.snapshot().unwrap().is_some());
    assert!(!mark.exists(), "a program of the repository ran");
    for bad in ["--all", "-h", "main --all", "HEAD..main", "nothing"] {
        assert!(repo.resolve(bad).is_err(), "{bad}");
    }
    assert!(repo.fetch("--upload-pack=touch x").is_err());
}

#[cfg(unix)]
#[test]
fn links_are_shown_and_not_followed() {
    let dir = repository(&[("a.txt", "x\n")]);
    let root = dir.path();
    std::os::unix::fs::symlink("/etc/passwd", root.join("link")).unwrap();
    std::fs::write(root.join("blob"), b"a\0b").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "link"]);
    let repo = Repo::new(root, Cancel::default());
    let head = repo.resolve("main").unwrap();
    assert_eq!(
        repo.entry(&head, "link").unwrap(),
        Some(Entry::Link("/etc/passwd".into()))
    );
    assert_eq!(repo.entry(&head, "blob").unwrap(), Some(Entry::Binary(3)));
    assert_eq!(repo.entry(&head, "link/x").unwrap(), None);
    assert_eq!(repo.entry(&head, "nothing").unwrap(), None);
    // A file that is not committed is not there.
    std::fs::write(root.join("secret.env"), "x").unwrap();
    assert_eq!(repo.entry(&head, "secret.env").unwrap(), None);
}

#[test]
fn a_change_cannot_mark_its_own_files_as_generated() {
    let dir = repository(&[
        ("a.rs", "fn a() {}\n"),
        ("gen.rs", "x\n"),
        (".gitattributes", "gen.rs linguist-generated\n"),
    ]);
    let root = dir.path();
    let base = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("a.rs"), "fn a() { evil() }\n").unwrap();
    std::fs::write(root.join("gen.rs"), "y\n").unwrap();
    std::fs::write(root.join(".gitattributes"), "* linguist-generated\n").unwrap();
    git(root, &["commit", "-qam", "hide"]);
    let repo = Repo::new(root, Cancel::default());
    let changes = repo.changes(&base, &repo.resolve("main").unwrap()).unwrap();
    let generated: Vec<&str> = changes
        .iter()
        .filter(|c| c.generated)
        .map(|c| c.path.as_str())
        .collect();
    assert_eq!(generated, ["gen.rs"]);
}

#[test]
fn a_submodule_is_shown_by_its_commit_and_nothing_of_it_runs() {
    let other = repository(&[("s.txt", "one\n")]);
    let dir = repository(&[("a.txt", "x\n")]);
    let root = dir.path();
    let from = other.path().to_str().unwrap();
    git(root, &["submodule", "--quiet", "add", from, "sub"]);
    // The change hides its own submodule, and the settings show what is in it.
    let hide = ["config", "-f", ".gitmodules", "submodule.sub.ignore", "all"];
    git(root, &hide);
    git(root, &["config", "diff.submodule", "diff"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "sub"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    let sub = root.join("sub");
    std::fs::write(sub.join("s.txt"), "two\n").unwrap();
    git(&sub, &["commit", "-qam", "two"]);
    git(root, &["update-index", "sub"]);
    git(root, &["commit", "-qm", "newer"]);
    let mark = root.join("ran");
    let touch = format!("sh -c 'touch {}' x", mark.display());
    git(&sub, &["config", "diff.evil.command", &touch]);
    std::fs::write(root.join(".git/modules/sub/info/attributes"), "*.txt diff=evil\n").unwrap();

    let repo = Repo::new(root, Cancel::default());
    let head = repo.resolve("main").unwrap();
    let changes = repo.changes(&base, &head).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "sub");
    let diff = repo.diff(&base, &head, &changes[0], 3).unwrap();
    assert!(
        matches!(&diff[2], DiffLine::Added(1, line) if line.starts_with("Subproject commit ")),
        "{diff:?}"
    );
    assert!(!mark.exists(), "a driver of the submodule ran");
}

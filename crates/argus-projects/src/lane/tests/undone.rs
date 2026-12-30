//! What an undo and the end of a conflict do where a file became a folder, or a folder a file.

use super::super::undo::undo;
use super::*;

fn kept(p: &Lab, file: &str) -> String {
    try_git(&p.root, &["show", &format!("refs/argus/undone/fix-agent:{file}")], &[]).1
}

#[test]
fn a_file_that_became_a_folder_comes_back() {
    let p = lab(&[("foo", "file\n"), ("bar/x.txt", "x\n"), (".gitignore", "*.log\n")]);
    let copy = p.copy("fix", Whose::Agent, &p.start);
    let at = |name: &str| copy.path.join(name);
    let changes = || {
        std::fs::remove_file(at("foo")).unwrap();
        write(&at("foo/one.txt"), "1\n");
        std::fs::remove_dir_all(at("bar")).unwrap();
        write(&at("bar"), "now a file\n");
    };
    changes();
    assert_eq!(undo(&p.project, &copy, false).unwrap(), [""; 0]);
    let is_as_before = || {
        assert_eq!(git(&copy.path, &["status", "--porcelain", "--ignored"]), "");
        assert_eq!(
            (read(&at("foo")), read(&at("bar/x.txt"))),
            ("file\n".into(), "x\n".into())
        );
    };
    is_as_before();
    assert_eq!(
        (kept(&p, "foo/one.txt"), kept(&p, "bar")),
        ("1".into(), "now a file".into())
    );

    // Nothing has what lies there and is never kept: git would take it away for the file.
    changes();
    write(&at("foo/debug.log"), "only here\n");
    write(&at("foo/.env"), "KEY=1\n");
    let before = git(
        &copy.path,
        &["status", "--porcelain", "--ignored", "--untracked-files=all"],
    );
    let why = undo(&p.project, &copy, false).unwrap_err().to_string();
    assert!(why.ends_with("first: foo/.env, foo/debug.log"), "{why}");
    assert_eq!(
        git(
            &copy.path,
            &["status", "--porcelain", "--ignored", "--untracked-files=all"]
        ),
        before
    );
    for name in ["foo/debug.log", "foo/.env"] {
        std::fs::remove_file(at(name)).unwrap();
    }
    // The same for a file in the place of a folder.
    let ignored = p.dir.join("ignored");
    write(&ignored, "/bar\n");
    git(&copy.path, &["config", "core.excludesFile", ignored.to_str().unwrap()]);
    write(&at("bar"), "only here\n");
    let why = undo(&p.project, &copy, false).unwrap_err().to_string();
    assert!(why.ends_with("first: bar"), "{why}");
    assert_eq!(read(&at("bar")), "only here\n");
    std::fs::remove_file(at("bar")).unwrap();
    undo(&p.project, &copy, false).unwrap();
    is_as_before();
}

#[test]
fn an_undo_that_gives_up_nothing_keeps_what_was_given_up_before() {
    let p = lab(&[]);
    let copy = p.copy("fix", Whose::Agent, &p.start);
    write(&copy.path.join("work.txt"), "an hour of work\n");
    undo(&p.project, &copy, false).unwrap();
    // A second click, and one when only a file is there that stays.
    undo(&p.project, &copy, false).unwrap();
    write(&copy.path.join(".env"), "KEY=1\n");
    assert_eq!(undo(&p.project, &copy, false).unwrap(), [".env"]);
    assert_eq!(kept(&p, "work.txt"), "an hour of work");
    // The caller gives commits up after this one.
    undo(&p.project, &copy, true).unwrap();
    assert_eq!(git(&p.root, &["rev-parse", "refs/argus/undone/fix-agent^"]), p.start);
}

#[test]
fn a_conflict_is_given_up_also_where_a_file_became_a_folder() {
    let p = lab(&[
        ("foo", "file\nof\nthe\nteam\n"),
        ("old", "old\n"),
        (".gitignore", "*.log\n"),
    ]);
    // `foo` is in the conflict, and `old` beside it.
    let team = [
        ("a.txt", Some("team\n")),
        ("foo", None),
        ("foo/one.txt", Some("1\n")),
        ("old", None),
        ("old/new.txt", Some("new\n")),
    ];
    let line = p.on(&p.start, &team);
    let mine = "file\nof\nMINE\nteam\n";
    let mine_is = p.on(&p.start, &[("a.txt", Some("mine\n")), ("foo", Some(mine))]);
    let copy = p.copy("x", Whose::Own, &mine_is);
    let settling = p.start_settling(&copy, &line, &mine_is);
    assert!(copy.path.join("foo/one.txt").exists() && copy.path.join("old/new.txt").exists());
    let stop = || settle_stop(&p.project, &copy, &settling).map_err(|e| e.to_string());
    // Git ignores this one, and would take it away with the folder.
    write(&copy.path.join("old/debug.log"), "only here\n");
    let lost = "changes that are not committed would be lost: old/debug.log";
    assert_eq!(stop(), Err(lost.to_string()));
    assert_eq!(read(&copy.path.join("old/debug.log")), "only here\n");
    std::fs::remove_file(copy.path.join("old/debug.log")).unwrap();
    stop().unwrap();
    assert_eq!(git(&copy.path, &["status", "--porcelain", "--ignored"]), "");
    assert_eq!(
        (read(&copy.path.join("foo")), read(&copy.path.join("old"))),
        (mine.into(), "old\n".into())
    );
    assert_eq!(p.head(&copy), mine_is);
}

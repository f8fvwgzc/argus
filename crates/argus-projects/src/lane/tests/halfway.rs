//! Git stops in the middle of a step: a folder cannot be written, the disk is full, the computer
//! goes off.

use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

fn allow(folder: &Path, mode: u32) {
    std::fs::set_permissions(folder, PermissionsExt::from_mode(mode)).unwrap();
}

/// Where git notes for itself what belongs to the copy.
fn entry(copy: &Copy) -> PathBuf {
    PathBuf::from(git(&copy.path, &["rev-parse", "--absolute-git-dir"]))
}

#[test]
fn a_step_that_git_cannot_finish_leaves_the_copy_as_it_was() {
    let p = lab(&[("old.txt", "old\n"), ("sub/b.txt", "b\n"), ("z.txt", "z\n")]);
    let line = p.on(
        &p.start,
        &[
            ("a.txt", Some("one\ntwo\n")),
            ("new/deep/n.txt", Some("new\n")),
            ("old.txt", None),
            ("sub/b.txt", Some("b of the team\n")),
        ],
    );
    let copy = p.copy("x", Whose::Own, &p.start);
    write(&copy.path.join("z.txt"), "z, not sent\n");
    allow(&copy.path.join("sub"), 0o555);
    let why = p.stays(&copy, &line);
    assert!(why.contains("sub/b.txt"), "{why}");
    assert_eq!(read(&copy.path.join("a.txt")), "one\ntwo\nthree\nfour\nfive\n");
    assert!(copy.path.join("old.txt").exists() && !copy.path.join("new").exists());
    // The next time there is nothing in the way.
    allow(&copy.path.join("sub"), 0o755);
    assert_eq!(p.forward(&copy, &line), Forward::Moved);
    assert_eq!(read(&copy.path.join("sub/b.txt")), "b of the team\n");
    assert_eq!(read(&copy.path.join("z.txt")), "z, not sent\n");
    assert!(!entry(&copy).join("argus-forward").exists());
}

#[test]
fn of_a_step_that_stopped_only_the_writing_of_git_is_taken_back() {
    let old = [
        "whole.txt",
        "part.txt",
        "empty.txt",
        "gone.txt",
        "mine.txt",
        "kept.txt",
        "run.sh",
        "to/dir.txt",
        "file",
    ];
    let texts: Vec<(&str, &str)> = old.iter().map(|name| (*name, "first\nsecond\n")).collect();
    let p = lab(&texts);
    let start = p.on(&p.start, &[("link", Some("-> whole.txt"))]);
    let to = "first\nof the team\n";
    let line = p.on(
        &start,
        &[
            ("whole.txt", Some(to)),
            ("part.txt", Some(to)),
            ("empty.txt", Some(to)),
            ("mine.txt", Some(to)),
            ("gone.txt", None),
            ("kept.txt", None),
            ("link", Some("-> part.txt")),
            ("new/deep/one.txt", Some(to)),
            ("theirs.txt", Some(to)),
            // A folder in the place of a file, and a file in the place of a folder.
            ("file", None),
            ("file/one.txt", Some(to)),
            ("to/dir.txt", None),
            ("to", Some(to)),
        ],
    );
    let copy = p.copy("x", Whose::Own, &start);
    let at = |name: &str| copy.path.join(name);
    let remove = |name: &str| std::fs::remove_file(at(name)).unwrap();
    // As git leaves it, and the computer goes off.
    std::fs::write(entry(&copy).join("argus-forward"), format!("{start} {line}\n")).unwrap();
    write(&at("whole.txt"), to);
    write(&at("part.txt"), "first\nof th");
    write(&at("empty.txt"), "");
    ["gone.txt", "link", "file", "to/dir.txt"].into_iter().for_each(remove);
    symlink("part.txt", at("link")).unwrap();
    write(&at("new/deep/one.txt"), "fir");
    write(&at("file/one.txt"), to);
    std::fs::remove_dir(at("to")).unwrap();
    write(&at("to"), "first\n");
    // What somebody saved then.
    write(&at("mine.txt"), "first\nsecond, and mine\n");
    write(&at("kept.txt"), "mine\n");
    write(&at("theirs.txt"), "mine\n");

    let Forward::Stays { why } = p.forward(&copy, &line) else {
        panic!("it has moved");
    };
    assert!(why.contains("mine.txt") && why.contains("theirs.txt"), "{why}");
    let status = git(&copy.path, &["status", "--porcelain", "--untracked-files=all"]);
    assert_eq!(status, " M kept.txt\n M mine.txt\n?? theirs.txt");
    assert_eq!(read(&at("mine.txt")), "first\nsecond, and mine\n");
    assert_eq!(
        (read(&at("kept.txt")), read(&at("theirs.txt"))),
        ("mine\n".into(), "mine\n".into())
    );
    assert!(!at("new").exists());
    assert_eq!(std::fs::read_link(at("link")).unwrap(), Path::new("whole.txt"));
    // Nothing is noted any more, so a change that looks the same later is somebody's own.
    write(&at("whole.txt"), "");
    p.stays(&copy, &line);
    assert_eq!(read(&at("whole.txt")), "");
}

#[test]
fn what_cannot_be_taken_back_now_is_taken_back_the_next_time() {
    let p = lab(&[("sub/b.txt", "b\n")]);
    let line = p.on(
        &p.start,
        &[("a.txt", Some("one\n")), ("sub/b.txt", Some("b of the team\n"))],
    );
    let copy = p.copy("x", Whose::Own, &p.start);
    std::fs::write(entry(&copy).join("argus-forward"), format!("{} {line}\n", p.start)).unwrap();
    write(&copy.path.join("a.txt"), "on");
    std::fs::remove_file(copy.path.join("sub/b.txt")).unwrap();
    allow(&copy.path.join("sub"), 0o555);
    let Forward::Stays { why } = p.forward(&copy, &line) else {
        panic!("it has moved");
    };
    assert!(
        why.contains("could not be taken back") && why.contains("sub/b.txt"),
        "{why}"
    );
    // Nobody sends the half of it.
    let error = format!("{:#}", p.commit_all(&copy).unwrap_err());
    assert!(
        error.starts_with("nothing was committed") && error.contains("sub/b.txt"),
        "{error}"
    );
    allow(&copy.path.join("sub"), 0o755);
    assert_eq!(p.commit_all(&copy).unwrap().commit, None);
    assert_eq!(git(&copy.path, &["status", "--porcelain"]), "");
    assert_eq!(p.forward(&copy, &line), Forward::Moved);
    assert_eq!(read(&copy.path.join("sub/b.txt")), "b of the team\n");
}

#[test]
fn a_step_that_did_not_begin_takes_nothing_back() {
    let p = lab(&[("b.txt", "b\n")]);
    let line = p.on(
        &p.start,
        &[("a.txt", Some("one\n")), ("b.txt", Some("b of the team\n"))],
    );
    let copy = p.copy("x", Whose::Own, &p.start);
    // Somebody begins this file anew, and another git has the index at the moment.
    write(&copy.path.join("a.txt"), "");
    let lock = entry(&copy).join("index.lock");
    std::fs::write(&lock, "").unwrap();
    let why = p.stays(&copy, &line);
    assert!(why.contains("git process"), "{why}");
    std::fs::remove_file(&lock).unwrap();
    assert!(p.stays(&copy, &line).ends_with("not committed: a.txt"));
    assert_eq!(read(&copy.path.join("a.txt")), "");
}

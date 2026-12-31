use super::*;
use crate::commit::{commit_all, Author};
use crate::git::copies::watch;
use crate::live::Files;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

mod guests;
mod halfway;
mod undone;

const MEMBER: &str = "0123456789abcdef";
const OTHER: &str = "fedcba9876543210";

/// Git as a person starts it.
fn try_git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut command = Command::new("git");
    command.args(["-c", "user.name=Bat", "-c", "user.email=bat@example.com", "-C"]);
    command.arg(dir).args(args).envs(env.iter().copied());
    let out = command.output().unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
        .trim_end()
        .to_string();
    (out.status.success(), said)
}

fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, said) = try_git(dir, args, &[]);
    assert!(ok, "git {args:?}: {said}");
    said
}

fn write(at: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

fn read(at: &Path) -> String {
    std::fs::read_to_string(at).unwrap()
}

fn project(root: &Path) -> ProjectInfo {
    ProjectInfo {
        id: "p1".into(),
        name: root.file_name().unwrap().to_string_lossy().into_owned(),
        root: root.to_path_buf(),
        git: true,
        default_branch: None,
        worktrees: vec![root.to_path_buf()],
    }
}

/// A repository `cart-demo` with one commit on `main`, and Argus's data folder.
struct Lab {
    dir: PathBuf,
    root: PathBuf,
    data: PathBuf,
    project: ProjectInfo,
    start: String,
    _dir: tempfile::TempDir,
}

fn lab(files: &[(&str, &str)]) -> Lab {
    let held = tempfile::tempdir().unwrap();
    let dir = held.path().canonicalize().unwrap();
    let root = dir.join("cart-demo");
    git(&dir, &["init", "-q", "-b", "main", root.to_str().unwrap()]);
    write(&root.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n");
    for (file, text) in files {
        write(&root.join(file), text);
    }
    git(&root, &["add", "-f", "."]);
    git(&root, &["commit", "-q", "-m", "First"]);
    Lab {
        start: git(&root, &["rev-parse", "HEAD"]),
        data: dir.join("data"),
        project: project(&root),
        root,
        dir,
        _dir: held,
    }
}

/// A commit on `parents` that changes files, made without a folder. `None` takes a file out, and
/// `-> x` makes a link to `x`.
fn commit_on(root: &Path, parents: &[&str], message: &str, files: &[(&str, Option<&str>)]) -> String {
    let index = tempfile::NamedTempFile::new().unwrap();
    std::fs::remove_file(index.path()).unwrap();
    let env = [("GIT_INDEX_FILE", index.path().to_str().unwrap())];
    let git = |args: &[&str]| {
        let (ok, said) = try_git(root, args, &env);
        assert!(ok, "git {args:?}: {said}");
        said
    };
    git(&["read-tree", parents[0]]);
    for (file, text) in files {
        let Some(text) = text else {
            git(&["update-index", "--force-remove", file]);
            continue;
        };
        let (mode, text) = match text.strip_prefix("-> ") {
            Some(target) => ("120000", target),
            None => ("100644", *text),
        };
        let from = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(from.path(), text).unwrap();
        let id = git(&["hash-object", "-w", "--no-filters", from.path().to_str().unwrap()]);
        git(&[
            "-c",
            "core.ignorecase=false",
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("{mode},{id},{file}"),
        ]);
    }
    let files = git(&["write-tree"]);
    let mut make = vec!["commit-tree", files.as_str(), "-m", message];
    parents.iter().for_each(|parent| make.extend(["-p", parent]));
    git(&make)
}

impl Lab {
    fn on(&self, parent: &str, files: &[(&str, Option<&str>)]) -> String {
        commit_on(&self.root, &[parent], "Change", files)
    }

    fn copy(&self, name: &str, whose: Whose, at: &str) -> Copy {
        let copy = make_copy(&self.project, &self.data, name, whose, at).unwrap();
        watch(&copy.path);
        copy
    }

    fn head(&self, copy: &Copy) -> String {
        git(&self.root, &["rev-parse", &copy.branch])
    }

    fn forward(&self, copy: &Copy, to: &str) -> Forward {
        forward(&self.project, copy, to).unwrap()
    }

    /// Why the copy does not move.
    fn stays(&self, copy: &Copy, to: &str) -> String {
        let (head, before) = (
            self.head(copy),
            git(&copy.path, &["status", "--porcelain", "--ignored"]),
        );
        let Forward::Stays { why } = self.forward(copy, to) else {
            panic!("it has moved");
        };
        assert_eq!(self.head(copy), head);
        assert_eq!(git(&copy.path, &["status", "--porcelain", "--ignored"]), before);
        why
    }

    fn merge(&self, line: &str, offered: &str) -> Joined {
        join(&self.root, line, offered).unwrap()
    }

    fn refused(&self, commit: &str) -> Option<String> {
        check_tree(&self.root, commit).unwrap()
    }

    fn show(&self, commit: &str, file: &str) -> String {
        git(&self.root, &["show", &format!("{commit}:{file}")])
    }

    fn commit_all(&self, copy: &Copy) -> anyhow::Result<crate::commit::Committed> {
        commit_all(&self.project, copy, &self.data, "Change it", &bat())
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

fn agent() -> Author {
    Author { agent: true, ..bat() }
}

#[test]
fn a_typed_name_becomes_the_name_of_a_branch() {
    for (typed, name) in [
        ("fix-login", "fix-login"),
        ("  Fix the Login! ", "fix-the-login"),
        ("feature/Cart  v1.2", "feature-cart-v1.2"),
        ("origin/main", "origin-main"),
        ("HEAD", "head"),
        ("v1.0", "v1.0"),
        ("a..b", "a.b"),
        ("a - b", "a-b"),
        ("..x..", "x"),
        ("-x-", "x"),
        ("__x_y", "x_y"),
        ("x.lock", "x"),
        ("x.lock.lock.", "x"),
        ("Ünï code", "n-code"),
        ("#login", "login"),
        ("a@{1}", "a1"),
        ("--force", "force"),
        (".lock", "lock"),
    ] {
        assert_eq!(slug(typed).as_deref(), Some(name), "{typed}");
    }
    for typed in ["", " ", "修复", "@", "/", "..", "1.0", "123", "-", "№ 5"] {
        assert_eq!(slug(typed), None, "{typed}");
    }
    let long = slug(&"word ".repeat(20)).unwrap();
    assert_eq!(long, "word-word-word-word-word-word-word-word");
    assert_eq!(slug(&"x".repeat(60)).unwrap().len(), SLUG_MAX);
    assert_eq!(slug(&format!("{}.lock", "x".repeat(35))).unwrap(), "x".repeat(35));
    for name in ["a", "a--b", "0a", "a_b.c"] {
        assert!(is_slug(name), "{name}");
    }
    let long = "x".repeat(41);
    for name in [
        "", "A", "-a", ".a", "_a", "a..b", "a.", "a.lock", "a/b", "a b", "1", "a\n", "ä", "../a", "a~1", "@", &long,
    ] {
        assert!(!is_slug(name), "{name}");
    }
}

#[test]
fn names_of_refs_are_made_of_ids_only() {
    let lane = Lane::new("w_0a1b", "b_12").unwrap();
    assert_eq!(lane.line(), "refs/argus/ws/w_0a1b/b_12/line");
    let commit = "a".repeat(40);
    let open = lane.open(MEMBER, &commit).unwrap();
    assert_eq!(open, format!("refs/argus/ws/w_0a1b/b_12/open/{MEMBER}/{commit}"));
    let long = format!("w_{}", "0".repeat(65));
    for (workspace, lid) in [
        ("w_", "b_1"),
        ("0a", "b_1"),
        ("w_0A", "b_1"),
        ("w_1", "b_../x"),
        ("w_1/x", "b_1"),
        ("w_1", "l_1"),
        ("w_1", "b_1\n"),
        (&long, "b_1"),
    ] {
        assert_eq!(Lane::new(workspace, lid), None, "{workspace} {lid}");
    }
    assert_eq!(lane.open("0123", &commit), None);
    assert_eq!(lane.open("0123456789abcdeX", &commit), None);
    assert_eq!(lane.open(MEMBER, "main"), None);
}

#[test]
fn refs_move_together_or_not_at_all() {
    let p = lab(&[]);
    let lane = Lane::new("w_1", "b_1").unwrap();
    let (one, two) = (
        p.on(&p.start, &[("b.txt", Some("1"))]),
        p.on(&p.start, &[("b.txt", Some("2"))]),
    );
    let to = |name: String, from: Option<&str>, to: Option<&str>| Move {
        name,
        from: from.map(String::from),
        to: to.map(String::from),
    };
    let open = |member: &str, commit: &str| lane.open(member, commit).unwrap();
    assert!(move_refs(&p.root, &[]).unwrap());
    let begin = [
        to(lane.line(), None, Some(&p.start)),
        to(open(MEMBER, &one), None, Some(&one)),
    ];
    assert!(move_refs(&p.root, &begin).unwrap());
    let refs = || refs_of(&p.root, "w_1").unwrap();
    let expected = Refs {
        line: Some(p.start.clone()),
        open: vec![(MEMBER.to_string(), one.clone())],
    };
    assert_eq!(refs(), BTreeMap::from([("b_1".to_string(), expected.clone())]));
    // They are there already, so what comes with them does not happen either.
    let again = [begin[0].clone(), to(open(OTHER, &two), None, Some(&two))];
    assert!(!move_refs(&p.root, &again).unwrap());
    // The line is not where the caller thinks.
    let stale = [
        to(open(MEMBER, &one), Some(&one), None),
        to(lane.line(), Some(&one), Some(&two)),
        to(open(OTHER, &two), None, Some(&two)),
    ];
    assert!(!move_refs(&p.root, &stale).unwrap());
    assert_eq!(refs()["b_1"], expected);
    let right = [
        stale[0].clone(),
        to(lane.line(), Some(&p.start), Some(&two)),
        stale[2].clone(),
    ];
    assert!(move_refs(&p.root, &right).unwrap());
    let expected = Refs {
        line: Some(two.clone()),
        open: vec![(OTHER.to_string(), two.clone())],
    };
    assert_eq!(refs()["b_1"], expected);
    // Only what is said not to be there.
    assert!(move_refs(&p.root, &[to(open(MEMBER, &one), None, None)]).unwrap());
    assert!(!move_refs(&p.root, &[to(lane.line(), None, None)]).unwrap());
    // The local branches come with the same git: this is asked every few seconds.
    let copy = p.copy("fix", Whose::Own, &one);
    let branches = [copy.branch.clone(), "argus/gone".to_string()];
    let before = crate::git::copies::started();
    let both = refs_and_heads(&p.root, "w_1", &branches).unwrap();
    assert_eq!(crate::git::copies::started() - before, 1);
    assert_eq!(both, (refs(), BTreeMap::from([(copy.branch, one.clone())])));
    assert_eq!(both.1, heads_of(&p.root, &branches).unwrap());
    // Of another workspace there is nothing.
    assert_eq!(refs_of(&p.root, "w_2").unwrap(), BTreeMap::new());
    assert!(refs_of(&p.root, "w_*").is_err());

    let missing = "1".repeat(40);
    let moved = move_refs(&p.root, &[to(lane.line(), Some(&two), Some(&missing))]);
    assert!(moved.is_err(), "the commit is not here: {moved:?}");
    for name in [
        "refs/heads/main",
        "refs/argus/ws/w_1/b_1/other",
        "refs/argus/ws/w_1/b_1/open/x/y",
        "HEAD",
    ] {
        let moved = move_refs(&p.root, &[to(name.to_string(), None, Some(&one))]);
        assert!(
            moved
                .unwrap_err()
                .to_string()
                .contains("is not a ref that Argus moves here"),
            "{name}"
        );
    }
    assert!(move_refs(&p.root, &[to(lane.line(), Some(&two), Some("main"))]).is_err());
    assert!(
        move_refs(&p.root, &[right[1].clone(), right[1].clone()]).is_err(),
        "one ref twice"
    );
    assert_eq!(refs()["b_1"].line.as_deref(), Some(two.as_str()));
}

#[test]
fn a_branch_begins_where_others_can_have_it() {
    let p = lab(&[]);
    let start = |from: Option<&str>| start_point(&p.project, from).map_err(|e| e.to_string());
    assert_eq!(start(None), Ok(p.start.clone()), "without a remote the local branch");
    write(&p.root.join("b.txt"), "local\n");
    git(&p.root, &["add", "."]);
    git(&p.root, &["commit", "-q", "-m", "Not pushed"]);
    let local = git(&p.root, &["rev-parse", "HEAD"]);
    git(
        &p.root,
        &["remote", "add", "origin", "https://example.invalid/shop/cart-demo.git"],
    );
    let why = start(None).unwrap_err();
    assert!(why.contains("choose the branch to begin at"), "{why}");
    git(&p.root, &["update-ref", "refs/remotes/origin/main", &p.start]);
    assert_eq!(start(None), Ok(p.start.clone()), "not what nobody has pushed");
    assert_eq!(start(Some("main")), Ok(local.clone()), "unless somebody asks for it");
    assert_eq!(start(Some("origin/main")), Ok(p.start.clone()));
    assert!(start(Some("missing")).unwrap_err().contains("has no branch missing"));
    for name in ["--all", "main..x", "HEAD", "main~1", ""] {
        assert!(
            start(Some(name)).unwrap_err().contains("is not a branch name"),
            "{name}"
        );
    }
    let line = p.on(&local, &[("c.txt", Some("c")), ("a.txt", None)]);
    assert_eq!(base_of(&p.project, &line).unwrap(), Some(p.start.clone()));
    let expected = Numbers {
        files: 3,
        ahead: 2,
        paths: vec!["a.txt".into(), "b.txt".into(), "c.txt".into()],
    };
    assert_eq!(numbers(&p.project, &p.start, &line).unwrap(), expected);
    let alone = git(&p.root, &["commit-tree", &format!("{local}^{{tree}}"), "-m", "Alone"]);
    assert_eq!(base_of(&p.project, &alone).unwrap(), None);
    assert!(contains(&p.root, &line, &p.start).unwrap() && !contains(&p.root, &p.start, &line).unwrap());
    assert!(contains(&p.root, &line, &"2".repeat(40)).is_err());
    assert!(has(&p.root, &line) && !has(&p.root, "main") && !has(&p.root, &"2".repeat(40)));
}

#[test]
fn two_commits_become_one_that_every_computer_makes_the_same() {
    let p = lab(&[]);
    let mine = p.on(&p.start, &[("a.txt", Some("ONE\ntwo\nthree\nfour\nfive\n"))]);
    let theirs = p.on(
        &p.start,
        &[("a.txt", Some("one\ntwo\nthree\nfour\nFIVE\n")), ("b.txt", Some("b\n"))],
    );
    // What has the other already is it.
    assert_eq!(p.merge(&p.start, &mine), Joined::Commit(mine.clone()));
    assert_eq!(p.merge(&mine, &p.start), Joined::Commit(mine.clone()));
    assert_eq!(p.merge(&mine, &mine), Joined::Commit(mine.clone()));
    let Joined::Commit(both) = p.merge(&mine, &theirs) else {
        panic!("they fit");
    };
    assert_eq!(p.show(&both, "a.txt"), "ONE\ntwo\nthree\nfour\nFIVE");
    let said = git(&p.root, &["show", "-s", "--format=%P%n%an <%ae>%n%cn%n%s", &both]);
    let expected = format!("{mine} {theirs}\nBat <bat@example.com>\nBat\nPut changes of the team together");
    assert_eq!(said, expected);
    // Another computer, later, with other settings and another state of its folder.
    let other = p.dir.join("other");
    git(&p.dir, &["init", "-q", "-b", "main", other.to_str().unwrap()]);
    git(
        &other,
        &[
            "fetch",
            "-q",
            p.root.to_str().unwrap(),
            &format!("{mine}:refs/x/1"),
            &format!("{theirs}:refs/x/2"),
        ],
    );
    for (name, value) in [
        ("merge.conflictStyle", "diff3"),
        ("merge.renames", "false"),
        ("diff.algorithm", "patience"),
        ("user.name", "Saraa"),
        ("i18n.commitEncoding", "ISO-8859-1"),
    ] {
        git(&other, &["config", name, value]);
    }
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(join(&other, &mine, &theirs).unwrap(), Joined::Commit(both));

    let against = p.on(&p.start, &[("a.txt", Some("eins\ntwo\nthree\nfour\nfive\n"))]);
    let files = vec!["a.txt".to_string()];
    assert_eq!(p.merge(&mine, &against), Joined::Conflict { files });
    let alone = git(&p.root, &["commit-tree", &format!("{mine}^{{tree}}"), "-m", "Alone"]);
    let Joined::Refused { why } = p.merge(&mine, &alone) else {
        panic!("they have nothing in common");
    };
    assert!(why.contains("no commit in common"), "{why}");
    // Each is fine alone, and both together are one file on a Mac.
    let (big, small) = (
        p.on(&mine, &[("README", Some("1"))]),
        p.on(&theirs, &[("Readme", Some("2"))]),
    );
    let Joined::Refused { why } = p.merge(&big, &small) else {
        panic!("the two names are one file");
    };
    assert_eq!(why, "it has two names that are one file on a Mac: README and Readme");
    let marked = commit_on(
        &p.root,
        &[&mine, &theirs],
        joined::MARKS,
        &[("a.txt", Some("<<<<<<< x\n"))],
    );
    assert!(
        matches!(p.merge(&mine, &marked), Joined::Refused { .. }),
        "nobody gets the marks"
    );
}

#[test]
fn what_git_says_beside_a_merge_is_no_error() {
    // It warns of the first line each time it reads it.
    let files = [
        (".gitattributes", "!*.png text\n*.md text\n"),
        ("old/1", "1\n1\n1\n"),
        ("old/2", "2\n2\n2\n"),
    ];
    let p = lab(&files);
    let (one, two) = (
        p.on(&p.start, &[("a.txt", Some("1"))]),
        p.on(&p.start, &[("a.txt", Some("2"))]),
    );
    let files = vec!["a.txt".to_string()];
    assert_eq!(p.merge(&one, &two), Joined::Conflict { files });
    // A folder whose files went to two others in equal parts, and a new file in the old one.
    let split = [
        ("old/1", None),
        ("old/2", None),
        ("x/1", Some("1\n1\n1\n")),
        ("y/2", Some("2\n2\n2\n")),
    ];
    let split = p.on(&p.start, &split);
    let new = p.on(&p.start, &[("old/3", Some("3\n"))]);
    let Joined::Commit(both) = p.merge(&split, &new) else {
        panic!("nobody has anything to settle");
    };
    let listed = git(&p.root, &["ls-tree", "-r", "--name-only", &both]);
    assert_eq!(listed, ".gitattributes\na.txt\nold/3\nx/1\ny/2");
}

#[test]
fn a_merge_starts_no_program_and_does_not_read_the_users_folder() {
    let p = lab(&[]);
    let mark = p.dir.join("ran");
    let (one, two) = (
        p.on(&p.start, &[("b.txt", Some("1"))]),
        p.on(&p.start, &[("b.txt", Some("2"))]),
    );
    // The file of the branch says it, not the one in the folder.
    write(&p.root.join(".gitattributes"), "*.txt merge=union\n");
    assert!(matches!(p.merge(&one, &two), Joined::Conflict { .. }));
    std::fs::remove_file(p.root.join(".gitattributes")).unwrap();
    git(
        &p.root,
        &["config", "merge.evil.driver", &format!("touch '{}'", mark.display())],
    );
    let attributes = p.on(&p.start, &[(".gitattributes", Some("*.txt merge=evil\n"))]);
    let (one, two) = (
        p.on(&attributes, &[("a.txt", Some("1"))]),
        p.on(&attributes, &[("a.txt", Some("2"))]),
    );
    let why = join(&p.root, &one, &two).unwrap_err().to_string();
    assert!(
        why.contains("merge.evil.driver") && why.contains("Argus starts none"),
        "{why}"
    );
    assert!(!mark.exists());
}

/// Folders in folders with the same ten files: some hundred bytes, and ten to the `depth` names.
fn many(root: &Path, parent: &str, depth: usize) -> String {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "x\n").unwrap();
    let mut id = git(root, &["hash-object", "-w", file.path().to_str().unwrap()]);
    for level in 0..depth {
        let kind = if level == 0 { "100644 blob" } else { "040000 tree" };
        let list: String = (0..10).map(|n| format!("{kind} {id}\tn{n}\n")).collect();
        std::fs::write(file.path(), list).unwrap();
        let script = format!("git mktree < '{}'", file.path().display());
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(root)
            .output()
            .unwrap();
        id = String::from_utf8(out.stdout).unwrap().trim().to_string();
    }
    git(root, &["commit-tree", &id, "-p", parent, "-m", "Many"])
}

#[test]
fn what_a_commit_brings_is_measured_before_it_is_taken() {
    let p = lab(&[]);
    assert_eq!(p.refused(&p.start), None);
    let huge = many(&p.root, &p.start, 8);
    // As it comes from another computer: packed.
    git(&p.root, &["update-ref", "refs/x/huge", &huge]);
    git(&p.root, &["repack", "-a", "-d", "-q"]);
    let began = Instant::now();
    assert_eq!(p.refused(&huge).unwrap(), "it has more than 300,000 files");
    assert!(began.elapsed() < Duration::from_secs(15), "{:?}", began.elapsed());
    assert_eq!(
        p.refused(&huge).unwrap(),
        "it has more than 300,000 files",
        "from memory"
    );
    // Nor when it stands behind a harmless one, where a merge would read it.
    let on_huge = |message: &str| {
        let files = format!("{}^{{tree}}", p.start);
        git(&p.root, &["commit-tree", &files, "-p", &huge, "-m", message])
    };
    let (line, small) = (on_huge("Line"), on_huge("Small"));
    assert!(
        matches!(p.merge(&line, &small), Joined::Refused { .. }),
        "what both begin at"
    );

    // 300 times the same 8 MB.
    let block = p.dir.join("block");
    std::fs::write(&block, vec![0; 8 << 20]).unwrap();
    let id = git(&p.root, &["hash-object", "-w", block.to_str().unwrap()]);
    let object = p.root.join(".git/objects").join(&id[..2]).join(&id[2..]);
    let list: String = (0..300).map(|n| format!("100644 blob {id}\tn{n}\n")).collect();
    std::fs::write(&block, list).unwrap();
    let script = format!("git mktree < '{}'", block.display());
    let out = Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(&p.root)
        .output()
        .unwrap();
    let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
    let large = git(&p.root, &["commit-tree", &id, "-p", &p.start, "-m", "Large"]);
    // Nobody knows how large a file is before it is here. Then it counts.
    std::fs::rename(&object, p.dir.join("object")).unwrap();
    assert_eq!(p.refused(&large), None);
    std::fs::rename(p.dir.join("object"), &object).unwrap();
    assert_eq!(p.refused(&large).unwrap(), "its files have more than 2 GB together");

    let folder = "f".repeat(99);
    let path = format!("{}/x", [folder.as_str(); 10].join("/"));
    let fits = p.on(&p.start, &[(&path[path.len() - 1000..], Some("x"))]);
    assert_eq!(p.refused(&fits), None);
    let long = p.on(&p.start, &[(&path, Some("x"))]);
    assert!(p.refused(&long).unwrap().contains("longer than 1,000 characters"));
    let long = p.on(&p.start, &[("link", Some(&format!("-> {}", "x/".repeat(501))))]);
    assert!(p.refused(&long).unwrap().contains("longer than 1,000 characters"));
    assert!(check_tree(&p.root, "main").is_err());
    assert!(check_tree(&p.root, &"3".repeat(40)).is_err());
}

#[test]
fn what_the_default_branch_has_already_is_no_reason() {
    let p = lab(&[]);
    let out = p.on(&p.start, &[("etc", Some("-> /etc")), ("in", Some("-> a.txt"))]);
    assert_eq!(
        p.refused(&out).unwrap(),
        "it has a link that leads out of the repository: etc"
    );
    let two = p.on(&p.start, &[("LICENSE", Some("1")), ("License", Some("2"))]);
    assert!(p.refused(&two).unwrap().contains("LICENSE and License"));
    // The project itself has both.
    let main = p.on(&out, &[("LICENSE", Some("1")), ("License", Some("2"))]);
    git(&p.root, &["update-ref", "refs/heads/main", &main]);
    assert_eq!((p.refused(&out), p.refused(&two)), (None, None));
    let more = p.on(&main, &[("home", Some("-> ../../home"))]);
    assert!(p.refused(&more).unwrap().ends_with(": home"));
}

#[test]
fn a_copy_gets_a_name_that_nobody_has() {
    let p = lab(&[]);
    let own = p.copy("fix-login", Whose::Own, &p.start);
    let base = p.data.join("worktrees/cart-demo");
    assert_eq!(own.path, base.join("fix-login"));
    assert_eq!(own.branch, "argus/fix-login");
    let of_agent = p.copy("fix-login", Whose::Agent, &p.start);
    assert_eq!(
        (of_agent.path, of_agent.branch),
        (base.join("fix-login-agent"), "argus/fix-login-agent".into())
    );
    let second = p.copy("fix-login", Whose::Own, &p.start);
    assert_eq!(
        (second.path, second.branch),
        (base.join("fix-login-2"), "argus/fix-login-2".into())
    );
    assert_eq!(git(&own.path, &["branch", "--show-current"]), "argus/fix-login");
    let upstream = try_git(&own.path, &["rev-parse", "--abbrev-ref", "@{upstream}"], &[]);
    assert!(!upstream.0, "a push would have a goal: {}", upstream.1);

    // Branches of the user's, one of them in other letters and packed as git does it: as a file on
    // a Mac the two names are one, and the user's would move.
    git(&p.root, &["branch", "argus/Cart", &p.start]);
    git(&p.root, &["branch", "argus/pay/two", &p.start]);
    git(&p.root, &["pack-refs", "--all"]);
    let newer = p.on(&p.start, &[("b.txt", Some("b"))]);
    assert_eq!(p.copy("cart", Whose::Own, &newer).branch, "argus/cart-2");
    assert_eq!(p.copy("pay", Whose::Own, &newer).branch, "argus/pay-2");
    assert_eq!(git(&p.root, &["rev-parse", "argus/Cart"]), p.start);
    assert_eq!(git(&p.root, &["rev-parse", "main"]), p.start);

    let refused = |name: &str, at: &str| {
        let made = make_copy(&p.project, &p.data, name, Whose::Own, at);
        made.unwrap_err().to_string()
    };
    for name in ["Fix", "../x", "a/b", "", "-b", "main..x"] {
        assert!(
            refused(name, &p.start).contains("is not the name of a branch here"),
            "{name}"
        );
    }
    assert!(refused("x", &"4".repeat(40)).contains("does not have the commit"));
    assert!(refused("x", "main").contains("is not a full commit id"));
    // It does not work out: nothing is left.
    let before = git(&p.root, &["for-each-ref"]);
    let id = git(&p.root, &["rev-parse", "main:a.txt"]);
    std::fs::remove_file(p.root.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
    let why = refused("later", &p.start);
    assert!(why.starts_with("git could not make a copy of the branch: "), "{why}");
    assert!(!base.join("later").exists());
    assert_eq!(git(&p.root, &["for-each-ref"]), before);
}

#[test]
fn a_copy_is_made_without_a_program_of_the_repository() {
    let p = lab(&[(".gitattributes", "*.txt filter=evil\n")]);
    let mark = p.dir.join("ran");
    let run = format!("touch '{}'; cat", mark.display());
    // The git of this test starts them.
    let newer = p.on(&p.start, &[("a.txt", Some("1\n"))]);
    for key in ["clean", "smudge"] {
        git(&p.root, &["config", &format!("filter.evil.{key}"), &run]);
    }
    for hook in ["post-checkout", "reference-transaction", "post-index-change"] {
        let hook = p.root.join(".git/hooks").join(hook);
        write(&hook, format!("#!/bin/sh\n{run} >/dev/null\n"));
        assert!(Command::new("chmod").arg("+x").arg(&hook).status().unwrap().success());
    }
    let copy = p.copy("fix", Whose::Own, &p.start);
    assert_eq!(read(&copy.path.join("a.txt")), "one\ntwo\nthree\nfour\nfive\n");
    assert_eq!(p.forward(&copy, &newer), Forward::Moved);
    assert_eq!(look(&p.project, &copy).unwrap().dirty, 0);
    write(&copy.path.join("b.txt"), "b\n");
    let (seen, stays) = look_sorted(&p.project, &copy, Whose::Own).unwrap();
    let done = p.commit_all(&copy).unwrap();
    let why = &done.left_out[0].why;
    assert!(
        done.commit.is_none() && why.contains("name a program for it"),
        "{done:?}"
    );
    assert_eq!((seen.dirty, stays), (0, done.left_out), "a look says it before");
    std::fs::remove_file(copy.path.join("b.txt")).unwrap();
    remove_copy(&p.project, &copy, Some(&newer)).unwrap();
    assert!(!mark.exists(), "a program of the repository ran");
    git(&p.root, &["switch", "-q", "-c", "own"]);
    assert!(mark.exists(), "a git that a person starts does run them");
}

#[test]
fn a_copy_tells_what_is_in_it() {
    let p = lab(&[(".gitignore", "*.log\n")]);
    let copy = p.copy("fix", Whose::Own, &p.start);
    let clean = Seen {
        head: p.start.clone(),
        ..Seen::default()
    };
    assert_eq!(look(&p.project, &copy).unwrap(), clean);
    write(&copy.path.join("a.txt"), "1\n");
    write(&copy.path.join("new/b.txt"), "b\n");
    write(&copy.path.join("x.log"), "b\n");
    let paths = vec!["a.txt".to_string(), "new/b.txt".to_string()];
    let expected = Seen {
        dirty: 2,
        paths,
        ..clean.clone()
    };
    assert_eq!(look(&p.project, &copy).unwrap(), expected);
    // What is not committed goes along to another branch, and the head of the copy's stays.
    git(&copy.path, &["switch", "-q", "-c", "mine"]);
    git(&copy.path, &["commit", "-q", "-a", "-m", "Mine"]);
    let seen = look(&p.project, &copy).unwrap();
    assert_eq!(
        (seen.other_branch.as_deref(), seen.head, seen.dirty),
        (Some("mine"), p.start.clone(), 1)
    );
    git(&copy.path, &["switch", "-q", "--detach", &p.start]);
    assert_eq!(
        look(&p.project, &copy).unwrap().other_branch.as_deref(),
        Some(&p.start[..8])
    );
    for n in 0..120 {
        write(&copy.path.join(format!("many/{n}")), "x");
    }
    let seen = look(&p.project, &copy).unwrap();
    assert_eq!((seen.dirty, seen.paths.len()), (121, 100));
    git(&p.root, &["update-ref", "-d", "refs/heads/argus/fix"]);
    let why = look(&p.project, &copy).unwrap_err().to_string();
    assert_eq!(why, "the branch argus/fix of this copy is not there any more");
}

#[test]
#[cfg(unix)]
fn a_look_says_what_a_commit_would_leave_out() {
    let p = lab(&[(".env", "A=1\n"), ("old.key", "x\n")]);
    let copy = p.copy("fix", Whose::Own, &p.start);
    let sorted = |whose| look_sorted(&p.project, &copy, whose).unwrap();
    assert_eq!((sorted(Whose::Own).0.dirty, sorted(Whose::Own).1), (0, Vec::new()));
    // Where the repository is, what its settings name, and the changes: it is asked every few
    // seconds.
    let before = crate::git::copies::started();
    assert_eq!(sorted(Whose::Own).0.head, p.start);
    assert!(crate::git::copies::started() - before <= 3);
    // One that git has already, a new one, and one whose text is the key.
    write(&copy.path.join(".env"), "A=2\n");
    write(&copy.path.join("web/.env.local"), "B=1\n");
    write(&copy.path.join("notes.txt"), "-----BEGIN PRIVATE KEY-----\nabc\n");
    std::os::unix::fs::symlink("/etc/hosts", copy.path.join("hosts")).unwrap();
    git(&copy.path, &["init", "-q", "lib"]);
    let (seen, stays) = sorted(Whose::Own);
    assert_eq!((seen.dirty, seen.paths), (0, Vec::new()), "nothing waits to be sent");
    let names: Vec<&str> = stays.iter().map(|left| left.path.as_str()).collect();
    assert_eq!(names, [".env", "hosts", "lib", "notes.txt", "web/.env.local"]);
    assert_eq!(look(&p.project, &copy).unwrap().dirty, 5, "changed they are");
    // The commit leaves out the same, and says the same.
    write(&copy.path.join("a.txt"), "1\n");
    write(&copy.path.join(".claude/settings.json"), "{}\n");
    std::fs::remove_file(copy.path.join("old.key")).unwrap();
    let (seen, stays) = sorted(Whose::Own);
    assert_eq!(seen.paths, ["a.txt", "old.key", ".claude/settings.json"]);
    let of_agent = sorted(Whose::Agent);
    assert_eq!(
        of_agent.0.paths,
        ["a.txt", "old.key"],
        "only a person changes how agents work"
    );
    assert_eq!((of_agent.0.dirty, of_agent.1.len()), (2, 6));
    let done = p.commit_all(&copy).unwrap();
    assert_eq!((done.files, &done.left_out), (3, &stays));
    let (seen, stays) = sorted(Whose::Own);
    assert_eq!((seen.dirty, stays), (0, done.left_out), "and nothing waits any more");
}

#[test]
fn a_copy_moves_only_where_nothing_is_lost() {
    let p = lab(&[(".gitignore", ".env\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]);
    let copy = p.copy("fix", Whose::Own, &p.start);
    assert_eq!(p.forward(&copy, &p.start), Forward::Same);
    let one = p.on(&p.start, &[("a.txt", Some("1\n")), ("new.txt", Some("new\n"))]);
    assert_eq!(p.forward(&copy, &one), Forward::Moved);
    assert_eq!(
        (p.head(&copy), read(&copy.path.join("new.txt"))),
        (one.clone(), "new\n".into())
    );
    assert_eq!(p.forward(&copy, &p.start), Forward::Same, "never back");

    // A file with changes that the update does not touch stays with them, a new one too.
    write(&copy.path.join("b.txt"), "mine\n");
    write(&copy.path.join("own.txt"), "mine\n");
    let two = p.on(&one, &[("a.txt", Some("2\n"))]);
    assert_eq!(p.forward(&copy, &two), Forward::Moved);
    assert_eq!(
        (read(&copy.path.join("b.txt")), read(&copy.path.join("own.txt"))),
        ("mine\n".into(), "mine\n".into())
    );
    // One that it does touch.
    let three = p.on(&two, &[("b.txt", Some("theirs\n")), ("own.txt", Some("theirs\n"))]);
    assert_eq!(
        p.stays(&copy, &three),
        "the branch changes files that have changes here which are not committed: b.txt; the branch brings files where \
         others lie here that git does not have: own.txt"
    );
    std::fs::remove_file(copy.path.join("own.txt")).unwrap();
    // Also when it is in the index already.
    git(&copy.path, &["add", "b.txt"]);
    assert!(p.stays(&copy, &three).contains("b.txt"));
    git(&copy.path, &["checkout", "-q", "HEAD", "--", "b.txt"]);
    // One that git ignores says nothing about it.
    write(&copy.path.join(".env"), "KEY=mine\n");
    let env = p.on(&two, &[(".env", Some("KEY=theirs\n"))]);
    assert!(p.stays(&copy, &env).contains("git does not have: .env"));
    assert_eq!(read(&copy.path.join(".env")), "KEY=mine\n");
    std::fs::remove_file(copy.path.join(".env")).unwrap();
    // One that somebody has deleted: git writes it again.
    std::fs::remove_file(copy.path.join("c.txt")).unwrap();
    let four = p.on(&two, &[("c.txt", Some("theirs\n"))]);
    let why = "the branch changes files that are deleted here and not committed: c.txt";
    assert_eq!(p.stays(&copy, &four), why);
    assert!(!copy.path.join("c.txt").exists());
    git(&copy.path, &["rm", "-q", "--cached", "c.txt"]);
    assert_eq!(p.stays(&copy, &four), why);
    // What the update does not touch stays deleted.
    let five = p.on(&two, &[("a.txt", Some("5\n"))]);
    assert_eq!(p.forward(&copy, &five), Forward::Moved);
    assert!(!copy.path.join("c.txt").exists());
    git(&copy.path, &["reset", "-q", "--hard"]);

    // Commits of its own.
    write(&copy.path.join("b.txt"), "mine\n");
    let mine = p.commit_all(&copy).unwrap().commit.unwrap();
    let six = p.on(&five, &[("a.txt", Some("6\n"))]);
    assert_eq!(p.stays(&copy, &six), "it has commits that are not in the branch yet");
    let both = p.merge(&six, &mine);
    let Joined::Commit(both) = both else { panic!("{both:?}") };
    assert_eq!(p.forward(&copy, &both), Forward::Moved);
    // Something else is checked out.
    git(&copy.path, &["switch", "-q", "-c", "mine"]);
    let seven = p.on(&both, &[("a.txt", Some("7\n"))]);
    assert_eq!(p.stays(&copy, &seven), "something else is checked out there: mine");
    git(&copy.path, &["switch", "-q", "--detach"]);
    assert_eq!(
        p.stays(&copy, &seven),
        "something else is checked out there: a commit without a branch"
    );
    git(&copy.path, &["switch", "-q", &copy.branch]);
    // In the middle of something.
    assert!(
        !try_git(
            &copy.path,
            &["cherry-pick", &p.on(&p.start, &[("a.txt", Some("x"))])],
            &[]
        )
        .0
    );
    assert!(p.stays(&copy, &seven).contains("is not finished in this worktree"));
    git(&copy.path, &["cherry-pick", "--abort"]);
    // Settings that make another merge of it change nothing.
    git(&p.root, &["config", "branch.argus/fix.mergeOptions", "--squash"]);
    git(&p.root, &["config", "merge.ff", "false"]);
    git(&p.root, &["config", "merge.verifySignatures", "true"]);
    assert_eq!(p.forward(&copy, &seven), Forward::Moved);
    assert_eq!(p.head(&copy), seven);
}

#[test]
fn a_copy_whose_file_git_was_rewritten_is_not_used() {
    let p = lab(&[]);
    let copy = p.copy("fix", Whose::Agent, &p.start);
    // A repository of the agent's own in the folder, whose settings lead to another folder.
    let private = p.dir.join("private");
    write(&private.join("plan.md"), "Nobody may know.\n");
    let evil = copy.path.join(".x");
    git(&p.dir, &["init", "-q", "--bare", evil.to_str().unwrap()]);
    git(&evil, &["config", "core.bare", "false"]);
    git(&evil, &["config", "core.worktree", private.to_str().unwrap()]);
    let mark = p.dir.join("ran");
    git(
        &evil,
        &["config", "core.fsmonitor", &format!("touch '{}'", mark.display())],
    );
    write(&copy.path.join("a.txt"), "changed\n");
    let was = read(&copy.path.join(".git"));
    write(&copy.path.join(".git"), format!("gitdir: {}\n", evil.display()));
    let listed = git(&copy.path, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(listed.contains("plan.md"), "git goes there: {listed}");
    std::fs::remove_file(&mark).unwrap();

    let newer = p.on(&p.start, &[("b.txt", Some("b"))]);
    let mine = p.on(&p.start, &[("b.txt", Some("c"))]);
    let settling = Settling {
        merged: p.start.clone(),
        back: p.start.clone(),
        ..Settling::default()
    };
    let refused = [
        look(&p.project, &copy).map(drop),
        forward(&p.project, &copy, &newer).map(drop),
        p.commit_all(&copy).map(drop),
        settle_start(&p.project, &copy, &newer, &mine, &mut |_| Ok(())).map(drop),
        settle_done(&p.project, &copy, &settling, &[], "Done", &agent()).map(drop),
        settle_stop(&p.project, &copy, &settling),
        crate::live::live(&p.root, &copy.path, "main", Files::All, &str::to_string).map(drop),
        crate::live::stamp(&p.root, &copy.path, "main", Files::All).map(drop),
        crate::live::live_file(&p.root, &copy.path, "main", Files::All, "a.txt", &str::to_string).map(drop),
    ];
    for (n, refused) in refused.into_iter().enumerate() {
        let why = refused.unwrap_err().to_string();
        assert!(
            why.starts_with("somebody changed the file .git in this folder"),
            "{n}: {why}"
        );
    }
    assert_eq!(p.head(&copy), p.start);
    let objects = git(&evil, &["count-objects"]);
    assert_eq!(objects, "0 objects, 0 kilobytes", "nothing was staged there");
    assert!(!mark.exists());
    // It goes when there is nothing to lose, and by what the repository knows of it.
    let why = remove_copy(&p.project, &copy, None).unwrap_err().to_string();
    assert!(why.contains("not committed") && why.contains("a.txt"), "{why}");
    std::fs::remove_dir_all(&evil).unwrap();
    git(
        &p.root,
        &[
            "--git-dir",
            ".git/worktrees/fix-agent",
            "--work-tree",
            copy.path.to_str().unwrap(),
            "checkout",
            "-q",
            "--",
            ".",
        ],
    );
    remove_copy(&p.project, &copy, None).unwrap();
    assert!(!copy.path.exists() && private.join("plan.md").exists());
    let _ = was;
}

impl Lab {
    fn start_settling(&self, copy: &Copy, line: &str, offered: &str) -> Settling {
        let mut kept = None;
        let started = settle_start(&self.project, copy, line, offered, &mut |note| {
            assert_ne!(
                self.head(copy),
                note.merged,
                "it is written down before the folder changes"
            );
            kept = Some(note.clone());
            Ok(())
        });
        let started = started.unwrap().unwrap();
        assert_eq!(kept.as_ref(), Some(&started));
        assert_eq!(self.head(copy), started.merged);
        started
    }

    fn done(&self, copy: &Copy, settling: &Settling, chosen: &[&str], by: &Author) -> Result<String, Vec<String>> {
        let chosen: Vec<String> = chosen.iter().map(|file| file.to_string()).collect();
        settle_done(&self.project, copy, settling, &chosen, "Settle it", by).unwrap()
    }
}

fn names(files: &[&str]) -> Vec<String> {
    files.iter().map(|file| file.to_string()).collect()
}

#[test]
fn a_conflict_is_settled_in_a_copy() {
    let p = lab(&[
        ("b.txt", "b\n"),
        ("logo.png", "\u{0}1"),
        ("old.txt", "old\n"),
        (".env", "KEY=1\n"),
    ]);
    let mine = [
        ("a.txt", Some("mine\ntwo\nthree\nfour\nfive\n")),
        ("logo.png", Some("\u{0}mine")),
        ("old.txt", None),
        (".env", Some("KEY=mine\n")),
        ("mine.txt", Some("mine\n")),
    ];
    let mine = p.on(&p.start, &mine);
    let team = [
        ("a.txt", Some("team\ntwo\nthree\nfour\nFIVE\n")),
        ("logo.png", Some("\u{0}team")),
        ("old.txt", Some("newer\n")),
        (".env", Some("KEY=team\n")),
        ("b.txt", Some("B\n")),
    ];
    let line = p.on(&p.start, &team);
    let copy = p.copy("fix", Whose::Own, &mine);
    let files = names(&[".env", "a.txt", "logo.png", "old.txt"]);
    assert_eq!(p.merge(&line, &mine), Joined::Conflict { files: files.clone() });
    let settling = p.start_settling(&copy, &line, &mine);
    assert_eq!(
        (&settling.files, &settling.choose),
        (&files, &names(&["logo.png", "old.txt"]))
    );
    assert_eq!(
        (
            settling.back.as_str(),
            settling.line.as_str(),
            settling.offered.as_str()
        ),
        (&*mine, &*line, &*mine)
    );
    let marked = read(&copy.path.join("a.txt"));
    let marked: Vec<&str> = marked.lines().map(|line| line.split(' ').next().unwrap()).collect();
    assert_eq!(
        marked[..5],
        ["<<<<<<<", "mine", "=======", "team", ">>>>>>>"],
        "one's own lines first"
    );
    assert_eq!(marked[8], "FIVE");
    assert_eq!(read(&copy.path.join("b.txt")), "B\n");
    assert_eq!(settle_left(&copy, &settling).unwrap(), names(&[".env", "a.txt"]));
    // The commit with the marks is not for anybody.
    assert!(matches!(p.merge(&line, &settling.merged), Joined::Refused { .. }));

    assert_eq!(p.done(&copy, &settling, &[], &bat()), Err(files.clone()));
    assert_eq!(p.head(&copy), settling.merged);
    write(&copy.path.join("a.txt"), "both\ntwo\nthree\nfour\nFIVE\n");
    write(&copy.path.join(".env"), "KEY=both\n");
    write(&copy.path.join("logo.png"), "\u{0}mine");
    // Git can be told not to look at a file: it would take the one with the marks.
    git(&copy.path, &["update-index", "--assume-unchanged", "a.txt"]);
    assert_eq!(settle_left(&copy, &settling).unwrap(), names(&[]));
    let done = p.done(&copy, &settling, &["logo.png", "old.txt"], &bat());
    assert_eq!((done, p.head(&copy)), (Err(names(&["a.txt"])), settling.merged.clone()));
    git(&copy.path, &["update-index", "--no-assume-unchanged", "a.txt"]);
    // A new one that looks like it holds passwords is left out as ever.
    write(&copy.path.join(".env.local"), "KEY=2\n");
    write(&copy.path.join("more.txt"), "more\n");
    assert_eq!(settle_left(&copy, &settling).unwrap(), names(&[]));
    assert_eq!(
        p.done(&copy, &settling, &["logo.png"], &bat()),
        Err(names(&["old.txt"]))
    );
    std::fs::remove_file(copy.path.join("old.txt")).unwrap();
    let done = p.done(&copy, &settling, &["logo.png", "old.txt"], &bat()).unwrap();
    assert_eq!(p.head(&copy), done);
    let said = git(&p.root, &["show", "-s", "--format=%P %s", &done]);
    assert_eq!(said, format!("{line} {mine} Settle it"));
    let listed = git(&p.root, &["ls-tree", "-r", "--name-only", &done]);
    assert_eq!(
        listed.lines().collect::<Vec<_>>(),
        [".env", "a.txt", "b.txt", "logo.png", "mine.txt", "more.txt"]
    );
    assert_eq!(
        (p.show(&done, "a.txt"), p.show(&done, ".env")),
        ("both\ntwo\nthree\nfour\nFIVE".into(), "KEY=both".into())
    );
    assert_eq!(git(&copy.path, &["status", "--porcelain"]), "?? .env.local");
    // Nobody finds the marks any more, and the line takes it.
    assert!(!contains(&p.root, &done, &settling.merged).unwrap());
    assert_eq!(p.merge(&line, &done), Joined::Commit(done.clone()));
    let again = settle_done(&p.project, &copy, &settling, &[], "Settle it", &bat())
        .unwrap_err()
        .to_string();
    assert_eq!(again, "this conflict is not in the copy any more");
    settle_stop(&p.project, &copy, &settling).unwrap();
    assert_eq!(p.head(&copy), done, "there is nothing to stop");
}

/// Two people can have let a program write every file anew.
#[test]
fn a_conflict_in_many_files_is_read_to_its_end() {
    let p = lab(&[]);
    // One more than one git reads.
    let files: Vec<String> = (0..101).map(|n| format!("b{n:03}.txt")).collect();
    let side = |who: &str| {
        let text = |n: usize| format!("{}{who}\n", if n == 0 { "\0" } else { "" });
        let texts: Vec<String> = (0..files.len()).map(text).collect();
        let changes = files.iter().zip(&texts).map(|(file, text)| (&**file, Some(&**text)));
        p.on(&p.start, &changes.collect::<Vec<_>>())
    };
    let (mine, line) = (side("mine"), side("team"));
    let copy = p.copy("fix", Whose::Own, &mine);
    let settling = p.start_settling(&copy, &line, &mine);
    assert_eq!((&settling.files, &settling.choose[..]), (&files, &files[..1]));
    assert_eq!(settle_left(&copy, &settling).unwrap(), files[1..]);
}

#[test]
fn a_conflict_that_is_given_up_leaves_the_copy_as_it_was() {
    let p = lab(&[("b.txt", "b\n"), ("old.txt", "old\n"), ("away.txt", "away\n")]);
    let mine = p.on(&p.start, &[("a.txt", Some("mine\n")), ("old.txt", None)]);
    let team = [
        ("a.txt", Some("team\n")),
        ("old.txt", Some("newer\n")),
        ("b.txt", Some("B\n")),
        ("away.txt", None),
        ("new.txt", Some("new\n")),
    ];
    let line = p.on(&p.start, &team);
    let copy = p.copy("fix", Whose::Own, &mine);
    // A change that is not committed yet, in a file that nobody else changes.
    write(&copy.path.join("own.txt"), "own\n");
    let state = || {
        (
            p.head(&copy),
            git(&copy.path, &["status", "--porcelain"]),
            read(&copy.path.join("a.txt")),
        )
    };
    let before = state();
    let settling = p.start_settling(&copy, &line, &mine);
    assert_eq!(settling.files, names(&["a.txt", "old.txt"]));
    write(&copy.path.join("a.txt"), "half done\n");
    write(&copy.path.join("old.txt"), "half done\n");
    let stop = || settle_stop(&p.project, &copy, &settling).map_err(|e| e.to_string());
    // What is written elsewhere is not a part of the conflict.
    write(&copy.path.join("b.txt"), "mine\n");
    let lost = "changes that are not committed would be lost: ";
    assert_eq!(stop(), Err(format!("{lost}b.txt")));
    assert_eq!(read(&copy.path.join("a.txt")), "half done\n", "nothing is done then");
    git(&copy.path, &["checkout", "-q", "--", "b.txt"]);
    write(&copy.path.join("away.txt"), "mine\n");
    assert_eq!(stop(), Err(format!("{lost}away.txt")));
    std::fs::remove_file(copy.path.join("away.txt")).unwrap();
    stop().unwrap();
    assert_eq!(state(), before);
    assert_eq!(
        (read(&copy.path.join("own.txt")), read(&copy.path.join("away.txt"))),
        ("own\n".into(), "away\n".into())
    );
    stop().unwrap();

    // Somebody has committed on top of the marks: to settle it is the way, and the marks do not
    // get into the new commit's past.
    let settling = p.start_settling(&copy, &line, &mine);
    write(&copy.path.join("a.txt"), "both\n");
    git(&copy.path, &["commit", "-q", "-a", "-m", "By hand"]);
    let why = settle_stop(&p.project, &copy, &settling).unwrap_err().to_string();
    assert!(why.contains("new commits on top of the conflict"), "{why}");
    let done = p.done(&copy, &settling, &["old.txt"], &bat()).unwrap();
    assert!(!contains(&p.root, &done, &settling.merged).unwrap());
    assert_eq!(
        (p.show(&done, "a.txt"), p.show(&done, "own.txt")),
        ("both".into(), "own".into())
    );
}

#[test]
fn a_conflict_that_cannot_be_begun_changes_nothing() {
    let p = lab(&[(".gitignore", ".env\n"), (".claude/settings.json", "{}\n")]);
    let mine = p.on(
        &p.start,
        &[
            ("a.txt", Some("mine\n")),
            (".claude/settings.json", Some("{ \"a\": 1 }\n")),
        ],
    );
    let team = [
        ("a.txt", Some("team\n")),
        (".claude/settings.json", Some("{ \"b\": 1 }\n")),
        (".env", Some("KEY=team\n")),
    ];
    let line = p.on(&p.start, &team);
    let copy = p.copy("fix", Whose::Agent, &mine);
    let start = |line: &str, offered: &str| {
        let mut asked = 0;
        let begun = settle_start(&p.project, &copy, line, offered, &mut |_| {
            asked += 1;
            Ok(())
        });
        (begun.unwrap().unwrap_err(), asked)
    };
    // Its file that git ignores would be gone.
    write(&copy.path.join(".env"), "KEY=mine\n");
    let (why, asked) = start(&line, &mine);
    assert_eq!(
        why,
        "the branch brings files where others lie here that git does not have: .env"
    );
    assert_eq!(
        (asked, p.head(&copy), read(&copy.path.join(".env"))),
        (1, mine.clone(), "KEY=mine\n".into())
    );
    std::fs::remove_file(copy.path.join(".env")).unwrap();
    let fits = p.on(&p.start, &[("c.txt", Some("c"))]);
    assert_eq!(start(&fits, &mine), ("the changes fit together now".to_string(), 0));
    let other = p.on(&p.start, &[("a.txt", Some("other\n"))]);
    assert_eq!(
        start(&line, &other),
        ("it has commits that are not in the branch yet".to_string(), 0)
    );
    // It cannot be written down, so it does not begin.
    let begun = settle_start(&p.project, &copy, &line, &mine, &mut |_| bail!("the disk is full"));
    assert_eq!(begun.unwrap_err().to_string(), "the disk is full");
    assert_eq!(p.head(&copy), mine);

    // An agent does not settle what says how agents work.
    let settling = p.start_settling(&copy, &line, &mine);
    write(&copy.path.join("a.txt"), "both\n");
    write(&copy.path.join(".claude/settings.json"), "{ \"a\": 1, \"b\": 1 }\n");
    assert_eq!(
        p.done(&copy, &settling, &[], &agent()),
        Err(names(&[".claude/settings.json"]))
    );
    let done = p.done(&copy, &settling, &[], &bat()).unwrap();
    assert_eq!(p.show(&done, ".claude/settings.json"), "{ \"a\": 1, \"b\": 1 }");
}

#[test]
fn a_copy_goes_only_when_nothing_of_it_is_lost() {
    let p = lab(&[(".gitignore", ".env\nout/\n*.log\n")]);
    let copy = p.copy("fix", Whose::Own, &p.start);
    let remove = |line: Option<&str>| remove_copy(&p.project, &copy, line).map_err(|e| e.to_string());
    // Git says nothing of what is changed here.
    for told in ["assume-unchanged", "skip-worktree"] {
        git(&copy.path, &["update-index", &format!("--{told}"), "a.txt"]);
        write(&copy.path.join("a.txt"), "mine\n");
        let why = "git was told not to look at files of the copy, so nobody knows whether they are changed: a.txt";
        assert_eq!(remove(None), Err(why.into()));
        git(&copy.path, &["update-index", &format!("--no-{told}"), "a.txt"]);
        git(&copy.path, &["checkout", "-q", "--", "a.txt"]);
    }
    write(&copy.path.join("b.txt"), "b\n");
    assert_eq!(
        remove(None),
        Err("the copy has changes that are not committed: b.txt".into())
    );
    let mine = p.commit_all(&copy).unwrap().commit.unwrap();
    let only = "the copy has commits that nobody else has: send them first";
    assert_eq!(remove(None), Err(only.into()));
    assert_eq!(remove(Some(&p.start)), Err(only.into()));
    // Another branch in it with a commit, which stays, and one without a branch, which nobody would
    // find again.
    let line = p.on(&mine, &[("c.txt", Some("c"))]);
    git(&copy.path, &["switch", "-q", "--detach"]);
    git(&copy.path, &["commit", "-q", "--allow-empty", "-m", "Alone"]);
    assert_eq!(remove(Some(&line)), Err(only.into()));
    git(&copy.path, &["switch", "-q", &copy.branch]);
    write(&copy.path.join(".env"), "KEY=1\n");
    write(&copy.path.join("x.log"), "x\n");
    write(&copy.path.join("out/x"), "x\n");
    assert!(remove(Some(&line))
        .unwrap_err()
        .contains("that are nowhere else: .env."));
    write(&p.root.join(".env"), "KEY=1\n");
    git(&p.root, &["worktree", "lock", copy.path.to_str().unwrap()]);
    assert!(remove(Some(&line))
        .unwrap_err()
        .starts_with("git could not remove the copy: "));
    git(&p.root, &["worktree", "unlock", copy.path.to_str().unwrap()]);
    assert_eq!(p.head(&copy), mine);
    remove(Some(&line)).unwrap();
    assert!(!copy.path.exists());
    assert!(!try_git(&p.root, &["rev-parse", "--verify", "--quiet", "argus/fix"], &[]).0);
    assert_eq!(
        git(&p.root, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );

    // An open commit has it as well. And somebody has deleted the folder.
    let copy = p.copy("fix", Whose::Own, &mine);
    let lane = Lane::new("w_1", "b_1").unwrap();
    let open = Move {
        name: lane.open(MEMBER, &mine).unwrap(),
        from: None,
        to: Some(mine.clone()),
    };
    assert!(move_refs(&p.root, &[open]).unwrap());
    std::fs::remove_dir_all(&copy.path).unwrap();
    remove_copy(&p.project, &copy, None).unwrap();
    assert!(!try_git(&p.root, &["rev-parse", "--verify", "--quiet", "argus/fix"], &[]).0);
    assert!(!git(&p.root, &["worktree", "list"]).contains("fix"));
    remove_copy(&p.project, &copy, None).unwrap();

    // Never the user's own folder or branch.
    let own = Copy {
        path: p.root.clone(),
        branch: "main".into(),
    };
    assert!(remove_copy(&p.project, &own, None)
        .unwrap_err()
        .to_string()
        .contains("is not a branch of a copy"));
    let own = Copy {
        branch: "argus/main".into(),
        ..own
    };
    assert!(remove_copy(&p.project, &own, None)
        .unwrap_err()
        .to_string()
        .contains("is the main folder of"));
    assert!(p.root.join("a.txt").exists());
}

#[test]
fn only_one_changes_a_repository_at_a_time() {
    use crate::quiet::hold;
    let p = lab(&[]);
    let second = p.dir.join("second");
    git(
        &p.root,
        &["worktree", "add", "-q", "--detach", second.to_str().unwrap()],
    );
    let held = hold(&p.root, Duration::ZERO).unwrap();
    // The one who has it gets it again, also by another of its folders.
    drop(hold(&second, Duration::ZERO).unwrap());
    let elsewhere = |wait: Duration| {
        let root = p.root.clone();
        std::thread::spawn(move || hold(&root, wait).map(|_| Instant::now()))
    };
    assert!(elsewhere(Duration::from_millis(50)).join().unwrap().is_none());
    let waits = elsewhere(Duration::from_secs(20));
    std::thread::sleep(Duration::from_millis(200));
    let given_back = Instant::now();
    drop(held);
    assert!(waits.join().unwrap().unwrap() >= given_back);
    assert!(elsewhere(Duration::ZERO).join().unwrap().is_some(), "nobody has it now");
    assert!(hold(&p.dir, Duration::ZERO).is_none(), "no repository");
}

#[cfg(target_os = "macos")]
#[test]
fn a_copy_gets_the_packages_that_fit() {
    let p = lab(&[
        (".gitignore", "node_modules/\n"),
        ("package-lock.json", "{ \"a\": 1 }\n"),
        ("apps/web/package.json", "{}\n"),
        ("apps/api/yarn.lock", "a\n"),
        ("docs/node_modules_are_not_here.md", "x\n"),
    ]);
    for folder in ["", "apps/web/", "apps/api/", "gone/"] {
        write(&p.root.join(format!("{folder}node_modules/cart/index.js")), "one\n");
    }
    std::os::unix::fs::symlink("../cart/index.js", p.root.join("node_modules/link")).unwrap();
    let there = |copy: &Copy, folder: &str| copy.path.join(folder).join("node_modules/cart/index.js").exists();
    let copy = p.copy("fix", Whose::Own, &p.start);
    assert!(there(&copy, "") && there(&copy, "apps/web") && there(&copy, "apps/api") && !there(&copy, "gone"));
    assert_eq!(
        std::fs::read_link(copy.path.join("node_modules/link")).unwrap(),
        Path::new("../cart/index.js")
    );
    assert_eq!(look(&p.project, &copy).unwrap().dirty, 0);
    // What is changed in one is not changed in the other.
    write(&copy.path.join("node_modules/cart/index.js"), "two\n");
    assert_eq!(read(&p.root.join("node_modules/cart/index.js")), "one\n");
    // Another lock file, other packages.
    let newer = p.on(&p.start, &[("package-lock.json", Some("{ \"a\": 2 }\n"))]);
    let copy = p.copy("fix", Whose::Agent, &newer);
    assert!(!there(&copy, "") && !there(&copy, "apps/web") && there(&copy, "apps/api"));
    // Where git does not ignore them they would be new files of the branch.
    let newer = p.on(&p.start, &[(".gitignore", Some("x\n"))]);
    assert!(!there(&p.copy("other", Whose::Own, &newer), ""));
}

#[test]
fn what_is_given_up_is_kept_and_what_stays_is_as_it_was() {
    let p = lab(&[(".env", "KEY=1\n"), ("b.txt", "b\n"), ("gone.txt", "g\n")]);
    let copy = p.copy("fix", Whose::Agent, &p.start);
    write(&copy.path.join(".env"), "KEY=2\n");
    write(&copy.path.join(".env.local"), "KEY=3\n");
    write(&copy.path.join("b.txt"), "B\n");
    write(&copy.path.join("src/new.txt"), "new\n");
    std::fs::remove_file(copy.path.join("gone.txt")).unwrap();
    git(&copy.path, &["add", "b.txt"]);
    let stay = super::undo::undo(&p.project, &copy, false).unwrap();
    let kept = |file: &str| try_git(&p.root, &["show", &format!("refs/argus/undone/fix-agent:{file}")], &[]);
    assert_eq!(kept("b.txt").1, "B");
    assert_eq!(kept("src/new.txt").1, "new");
    assert!(!kept("gone.txt").0);
    assert_eq!(read(&copy.path.join("b.txt")), "b\n");
    assert_eq!(read(&copy.path.join("gone.txt")), "g\n");
    assert!(!copy.path.join("src").exists());
    assert_eq!(stay, [".env", ".env.local"]);
    assert_eq!(read(&copy.path.join(".env.local")), "KEY=3\n");
    assert_eq!(
        read(&copy.path.join(".env")),
        "KEY=2\n",
        "it was said that this one stays"
    );
    assert_eq!(git(&copy.path, &["status", "--porcelain"]), " M .env\n?? .env.local");
}

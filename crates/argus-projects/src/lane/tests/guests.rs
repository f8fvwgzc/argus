//! What the agents of other members get: a copy without packages, and a folder to read in.

use super::*;
use crate::hands::Hands;

fn worktrees(root: &Path) -> usize {
    git(root, &["worktree", "list", "--porcelain"])
        .matches("worktree ")
        .count()
}

#[test]
fn a_copy_for_a_guest_has_its_name_and_no_packages() {
    let p = lab(&[("package-lock.json", "{}"), (".gitignore", "node_modules\n")]);
    write(&p.root.join("node_modules/a/index.js"), "1");
    let make = |member: &str| make_guest_copy(&p.project, &p.data, "fix-login", member, &p.start, &|_| Ok(()));
    let copy = make("bat").unwrap();
    assert_eq!(copy.branch, "argus/fix-login-bat-agent");
    assert!(copy.path.ends_with("cart-demo/fix-login-bat-agent") && copy.path.join("a.txt").is_file());
    assert!(!copy.path.join("node_modules").exists());
    // Two members of one name do not get one folder.
    assert_eq!(make("bat").unwrap().branch, "argus/fix-login-bat-agent-2");
    for name in ["../bat", "Bat Erdene", "", "-x"] {
        assert!(make(name).is_err(), "{name}");
    }
    remove_copy(&p.project, &copy, Some(&p.start)).unwrap();
    assert!(!copy.path.exists());
}

#[test]
fn a_copy_that_was_not_made_to_its_end_can_be_taken_away() {
    let p = lab(&[]);
    let known = std::cell::RefCell::new(None);
    let keep = |copy: &Copy| {
        *known.borrow_mut() = Some(copy.clone());
        assert!(!copy.path.exists(), "it is known before it is there");
        Ok(())
    };
    let made = make_guest_copy(&p.project, &p.data, "fix-login", "bat", &p.start, &keep).unwrap();
    assert_eq!(known.borrow().as_ref(), Some(&made));
    let back = || take_back_copy(&p.project, &made, &p.start).unwrap();
    let is_gone = || !made.path.exists() && worktrees(&p.root) == 1 && !git(&p.root, &["branch"]).contains("argus/");
    // Some files are there, and nothing of it is there any more.
    std::fs::remove_file(made.path.join("a.txt")).unwrap();
    back();
    assert!(is_gone());
    back();
    // Only the folder, and a folder that somebody else put there.
    std::fs::create_dir_all(&made.path).unwrap();
    back();
    assert!(is_gone());
    write(&made.path.join("mine.txt"), "mine");
    back();
    assert_eq!(read(&made.path.join("mine.txt")), "mine");
    let refused = make_guest_copy(&p.project, &p.data, "x", "bat", &p.start, &|_| anyhow::bail!("no"));
    assert!(refused.is_err() && worktrees(&p.root) == 1);
}

#[test]
fn the_list_of_a_project_has_no_folder_of_a_guest_until_it_is_left_there() {
    let p = lab(&[]);
    let own = make_copy(&p.project, &p.data, "fix-login", Whose::Own, &p.start).unwrap();
    let copy = make_guest_copy(&p.project, &p.data, "fix-login", "bat", &p.start, &|_| Ok(())).unwrap();
    ready_to_read(&p.project, &p.data, "w-cart", &p.start).unwrap();
    assert_eq!(worktrees(&p.root), 4);
    let graphs = || {
        vec![crate::Graph {
            root: p.root.clone(),
            files: 1,
            symbols: 1,
        }]
    };
    let ctx = crate::Context {
        codex_home: None,
        graphs: &graphs,
        stored: &crate::NoShelf,
    };
    let listed = || {
        let all = crate::Projects::new().infos(&ctx);
        let real = |folder: &PathBuf| folder.canonicalize().unwrap();
        all[0].worktrees.iter().map(real).collect::<Vec<_>>()
    };
    let (main, his) = (p.root.canonicalize().unwrap(), own.path.canonicalize().unwrap());
    assert_eq!(listed(), [main, his]);
    leave_copy(&p.root, &copy).unwrap();
    assert!(listed().contains(&copy.path.canonicalize().unwrap()) && listed().len() == 3);
    assert!(leave_copy(&p.root, &own).is_err(), "it never was one for others");
}

#[test]
fn the_name_of_a_guest_stands_in_its_commit_whatever_git_knows_here() {
    let p = lab(&[]);
    git(&p.root, &["config", "user.name", "Saraa"]);
    git(&p.root, &["config", "user.email", "saraa@example.com"]);
    let copy = make_guest_copy(&p.project, &p.data, "fix-login", "bat", &p.start, &|_| Ok(())).unwrap();
    write(&copy.path.join("b.txt"), "new\n");
    let by = Author {
        always: true,
        ..agent()
    };
    let made = commit_all(&p.project, &copy, &p.data, "Work", &by).unwrap();
    let who = git(&p.root, &["log", "-1", "--format=%an <%ae> %cn", &made.commit.unwrap()]);
    assert_eq!(who, "Bat <bat@argus.invalid> Bat");
}

#[test]
fn a_folder_to_read_in_is_made_moved_and_taken_away() {
    let p = lab(&[]);
    let next = commit_on(&p.root, &[&p.start], "Second", &[("b.txt", Some("b"))]);
    let ready = |at: &str| ready_to_read(&p.project, &p.data, "w1-r1", at);
    let folder = ready(&p.start).unwrap();
    assert_eq!(folder, reading_folder(&p.data, "w1-r1"));
    assert!(folder.join("a.txt").is_file() && !folder.join("b.txt").exists());
    assert_eq!(worktrees(&p.root), 2);
    // What somebody typed in it does not stop it.
    write(&folder.join("a.txt"), "typed");
    assert_eq!(ready(&next).unwrap(), folder);
    assert!(read(&folder.join("a.txt")).starts_with("one") && folder.join("b.txt").is_file());
    assert_eq!(readings(&p.data), ["w1-r1"]);
    assert!(Hands::new(&p.project, &folder, None, &next, false).is_ok());

    // A program that was ended in the middle leaves a part of it.
    std::fs::remove_file(folder.join(".git")).unwrap();
    assert_eq!(ready(&p.start).unwrap(), folder);
    assert_eq!(worktrees(&p.root), 2);
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(ready(&p.start).unwrap().join("a.txt").is_file());

    remove_reading(&p.data, "w1-r1").unwrap();
    remove_reading(&p.data, "w1-r1").unwrap();
    assert!(readings(&p.data).is_empty());
    assert_eq!(worktrees(&p.root), 1);
    assert_eq!(git(&p.root, &["status", "--porcelain"]), "");
    for name in ["", "..", "a/b", "A"] {
        assert!(ready_to_read(&p.project, &p.data, name, &p.start).is_err(), "{name}");
        assert!(remove_reading(&p.data, name).is_err(), "{name}");
    }
}

#[test]
fn a_folder_to_read_in_goes_when_its_repository_is_gone() {
    let p = lab(&[]);
    ready_to_read(&p.project, &p.data, "w1-r1", &p.start).unwrap();
    std::fs::remove_dir_all(&p.root).unwrap();
    remove_reading(&p.data, "w1-r1").unwrap();
    assert!(readings(&p.data).is_empty());
}

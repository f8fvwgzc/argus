//! Which folders are checkouts of their own: a clone and a git worktree have
//! files of their own branch, wherever they lie.

use std::path::{Path, PathBuf};

/// True for the top folder of a clone, a worktree or a submodule.
pub fn is_checkout(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// True for a submodule, which is a part of the checkout around it: its `.git`
/// is a file that names `<.git of that>/modules/<name>`. The one of a worktree
/// ends in `worktrees/<name>`, also when it is a worktree of a submodule.
///
/// A clone that was made a submodule where it lay keeps its own `.git` folder;
/// the `.gitmodules` of the checkout around it names it.
pub fn is_submodule(dir: &Path) -> bool {
    let git = dir.join(".git");
    if !git.is_dir() {
        return text_of(&git).is_some_and(|link| link.rfind("/modules/") > link.rfind("/worktrees/"));
    }
    let around = dir.ancestors().skip(1).find(|above| is_checkout(above));
    around.is_some_and(|around| named_submodules(around).iter().any(|named| named == dir))
}

/// The text of a plain file. To open a named pipe would wait for ever for somebody to write in it.
fn text_of(path: &Path) -> Option<String> {
    path.is_file().then(|| std::fs::read_to_string(path).ok())?
}

/// The folders that the `.gitmodules` of the checkout at `dir` names.
fn named_submodules(dir: &Path) -> Vec<PathBuf> {
    let list = text_of(&dir.join(".gitmodules")).unwrap_or_default();
    let path = |line: &str| {
        let path = line.trim().strip_prefix("path")?.trim_start().strip_prefix('=')?;
        Some(dir.join(path.trim()))
    };
    list.lines().filter_map(path).collect()
}

/// The submodules of the checkout at `dir` that have their files here, and those inside of
/// them. `dir` is named without links; git has no submodule behind a link either.
pub(crate) fn submodules(dir: &Path) -> Vec<PathBuf> {
    let mut found = named_submodules(dir);
    found.retain(|at| at.starts_with(dir) && at != dir && is_checkout(at) && is_submodule(at));
    found.retain(|at| at.canonicalize().is_ok_and(|real| real == *at));
    let inner: Vec<PathBuf> = found.iter().flat_map(|at| submodules(at)).collect();
    found.extend(inner);
    found
}

/// The main checkout of the repository that `dir` is a checkout of, or `dir` itself
/// when that cannot be told. Read from the files of git, without a call of it.
pub fn main_checkout(dir: &Path) -> PathBuf {
    // In a worktree `.git` is a file that names its own folder in the repository,
    // where `commondir` leads to the one all worktrees share.
    let shared = || {
        let link = text_of(&dir.join(".git"))?;
        let own = dir.join(link.trim().strip_prefix("gitdir:")?.trim());
        let common = text_of(&own.join("commondir"))?;
        let common = own.join(common.trim()).canonicalize().ok()?;
        let main = common.parent()?.to_path_buf();
        (common.file_name()? == ".git").then_some(main)
    };
    shared().unwrap_or_else(|| dir.to_path_buf())
}

/// True when `path` is in another checkout than the one at `root`, inside of it:
/// a worktree or a clone that somebody keeps there. Never for a root that is no
/// checkout itself: a folder that only holds repositories is one of them all.
pub fn is_in_other_checkout(root: &Path, path: &Path) -> bool {
    let mut inside = path.ancestors().take_while(|dir| *dir != root);
    path.starts_with(root) && is_checkout(root) && inside.any(|dir| is_checkout(dir) && !is_submodule(dir))
}

/// True for a checkout with another one around it.
pub(crate) fn is_inside_another(root: &Path) -> bool {
    is_checkout(root) && !is_submodule(root) && root.ancestors().skip(1).any(is_checkout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_submodule_is_told_from_a_worktree_and_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(
            root.join(".gitmodules"),
            "[submodule \"old\"]\n\tpath = libs/old\n\turl = ../old.git\n",
        )
        .unwrap();
        let with_link = |name: &str, link: &str| {
            let at = root.join(name);
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join(".git"), link).unwrap();
            at
        };
        for (name, link, submodule) in [
            ("a", "gitdir: ../.git/modules/a\n", true),
            ("b", "gitdir: /src/shop/.git/worktrees/b\n", false),
            // A submodule of a worktree, and a worktree of a submodule.
            ("c", "gitdir: /src/shop/.git/worktrees/b/modules/c\n", true),
            ("d", "gitdir: /src/shop/.git/modules/c/worktrees/d\n", false),
        ] {
            let at = with_link(name, link);
            assert_eq!(is_submodule(&at), submodule, "{link}");
            assert_eq!(is_in_other_checkout(root, &at.join("src/x.rs")), !submodule, "{link}");
        }
        // Nobody writes in a named pipe, so to read it would wait for ever.
        #[cfg(unix)]
        {
            let at = root.join("pipe");
            fs::create_dir(&at).unwrap();
            for pipe in [".git", ".gitmodules"] {
                let made = std::process::Command::new("mkfifo").arg(at.join(pipe)).status();
                assert!(made.unwrap().success());
            }
            assert!(is_checkout(&at) && !is_submodule(&at));
            assert_eq!(main_checkout(&at), at);
            assert_eq!(submodules(&at), [""; 0].map(PathBuf::from));
        }
        for (name, submodule) in [("libs/old", true), ("libs/older", false), ("old", false)] {
            let at = root.join(name);
            fs::create_dir_all(at.join(".git")).unwrap();
            assert_eq!(is_submodule(&at), submodule, "{name}");
        }
        assert!(!is_in_other_checkout(root, root), "the root is itself");
        assert!(!is_in_other_checkout(root, &root.join("src/x.rs")));
        assert!(!is_in_other_checkout(root, Path::new("/")), "a folder above");
        // Without a `.git` of its own the folder only holds them.
        fs::remove_dir(root.join(".git")).unwrap();
        assert!(!is_in_other_checkout(root, &root.join("b")));
    }
}

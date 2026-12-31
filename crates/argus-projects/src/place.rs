//! A checkout and the place where its repository keeps what belongs to it, found from the
//! repository's side.
//!
//! In a worktree lies a file `.git` that says where its repository is, and whoever works there
//! can write another one: an agent may write everything in its folder. Git that is started there
//! goes where the file says. It then takes its settings from there, which can name programs, and
//! lists, stages and commits what lies in any folder of the user's. So nobody here asks the
//! folder. The repository has a note of every worktree that was made for it; the folder has to be
//! in one of them, its file has to say what git wrote into it, and git is told both places with
//! every call.

use crate::git;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What git writes into these files is one path.
const MAX_NOTE: u64 = 8 * 1024;
/// Lies in the entry of a checkout that Argus made for the agents of other members.
const FOR_OTHERS: &str = "argus-for-others";
/// What stands in it when the workspace is gone and the folder is still there.
const LEFT: &str = "left\n";

/// Where git said that the repository of a main folder is, for the looks that come every few
/// seconds: by which `.git` it was found, its device and number, and when.
type Found = (PathBuf, (u64, u64), Instant);
static FOUND: LazyLock<Mutex<HashMap<PathBuf, Found>>> = LazyLock::new(Mutex::default);
/// So long that holds.
const HOLDS: Duration = Duration::from_secs(60);
/// Main folders that are remembered.
const KEPT: usize = 256;

pub(crate) const CHANGED: &str =
    "somebody changed the file .git in this folder, so Argus does not use it any more: remove the \
                       copy and make a new one";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    /// The top folder of the checkout, without links.
    pub folder: PathBuf,
    /// Where its index is and the note of what is checked out: `<common>/worktrees/<name>`, or
    /// `common` for the main one.
    pub entry: PathBuf,
    /// Where the commits, the branches and the settings are, which all checkouts share.
    pub common: PathBuf,
}

/// The path in a note of git's, without what stands before it.
fn noted(file: &Path, front: &str) -> Option<PathBuf> {
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_NOTE {
        return None;
    }
    let text = std::fs::read_to_string(file).ok()?;
    let path = text.strip_prefix(front)?.trim_end_matches(['\n', '\r']);
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Whether the agents of other members work in the worktree `folder`, so that it is not in a list
/// of this user's own ones. One that was left to the user ([`Place::note_left`]) is in it: nothing
/// else shows it. Only its own files are read.
pub(crate) fn is_hidden(folder: &Path) -> bool {
    let entry = noted(&folder.join(".git"), "gitdir: ");
    let note = entry.and_then(|entry| std::fs::read_to_string(entry.join(FOR_OTHERS)).ok());
    note.is_some_and(|note| note != LEFT)
}

/// Why the copy `folder` cannot be used, when the repository it was made in is not where it was:
/// somebody moved that one, or cloned it again.
pub(crate) fn left_behind(folder: &Path) -> Option<String> {
    let to = noted(&folder.join(".git"), "gitdir: ")?;
    let is_entry = to
        .parent()
        .is_some_and(|all| all.file_name() == Some(OsStr::new("worktrees")))
        && to.is_absolute()
        && !to.starts_with(folder)
        && !to.to_string_lossy().contains('\n');
    let is_gone = || to.symlink_metadata().is_err_and(|e| e.kind() == ErrorKind::NotFound);
    (is_entry && is_gone()).then(|| {
        format!(
            "this copy belongs to a repository folder that is no longer there. Your files are still in {}. Take \
             what you need, delete that folder, then make a new copy",
            folder.display()
        )
    })
}

/// The folder that the checkouts of the repository of `root` share.
fn shared_by(root: &Path) -> Result<PathBuf> {
    git::common_dir(root).ok_or_else(|| anyhow!("{} is no git repository", root.display()))
}

impl Place {
    /// The checkout `folder` of the repository that `root` is a checkout of. An error when the
    /// repository has no note of it, and when the file `.git` in it says something else than git
    /// wrote there.
    pub(crate) fn of(root: &Path, folder: &Path) -> Result<Place> {
        Place::known(root, folder)?.checked()
    }

    /// The same for a look that comes every few seconds: git is asked where the repository of
    /// `root` is once in a minute, and when there is another one. All that can be written in
    /// `folder` is compared each time.
    pub(crate) fn for_a_look(root: &Path, folder: &Path) -> Result<Place> {
        let found = || FOUND.lock().unwrap_or_else(PoisonError::into_inner);
        let git_dir = root.join(".git").symlink_metadata().ok().filter(|meta| meta.is_dir());
        let Some(by) = git_dir.map(|meta| (meta.dev(), meta.ino())) else {
            return Place::of(root, folder);
        };
        let known = found().get(root).cloned();
        let common = match known.filter(|(_, known, at)| *known == by && at.elapsed() < HOLDS) {
            Some((common, _, _)) => common,
            None => {
                let common = shared_by(root)?;
                let mut found = found();
                if found.len() >= KEPT {
                    found.clear();
                }
                found.insert(root.to_path_buf(), (common.clone(), by, Instant::now()));
                common
            }
        };
        Place::within(common, root, folder)?.checked()
    }

    /// An error with the reason unless the file `.git` in the folder leads to the entry.
    pub(crate) fn checked(self) -> Result<Place> {
        match self.points_back() {
            true => Ok(self),
            false => Err(left_behind(&self.folder).map_or_else(|| anyhow!(CHANGED), anyhow::Error::msg)),
        }
    }

    /// The same without a look at the file `.git` in it.
    pub(crate) fn known(root: &Path, folder: &Path) -> Result<Place> {
        Place::within(shared_by(root)?, root, folder)
    }

    /// The checkout `folder` of the repository in `common`, of which `root` is one too.
    fn within(common: PathBuf, root: &Path, folder: &Path) -> Result<Place> {
        let no = || anyhow!("{} is not a worktree of this repository", folder.display());
        // A link can lead somewhere else tomorrow.
        if folder.symlink_metadata().map_or(true, |meta| !meta.is_dir()) {
            return Err(no());
        }
        let here = folder.canonicalize().map_err(|_| no())?;
        let entries = std::fs::read_dir(common.join("worktrees"));
        let found = entries
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|entry| {
                let Some(file) = noted(&entry.join("gitdir"), "") else {
                    return false;
                };
                // From where the note lies, when it is no full path.
                let file = entry.join(file);
                let of = file.parent().and_then(|dir| dir.canonicalize().ok());
                file.file_name() == Some(OsStr::new(".git")) && of.as_ref() == Some(&here)
            });
        let entry = match found {
            Some(entry) => {
                let shared = noted(&entry.join("commondir"), "").and_then(|to| entry.join(to).canonicalize().ok());
                if shared.as_ref() != Some(&common) {
                    bail!("{CHANGED}");
                }
                entry
            }
            None => {
                let main = git::repo_of(root).filter(|repo| repo.toplevel.canonicalize().is_ok_and(|top| top == here));
                main.ok_or_else(|| left_behind(folder).map_or_else(no, anyhow::Error::msg))?;
                common.clone()
            }
        };
        Ok(Place {
            folder: here,
            entry,
            common,
        })
    }

    /// Whether the repository has a note of a worktree at `folder`, which is not there any more.
    pub(crate) fn known_gone(root: &Path, folder: &Path) -> bool {
        let entries = git::common_dir(root).and_then(|common| std::fs::read_dir(common.join("worktrees")).ok());
        let mut entries = entries.into_iter().flatten().flatten().map(|entry| entry.path());
        entries.any(|entry| noted(&entry.join("gitdir"), "").is_some_and(|file| file == folder.join(".git")))
    }

    /// Whether this is the checkout that has no note, as the repository itself lies in it.
    pub(crate) fn is_main(&self) -> bool {
        self.entry == self.common
    }

    /// Whether the file `.git` in the folder leads to the entry, as git wrote it.
    pub(crate) fn points_back(&self) -> bool {
        let file = self.folder.join(".git");
        if self.is_main() {
            return file.canonicalize().is_ok_and(|real| real == self.common) || noted(&file, "gitdir: ").is_some();
        }
        let Some(to) = noted(&file, "gitdir: ") else {
            return false;
        };
        // By a way through the folder itself it could lead somewhere else in a moment.
        let outside = match to.is_absolute() {
            true => !to.starts_with(&self.folder),
            false => to.starts_with(".."),
        };
        outside
            && self
                .folder
                .join(&to)
                .canonicalize()
                .is_ok_and(|real| real == self.entry)
    }

    /// Note beside the index that only others work in this checkout: git then starts no program
    /// for its files, also none of the account's settings. Nobody who works in the folder reaches
    /// that note, and it goes with the checkout.
    pub(crate) fn is_for_others(&self) -> bool {
        !self.is_main() && self.entry.join(FOR_OTHERS).symlink_metadata().is_ok()
    }

    pub(crate) fn note_for_others(&self) -> Result<()> {
        if self.is_main() {
            bail!("{} is not a worktree", self.folder.display());
        }
        std::fs::write(self.entry.join(FOR_OTHERS), "").context("cannot write a note into the repository")
    }

    /// Nobody works here for others any more, but it has files that nobody sent. No program of the
    /// account runs for them now either.
    pub(crate) fn note_left(&self) -> Result<()> {
        if !self.is_for_others() {
            bail!("{} is not a folder for others", self.folder.display());
        }
        std::fs::write(self.entry.join(FOR_OTHERS), LEFT).context("cannot write a note into the repository")
    }

    /// The variables that tell git both places.
    pub(crate) fn variables(&self) -> [(&'static str, &OsStr); 2] {
        [
            ("GIT_DIR", self.entry.as_os_str()),
            ("GIT_WORK_TREE", self.folder.as_os_str()),
        ]
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn git(dir: &Path, args: &[&str]) {
        let me = ["-c", "user.name=Bat", "-c", "user.email=bat@example.com"];
        git::run(dir, &[&me, args].concat()).unwrap();
    }

    #[test]
    fn a_look_asks_git_once_where_the_repository_is_until_there_is_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (repo, copy) = (root.join("cart-demo"), root.join("copy"));
        let make = || {
            git(&root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "First"]);
        };
        make();
        git(&repo, &["worktree", "add", "-q", "-b", "fix", copy.to_str().unwrap()]);
        let place = Place::for_a_look(&repo, &copy).unwrap();
        assert_eq!(place, Place::of(&repo, &copy).unwrap());
        let before = git::copies::started();
        assert_eq!(Place::for_a_look(&repo, &copy).unwrap(), place);
        assert_eq!(git::copies::started(), before, "it is known");
        // The file in the copy is compared each time.
        let file = copy.join(".git");
        let was = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("gitdir: {}\n", repo.join(".git").display())).unwrap();
        let why = || Place::for_a_look(&repo, &copy).unwrap_err().to_string();
        assert!(why().contains("somebody changed the file .git"));
        std::fs::write(&file, was).unwrap();
        // Another repository in the same folder has no note of the copy.
        std::fs::rename(repo.join(".git"), root.join("old")).unwrap();
        make();
        let gone = format!(
            "this copy belongs to a repository folder that is no longer there. Your files are still in {}. Take what \
             you need, delete that folder, then make a new copy",
            copy.display()
        );
        assert_eq!(why(), gone);
        // Or the repository itself got another place.
        std::fs::rename(root.join("old"), root.join("moved.git")).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::create_dir(&repo).unwrap();
        std::fs::rename(root.join("moved.git"), repo.join(".git")).unwrap();
        Place::of(&repo, &copy).unwrap();
        let moved = root.join("cart-moved");
        std::fs::rename(&repo, &moved).unwrap();
        for found in [Place::of(&moved, &copy), Place::for_a_look(&moved, &copy)] {
            assert_eq!(found.unwrap_err().to_string(), gone);
        }
    }

    #[test]
    fn a_checkout_is_found_from_the_repository_and_its_file_is_compared() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (repo, other) = (root.join("cart-demo"), root.join("pay-demo"));
        for repo in [&repo, &other] {
            git(&root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
            git(repo, &["commit", "-q", "--allow-empty", "-m", "First"]);
        }
        let copy = root.join("copy");
        git(&repo, &["worktree", "add", "-q", "-b", "fix", copy.to_str().unwrap()]);
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "two", root.join("two").to_str().unwrap()],
        );
        let place = Place::of(&repo, &copy).unwrap();
        assert_eq!(place.entry, repo.join(".git/worktrees/copy"));
        assert_eq!((&place.folder, &place.common), (&copy, &repo.join(".git")));
        assert!(!place.is_main() && Place::of(&repo, &repo).unwrap().is_main());
        // From another checkout of the same repository it is the same.
        assert_eq!(Place::of(&root.join("two"), &copy).unwrap(), place);
        let why = |folder: &Path| Place::of(&repo, folder).unwrap_err().to_string();
        for folder in [&other, &root, &root.join("nothing"), &copy.join("..")] {
            assert!(
                why(folder).ends_with("is not a worktree of this repository"),
                "{}",
                why(folder)
            );
        }
        symlink(&copy, root.join("link")).unwrap();
        assert!(why(&root.join("link")).ends_with("is not a worktree of this repository"));

        let file = copy.join(".git");
        let was = std::fs::read_to_string(&file).unwrap();
        // The way to the right place, as git writes it when it is set to that.
        std::fs::write(&file, "gitdir: ../cart-demo/.git/worktrees/copy\n").unwrap();
        assert_eq!(Place::of(&repo, &copy).unwrap(), place);
        symlink(repo.join(".git/worktrees/copy"), copy.join("way")).unwrap();
        for changed in [
            format!("gitdir: {}\n", other.join(".git").display()),
            format!("gitdir: {}\n", repo.join(".git").display()),
            format!("gitdir: {}\n", repo.join(".git/worktrees/two").display()),
            format!("gitdir: {}\n", copy.join("way").display()),
            "gitdir: way\n".to_string(),
            format!("{was}\n[core]\n"),
            was.replace("gitdir", "worktree"),
            String::new(),
        ] {
            std::fs::write(&file, &changed).unwrap();
            assert!(why(&copy).contains("somebody changed the file .git"), "{changed}");
        }
        std::fs::remove_file(&file).unwrap();
        assert!(why(&copy).contains("somebody changed the file .git"), "no file");
        symlink(repo.join(".git/worktrees/copy"), &file).unwrap();
        assert!(why(&copy).contains("somebody changed the file .git"), "a link");
        std::fs::remove_file(&file).unwrap();
        git(&copy, &["init", "-q"]);
        assert!(why(&copy).contains("somebody changed the file .git"), "a repository");
        std::fs::remove_dir_all(&file).unwrap();
        std::fs::write(&file, was).unwrap();
        assert_eq!(Place::of(&repo, &copy).unwrap(), place);
        std::fs::write(place.entry.join("commondir"), other.join(".git").to_str().unwrap()).unwrap();
        assert!(why(&copy).contains("somebody changed the file .git"));
    }
}

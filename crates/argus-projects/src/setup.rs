//! What a folder is to work that needs a git repository, and the step that gives it one.
//!
//! An issue of the Board is worked on in a worktree of its own, so its project needs a
//! repository with a commit. [`ground`] says how much of that a folder has, looked at anew each
//! time. [`set_up`] adds what is missing, when a person asks for it: the repository, and a
//! first commit of the files. What should not get to other people without somebody looking
//! stays out of it, as in `commit`, and so do the folders that tools fill by themselves: a note
//! inside the repository says that, no file in the folder.

use crate::actions::LIMIT;
use crate::commit::{stage_wanted, with_name, Author, LeftOut};
use crate::git;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::util::canonical;
use crate::{lock, ProjectInfo};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// So many repositories inside a folder are found.
pub(crate) const INSIDE: usize = 30;
/// So many folders are looked at for them.
const LOOKED_AT: usize = 2_000;
/// A first commit takes no more files than this: with more, the folder holds something else
/// than the code of one project.
const MOST: usize = 20_000;
/// Folders that tools make again, left out of a first commit. The last one only beside the
/// file that says what it is there for.
const MADE_BY_TOOLS: [&str; 7] = [
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".gradle",
    "target",
];
const BUILDS_INTO_TARGET: [&str; 2] = ["Cargo.toml", "pom.xml"];
/// Folders of a home that hold files of every kind.
const OF_EVERY_KIND: [&str; 9] = [
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];
const FIRST: &str = "First commit";

/// A repository that lies in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// Its folder, relative to the one it lies in, with `/` between its parts.
    pub name: String,
    pub root: PathBuf,
    /// The branch that is checked out, "" when none is or it is not known.
    pub on: String,
}

/// What a folder is to work that needs a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ground {
    /// A repository with a commit: work can start. `on` is the branch that is checked out.
    Ready { on: String },
    /// A repository without a commit.
    Empty { on: String },
    /// A folder outside git, and the repositories in it by their names.
    Plain { inside: Vec<Inside> },
    /// It is not there.
    Gone,
    /// There is a repository that no work can be done in, and why.
    Shut(String),
}

/// Whether there is something of a repository at `folder` or around it. Only looks, no git.
pub(crate) fn git_near(folder: &Path) -> bool {
    folder.ancestors().any(|dir| dir.join(".git").exists())
}

/// What `root` is now. `home`: the user's home folder. Nothing is looked for in it, in what
/// lies around it, and in its folders for files of every kind: a repository in one of them is
/// no more the one that is meant than any other.
pub fn ground(root: &Path, home: Option<&Path>) -> Ground {
    if !root.is_dir() {
        return Ground::Gone;
    }
    let said = |args: &[&str]| git::text(root, args).map(|text| text.trim().to_string());
    if git::repo_of(root).is_some() {
        let on = said(&["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
        let has = |args: &[&str]| said(args).is_some_and(|text| !text.is_empty());
        let commit = has(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            || has(&["for-each-ref", "--count=1", "--format=%(objectname)"]);
        return match commit {
            true => Ground::Ready { on },
            false => Ground::Empty { on },
        };
    }
    if root.join("HEAD").is_file() && root.join("objects").is_dir() {
        return Ground::Shut("it is a bare repository, which has no files to work on".to_string());
    }
    if git_near(root) {
        let why = git::run(root, &["rev-parse", "--show-toplevel"]).err();
        let why = why.map(|e| format!(": {e:#}")).unwrap_or_default();
        return Ground::Shut(format!("git does not open its repository{why}"));
    }
    Ground::Plain {
        inside: inside(root, home),
    }
}

/// Whether `root` holds more than one project by its place: it is the home folder, lies around
/// it, or is one of those in it for files of every kind.
pub(crate) fn is_wide(root: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|home| is_around(root, home) || is_of_every_kind(root, home))
}

/// Whether `folder` belongs to a project in `root` by its place: it lies in it, not below a folder
/// that is passed over, and `root` is none for more than one project. Both are resolved paths.
pub fn is_part(folder: &Path, root: &Path, home: Option<&Path>) -> bool {
    let Ok(rest) = folder.strip_prefix(root) else {
        return false;
    };
    let names: Vec<_> = rest.iter().map(|name| name.to_string_lossy()).collect();
    !names.is_empty() && !names.iter().any(|name| is_passed_over(name)) && !is_wide(root, home)
}

/// Whether `root` is the folder `home` or lies around it.
pub(crate) fn is_around(root: &Path, home: &Path) -> bool {
    canonical(home).starts_with(canonical(root))
}

/// Whether `root` is one of the folders in `home` that hold files of every kind.
fn is_of_every_kind(root: &Path, home: &Path) -> bool {
    let root = canonical(root);
    let name = root.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    root.parent() == Some(&canonical(home)) && OF_EVERY_KIND.contains(&name)
}

/// The repositories in `root`, by name: those directly in it, and those one folder further down.
/// None in a folder for files of every kind. A repository is not looked into, and only names and
/// one small file each are read.
pub(crate) fn inside(root: &Path, home: Option<&Path>) -> Vec<Inside> {
    if is_wide(root, home) {
        return Vec::new();
    }
    let mut left = LOOKED_AT;
    let mut found: Vec<Inside> = Vec::new();
    for (name, dir) in folders(root, &mut left) {
        if dir.join(".git").exists() {
            found.push(one_inside(name, dir));
            continue;
        }
        let below = folders(&dir, &mut left).into_iter();
        let below = below.filter(|(_, dir)| dir.join(".git").exists());
        found.extend(below.map(|(below, dir)| one_inside(format!("{name}/{below}"), dir)));
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.truncate(INSIDE);
    found
}

/// The folders in `dir` that may hold code of its own, each with its name. `left`: how many
/// more may be looked at.
fn folders(dir: &Path, left: &mut usize) -> Vec<(String, PathBuf)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found = Vec::new();
    for entry in entries {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_passed_over(&name) || entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if *left == 0 {
            break;
        }
        *left -= 1;
        found.push((name, entry.path()));
    }
    found
}

/// Whether nothing of the user's own code is looked for in a folder of this name.
pub(crate) fn is_passed_over(name: &str) -> bool {
    name.starts_with('.') || MADE_BY_TOOLS.contains(&name)
}

fn one_inside(name: String, root: PathBuf) -> Inside {
    let head = std::fs::read_to_string(root.join(".git").join("HEAD")).unwrap_or_default();
    let on = head.trim().strip_prefix("ref: refs/heads/").unwrap_or_default();
    Inside {
        name,
        on: on.to_string(),
        root,
    }
}

/// The repository at `root` as a project, read now and not from a list.
pub fn info_at(id: &str, name: &str, root: &Path) -> ProjectInfo {
    ProjectInfo {
        id: id.to_string(),
        name: name.to_string(),
        root: root.to_path_buf(),
        git: true,
        default_branch: git::default_branch(&git::refs(root)),
        worktrees: vec![root.to_path_buf()],
    }
}

/// An error with the reason when `root` is no folder that [`set_up`] may take whole.
pub fn may_set_up(root: &Path, home: Option<&Path>) -> Result<()> {
    let root = canonical(root);
    let one = "choose the folder of one project";
    let name = root.file_name().map(|name| name.to_string_lossy().into_owned());
    let Some(name) = name else {
        bail!("this is the whole disk: {one}");
    };
    if let Some(home) = home.map(canonical) {
        if home == root {
            bail!("this is your home folder, with files of every kind: {one}");
        }
        if home.starts_with(&root) {
            bail!("your home folder lies in {}: {one}", root.display());
        }
        if is_of_every_kind(&root, &home) {
            bail!("{name} holds files of every kind: {one}");
        }
    }
    let above = root.parent();
    if above == Some(Path::new("/")) || above == Some(Path::new("/Volumes")) {
        bail!("{} is a folder of the system or a whole disk: {one}", root.display());
    }
    Ok(())
}

/// What [`set_up`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetUp {
    /// The folder was made a repository.
    pub made: bool,
    /// The branch that has the first commit.
    pub on: String,
    /// The files in that commit.
    pub files: usize,
    /// What is in the folder and not in the commit, each with the reason.
    pub left_out: Vec<LeftOut>,
}

/// Why a folder of [`MADE_BY_TOOLS`] is not in the commit.
const MADE_AGAIN: &str = "tools make it again";

impl SetUp {
    /// How many files are not in the commit that the person may miss there.
    pub fn kept_out(&self) -> usize {
        self.left_out.iter().filter(|one| one.why != MADE_AGAIN).count()
    }

    /// The same for the person who asked; `name` is how they know the folder.
    pub fn text(&self, name: &str) -> String {
        let files = match self.files {
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        let done = match self.made {
            true => format!(
                "{name} is a git repository now, with {files} in a first commit on {}.",
                self.on
            ),
            false => format!("Made the first commit of {name}: {files} on {}.", self.on),
        };
        let named: Vec<String> = self
            .left_out
            .iter()
            .take(3)
            .map(|one| format!("{} ({})", one.path, one.why))
            .collect();
        match self.left_out.len().saturating_sub(named.len()) {
            _ if named.is_empty() => done,
            0 => format!("{done} Left out: {}.", named.join(", ")),
            more => format!("{done} Left out: {} and {more} more.", named.join(", ")),
        }
    }
}

/// Takes away the repository that was made, unless it is finished. One with a commit is not
/// what was made here: somebody else was quicker, and it stays.
struct Undo(Option<PathBuf>);

impl Drop for Undo {
    fn drop(&mut self) {
        let Some(made) = self.0.take() else {
            return;
        };
        let root = made.parent().unwrap_or(&made);
        if !matches!(ground(root, None), Ground::Ready { .. }) {
            _ = std::fs::remove_dir_all(made);
        }
    }
}

/// One folder is set up at a time: two at once in the same one would be in each other's way.
static ONE: Mutex<()> = Mutex::new(());

/// Give the folder `root` what work needs: a repository when it has none, and a first commit
/// of its files. No hook runs, nothing is signed or sent, and no file of the folder changes.
/// When it fails, a repository that was made for it is taken away again.
pub fn set_up(root: &Path, home: Option<&Path>) -> Result<SetUp> {
    let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let _one = lock(&ONE);
    let made = match ground(root, home) {
        Ground::Ready { .. } => bail!("{name} is a git repository with commits already"),
        Ground::Empty { .. } => false,
        Ground::Plain { inside } if inside.is_empty() => true,
        Ground::Plain { inside } => {
            let names: Vec<&str> = inside.iter().map(|one| one.name.as_str()).collect();
            bail!(
                "{name} holds repositories already ({}): choose one of them",
                names.join(", ")
            );
        }
        Ground::Gone => bail!("{} is not there", root.display()),
        Ground::Shut(why) => bail!("{name} cannot be used: {why}"),
    };
    let root = match made {
        true => canonical(root),
        // Of the whole repository, also when the project is a folder in it.
        false => git::repo_of(root).map_or_else(|| canonical(root), |repo| repo.toplevel),
    };
    may_set_up(&root, home)?;
    let mut undo = Undo(None);
    if made {
        let set = git::text(&root, &["config", "--get", "init.defaultBranch"]);
        let set = set.map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
        let branch = set.unwrap_or_else(|| "main".to_string());
        // Taken away only when there was none: what somebody else made at this moment stays.
        undo.0 = Some(root.join(".git")).filter(|dir| !dir.exists());
        git::run(&root, &["init", "--quiet", "-b", &branch]).context("git could not make the repository")?;
    }
    let _held = hold_for_a_step(&root)?;
    let skipped = leave_out_what_tools_make(&root)?;
    let git = Quiet::at(&root, LIMIT)?;
    let on = git.text(&["symbolic-ref", "--short", "HEAD"])?;
    // Nothing was committed yet: everything is compared with a tree without files.
    let nothing = git.fed(&["hash-object", "-t", "tree", "-w", "--stdin"], b"")?;
    let nothing = String::from_utf8_lossy(&nothing).trim().to_string();
    let staged = stage_wanted(&git, &root, &nothing, MOST, false)
        .with_context(|| format!("{name} could not be taken into a first commit"))?;
    let tree = git.text(&["write-tree"])?;
    let author = Author {
        name: "Argus".to_string(),
        email: "argus@localhost".to_string(),
        ..Author::default()
    };
    let commit = with_name(&git, &author).fed(&["commit-tree", &tree, "-F", "-"], format!("{FIRST}\n").as_bytes())?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    let note = format!("commit (initial): {FIRST}");
    let none = "0".repeat(commit.len());
    // Not when somebody made a first commit in the meantime.
    git.run(&["update-ref", "-m", &note, &format!("refs/heads/{on}"), &commit, &none])?;
    undo.0 = None;
    let files = git.run(&["ls-tree", "-r", "--name-only", "-z", &commit]);
    let files = files.map(|names| names.split(|b| *b == 0).filter(|name| !name.is_empty()).count());
    let by_hand = staged
        .left_out
        .into_iter()
        .map(|(row, why)| LeftOut { path: row.path, why });
    let by_tools = skipped.into_iter().map(|path| LeftOut {
        path,
        why: MADE_AGAIN.to_string(),
    });
    Ok(SetUp {
        made,
        on,
        files: files.unwrap_or(staged.changed),
        left_out: by_hand.chain(by_tools).collect(),
    })
}

/// Write into the repository of `root` that the folders of [`MADE_BY_TOOLS`] are no part of it.
/// Those directly in the folder come back by name.
fn leave_out_what_tools_make(root: &Path) -> Result<Vec<String>> {
    let builds = BUILDS_INTO_TARGET.iter().any(|file| root.join(file).is_file());
    let mut names = MADE_BY_TOOLS.to_vec();
    if !builds {
        names.retain(|name| *name != "target");
    }
    let file = git::text(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"],
    );
    let file = PathBuf::from(
        file.ok_or_else(|| anyhow!("git does not say where its notes are"))?
            .trim(),
    );
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# Argus: tools make these again, so they are not committed.\n.DS_Store\n");
    for name in &names {
        text.push_str(&format!("{name}/\n"));
    }
    let folder = file.parent().unwrap_or(root);
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&file, text))
        .with_context(|| format!("cannot write {}", file.display()))?;
    let there = names.into_iter().filter(|name| root.join(name).is_dir());
    Ok(there.map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let dir = std::env::temp_dir().join(format!(
                "argus-setup-{}",
                argus_core::stable_id(&[
                    &format!("{:?}", std::thread::current().id()),
                    &format!("{:?}", std::time::SystemTime::now()),
                ])
            ));
            std::fs::create_dir_all(dir.join("shop")).unwrap();
            Folder(dir.canonicalize().unwrap())
        }

        fn root(&self) -> PathBuf {
            self.0.join("shop")
        }

        fn write(&self, path: &str, text: &str) {
            let file = self.root().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }

        fn git(&self, args: &[&str]) -> String {
            git::text(&self.root(), args).unwrap_or_default().trim().to_string()
        }

        fn files(&self) -> Vec<String> {
            self.git(&["ls-tree", "-r", "--name-only", "HEAD"])
                .lines()
                .map(String::from)
                .collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_becomes_a_repository_with_its_files_in_a_first_commit() {
        let at = Folder::new();
        at.write("notes.md", "one\n");
        at.write("src/app.py", "print(1)\n");
        at.write("node_modules/left/index.js", "x\n");
        at.write(".env", "PASSWORD=of-the-shop-1\n");
        assert_eq!(ground(&at.root(), None), Ground::Plain { inside: vec![] });
        let done = set_up(&at.root(), None).unwrap();
        assert!(done.made);
        assert_eq!(at.files(), ["notes.md", "src/app.py"]);
        assert_eq!(done.files, 2);
        let out: Vec<&str> = done.left_out.iter().map(|one| one.path.as_str()).collect();
        assert_eq!(out, [".env", "node_modules"]);
        let on = done.on.clone();
        assert_eq!(ground(&at.root(), None), Ground::Ready { on: on.clone() });
        let text = done.text("Shop");
        let start = format!("Shop is a git repository now, with 2 files in a first commit on {on}. Left out: .env (");
        assert!(text.starts_with(&start), "{text}");
        assert!(text.ends_with("node_modules (tools make it again)."), "{text}");
        // What was left out is there as before, and no file was added to the folder.
        assert_eq!(at.git(&["status", "--porcelain"]), "?? .env");
        assert!(!at.root().join(".gitignore").exists());
        let again = set_up(&at.root(), None).unwrap_err().to_string();
        assert!(again.contains("with commits already"), "{again}");
    }

    #[test]
    fn two_clicks_at_once_make_one_repository() {
        for _ in 0..4 {
            let at = Folder::new();
            at.write("notes.md", "one\n");
            let root = at.root();
            let done: Vec<Result<SetUp>> = std::thread::scope(|s| {
                let both: Vec<_> = (0..2).map(|_| s.spawn(|| set_up(&root, None))).collect();
                both.into_iter().map(|one| one.join().unwrap()).collect()
            });
            assert_eq!(done.iter().filter(|one| one.is_ok()).count(), 1);
            let why = done.into_iter().find_map(Result::err).unwrap().to_string();
            assert!(why.contains("with commits already"), "{why}");
            assert_eq!(at.files(), ["notes.md"]);
        }
    }

    #[test]
    fn nothing_is_looked_for_in_the_folders_of_a_home_for_everything() {
        let at = Folder::new();
        let plans = at.root().join("Documents/plans");
        for folder in [plans.join("code"), at.root().join("Documents/some-clone")] {
            std::fs::create_dir_all(folder.join(".git")).unwrap();
        }
        let home = at.root();
        let inside = |root: &Path| match ground(root, Some(&home)) {
            Ground::Plain { inside } => inside.into_iter().map(|one| one.name).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert!(inside(&at.root().join("Documents")).is_empty());
        assert_eq!(inside(&plans), ["code"]);
    }

    #[test]
    fn a_repository_without_a_commit_gets_one() {
        let at = Folder::new();
        at.git(&["init", "--quiet", "-b", "trunk"]);
        at.write("a.txt", "a\n");
        assert_eq!(ground(&at.root(), None), Ground::Empty { on: "trunk".into() });
        let done = set_up(&at.root(), None).unwrap();
        assert_eq!((done.made, done.on.as_str(), done.files), (false, "trunk", 1));
        assert_eq!(done.text("shop"), "Made the first commit of shop: 1 file on trunk.");
        assert_eq!(at.files(), ["a.txt"]);
        assert_eq!(at.git(&["status", "--porcelain"]), "");
    }

    #[test]
    fn an_empty_folder_gets_a_commit_to_start_from() {
        let at = Folder::new();
        let done = set_up(&at.root(), None).unwrap();
        assert_eq!(done.files, 0);
        assert!(matches!(ground(&at.root(), None), Ground::Ready { .. }));
    }

    #[test]
    fn what_is_staged_by_hand_stays_out_when_it_is_a_key() {
        let at = Folder::new();
        at.git(&["init", "--quiet", "-b", "main"]);
        at.write(".env", "PASSWORD=of-the-shop-1\n");
        at.write("a.txt", "a\n");
        at.git(&["add", "-A"]);
        set_up(&at.root(), None).unwrap();
        assert_eq!(at.files(), ["a.txt"]);
    }

    #[test]
    fn repositories_inside_are_named_and_not_covered_by_another() {
        let at = Folder::new();
        for name in ["web", "api"] {
            at.write(&format!("{name}/a.txt"), "a\n");
            git::run(&at.root().join(name), &["init", "--quiet", "-b", "main"]).unwrap();
        }
        let Ground::Plain { inside } = ground(&at.root(), None) else {
            panic!("no plain folder");
        };
        let named: Vec<(&str, &str)> = inside.iter().map(|one| (one.name.as_str(), one.on.as_str())).collect();
        assert_eq!(named, [("api", "main"), ("web", "main")]);
        let why = set_up(&at.root(), None).unwrap_err().to_string();
        assert!(why.contains("api, web"), "{why}");
        assert!(!at.root().join(".git").exists());
        // Nothing is looked for in a home folder.
        assert_eq!(ground(&at.root(), Some(&at.root())), Ground::Plain { inside: vec![] });
    }

    #[test]
    fn a_folder_of_everything_is_never_taken() {
        let at = Folder::new();
        let home = at.root();
        for name in ["Documents", "code"] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        let refused = |root: &Path| set_up(root, Some(&home)).is_err() && !root.join(".git").exists();
        assert!(refused(&home));
        assert!(refused(&home.join("Documents")));
        assert!(refused(home.parent().unwrap()));
        assert!(may_set_up(Path::new("/"), None).is_err());
        assert!(may_set_up(Path::new("/usr"), None).is_err());
        assert!(may_set_up(Path::new("/Volumes/disk"), None).is_err());
        assert!(set_up(&home.join("code"), Some(&home)).is_ok());
    }

    #[test]
    fn what_cannot_be_finished_leaves_no_repository() {
        let at = Folder::new();
        at.write("a.txt", "a\n");
        let gone = at.root().join("not-there");
        assert!(set_up(&gone, None).is_err());
        // A file that cannot be read stops the commit.
        use std::os::unix::fs::PermissionsExt;
        let file = at.root().join("a.txt");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let why = set_up(&at.root(), None);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(why.is_err());
        assert!(!at.root().join(".git").exists());
    }

    #[test]
    fn a_repository_git_does_not_open_says_why() {
        let at = Folder::new();
        std::fs::create_dir_all(at.root().join(".git")).unwrap();
        assert!(matches!(ground(&at.root(), None), Ground::Shut(why) if why.starts_with("git does not open")));
        let bare = at.0.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        git::run(&bare, &["init", "--quiet", "--bare"]).unwrap();
        assert!(matches!(ground(&bare, None), Ground::Shut(why) if why.contains("bare")));
        assert_eq!(ground(&at.0.join("none"), None), Ground::Gone);
    }
}

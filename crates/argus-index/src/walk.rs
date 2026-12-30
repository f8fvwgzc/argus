//! The files below a folder, before anything is said about their language.
//!
//! The walk goes by the `.gitignore` files. Such a file says which new files git does not
//! add, and one that was added all the same is a part of the project: the template for
//! Python names `lib/`, and in a web application the shared helpers stand in a folder of
//! that name. So what git tracks is taken whatever a `.gitignore` says. An `.ignore` is
//! not one of git. It says what a search leaves out, and that goes for every file.

use crate::checkout::{is_checkout, is_inside_another, is_submodule};
use crate::{git, lang_of, SKIP_DIRS};
use anyhow::Result;
use argus_core::inside::is_file_inside;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// Says what a search leaves out, as `rg` reads it.
const IGNORE_FILE: &str = ".ignore";

/// The files `go` reads whatever a `.gitignore` says.
const GO_FILES: [&str; 2] = ["go.mod", "go.work"];

pub(crate) struct Found {
    pub path: PathBuf,
    /// Its size.
    pub bytes: u64,
    /// The path is a link, to a file that lies somewhere else in the folder.
    pub is_link: bool,
}

/// What a walk gives.
#[derive(Default)]
pub(crate) struct Walked {
    pub files: Vec<Found>,
    /// The folders that could not be opened, and why.
    pub closed: BTreeMap<PathBuf, String>,
    /// See [`crate::Scan::unreported`].
    pub unreported: BTreeSet<PathBuf>,
}

/// The files of `root`, which is named without links. When it is a checkout, another one
/// inside of it is left out; a submodule stays. Fails when `root` cannot be opened; a
/// folder below it that cannot, as the data of a database that runs in a container and
/// belongs to another user, is passed over.
pub(crate) fn walk(root: &Path) -> Result<Walked> {
    // A root that is no checkout can hold several.
    let is_checkout_of_another = |entry: &ignore::DirEntry| {
        let is_dir = entry.depth() > 0 && entry.file_type().is_some_and(|t| t.is_dir());
        is_dir && is_checkout(entry.path()) && !is_submodule(entry.path())
    };
    let holds_others = !is_checkout(root);
    let mut checkouts = vec![root.to_path_buf()];
    let mut walked = Walked {
        unreported: read_for_all(root),
        ..Walked::default()
    };
    for entry in walker(root, None).build() {
        let Some(entry) = walked.opened(entry)? else { continue };
        if holds_others && is_checkout_of_another(&entry) {
            checkouts.push(entry.into_path());
        } else {
            walked.files.extend(file(root, entry));
        }
    }
    let tracked = tracked_besides(root, &checkouts, &walked.files);
    if !tracked.is_empty() {
        for entry in walker(root, Some(tracked)).build() {
            let entry = walked.opened(entry)?;
            walked.files.extend(entry.and_then(|entry| file(root, entry)));
        }
    }
    add_go_files(root, &mut walked);
    Ok(walked)
}

/// What counts for all files of `root`, there or not: a new one changes what is found. The
/// walk goes by each `.ignore` above the root too.
fn read_for_all(root: &Path) -> BTreeSet<PathBuf> {
    let folders = if is_inside_another(root) { 1 } else { usize::MAX };
    let lists = root.ancestors().take(folders).map(|folder| folder.join(IGNORE_FILE));
    lists.chain(GO_FILES.map(|name| root.join(name))).collect()
}

impl Walked {
    /// An entry the walk came to. `None` for a place it could not go on at, which is noted.
    fn opened(&mut self, entry: Result<ignore::DirEntry, ignore::Error>) -> Result<Option<ignore::DirEntry>> {
        match entry {
            Ok(entry) => {
                self.note(&entry);
                Ok(Some(entry))
            }
            // The folder that was asked for.
            Err(error) if error.depth() == Some(0) => Err(error.into()),
            Err(error) => {
                let why = error.io_error().map(|e| e.kind().to_string());
                if let (ignore::Error::WithPath { path, .. }, Some(why)) = (error, why) {
                    self.closed.insert(path, why);
                }
                Ok(None)
            }
        }
    }

    /// Keeps a link to a source, whose file git may not know, and the `.ignore` of a folder,
    /// which can be ignored itself.
    fn note(&mut self, entry: &ignore::DirEntry) {
        let path = entry.path();
        let found = if entry.path_is_symlink() {
            Some(path.to_path_buf()).filter(|link| lang_of(&link.to_string_lossy()).is_some())
        } else if entry.file_type().is_some_and(|t| t.is_dir()) {
            Some(path.join(IGNORE_FILE)).filter(|list| list.is_file())
        } else {
            None
        };
        self.unreported.extend(found);
    }
}

/// Goes through `root` by the rules for every file. With `only` it goes to these paths
/// alone, and there whatever a `.gitignore` says.
fn walker(root: &Path, only: Option<HashSet<PathBuf>>) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(root);
    // .gitignore counts even when the root is not inside a git repository.
    walk.require_git(false);
    if only.is_some() {
        walk.git_ignore(false).git_exclude(false).git_global(false);
    }
    if is_inside_another(root) {
        // What the checkout around this one ignores (often the folder of its
        // worktrees, with all that is in it) is not said of this one.
        walk.parents(false);
    }
    let of_one_checkout = is_checkout(root);
    walk.filter_entry(move |e| {
        // The root is scanned whatever it is called.
        if e.depth() == 0 {
            return true;
        }
        if only.as_ref().is_some_and(|only| !only.contains(e.path())) {
            return false;
        }
        let is_dir = e.file_type().is_some_and(|t| t.is_dir());
        let skipped = || e.file_name().to_str().is_some_and(|n| SKIP_DIRS.contains(&n));
        let of_another = || of_one_checkout && is_checkout(e.path()) && !is_submodule(e.path());
        !(is_dir && (skipped() || of_another()))
    });
    walk
}

/// `None` for a link that leads out of `root`: what lies there is no part of the project, and
/// the graph tells what a file says to programs that cannot read the rest of the disk.
fn file(root: &Path, entry: ignore::DirEntry) -> Option<Found> {
    if entry.path_is_symlink() && !is_file_inside(root, entry.path()) {
        return None;
    }
    // Of what a link leads to, not of the link.
    let on_disk = std::fs::metadata(entry.path()).ok().filter(|m| m.is_file())?;
    Some(Found {
        bytes: on_disk.len(),
        is_link: entry.path_is_symlink(),
        path: entry.into_path(),
    })
}

/// The source files of `checkouts` that git tracks and that are not among `found`, and the
/// folders on the way to them from `root`.
fn tracked_besides(root: &Path, checkouts: &[PathBuf], found: &[Found]) -> HashSet<PathBuf> {
    let found: HashSet<&Path> = found.iter().map(|f| f.path.as_path()).collect();
    let mut besides = HashSet::new();
    for checkout in checkouts {
        let sources = git::tracked_files(checkout)
            .into_iter()
            .filter(|f| lang_of(f).is_some());
        for file in sources.map(|f| checkout.join(f)) {
            if !found.contains(file.as_path()) {
                let way = file.ancestors().take_while(|folder| *folder != root);
                besides.extend(way.map(Path::to_path_buf));
            }
        }
    }
    besides
}

/// `go` reads a `go.mod` and a `go.work` that a `.gitignore` leaves out: those of the
/// folders of the files and of the folders above them count.
fn add_go_files(root: &Path, walked: &mut Walked) {
    let mut folders: BTreeSet<PathBuf> = walked
        .files
        .iter()
        .filter_map(|f| f.path.parent().map(Path::to_path_buf))
        .collect();
    for folder in folders.clone() {
        folders.extend(
            folder
                .ancestors()
                .take_while(|f| f.starts_with(root))
                .map(Path::to_path_buf),
        );
    }
    let known: HashSet<PathBuf> = walked.files.iter().map(|f| f.path.clone()).collect();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_go = name
                .to_str()
                .is_some_and(|n| GO_FILES.iter().any(|go| n.eq_ignore_ascii_case(go)));
            let path = entry.path();
            if is_go && is_file_inside(root, &path) && !known.contains(&path) {
                walked.unreported.insert(path.clone());
                walked.files.push(Found {
                    path,
                    bytes: entry.metadata().map(|m| m.len()).unwrap_or(0),
                    is_link: entry.file_type().is_ok_and(|t| t.is_symlink()),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{is_left_out, scan, scan_telling};
    use git2::{Repository, RepositoryInitOptions};
    use std::fs;

    fn write(root: &Path, files: &[&str]) {
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x = 1\n").unwrap();
        }
    }

    fn append(root: &Path, file: &str, text: &str) {
        let before = fs::read_to_string(root.join(file)).unwrap_or_default();
        fs::write(root.join(file), before + text).unwrap();
    }

    /// Adds files to git, in a new repository at `root` when there is none, whatever a
    /// `.gitignore` says.
    fn track(root: &Path, files: &[&str]) {
        let repo = Repository::open(root).or_else(|_| Repository::init(root)).unwrap();
        let mut index = repo.index().unwrap();
        for file in files {
            index.add_path(Path::new(file)).unwrap();
        }
        index.write().unwrap();
    }

    /// A submodule, laid out as `git submodule add` leaves it.
    fn add_submodule(root: &Path, path: &str) {
        let git = Repository::open(root).unwrap().path().join("modules").join(path);
        let mut options = RepositoryInitOptions::new();
        options.no_dotgit_dir(true).workdir_path(&root.join(path));
        Repository::init_opts(git, &options).unwrap();
        append(
            root,
            ".gitmodules",
            &format!("[submodule \"{path}\"]\n\tpath = {path}\n\turl = ../{path}\n"),
        );
    }

    /// Puts a file into a repository, one that is ignored and tracked, and one that is
    /// only ignored.
    fn fill(root: &Path) {
        write(root, &["app.py", "lib/api.py", "lib/own.py"]);
        append(root, ".gitignore", "lib/\n");
        track(root, &["app.py", "lib/api.py"]);
    }

    fn scanned(root: &Path) -> Vec<String> {
        let files = scan(root, 0).unwrap();
        files.into_iter().map(|f| f.rel_path).collect()
    }

    #[test]
    fn a_file_that_git_tracks_is_scanned_whatever_a_gitignore_says() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let root = root.as_path();
        // The template for Python, in a repository with a web application.
        append(root, ".gitignore", "lib/\n*.gen.ts\n");
        write(
            root,
            &[
                "api/app.py",
                "web/src/lib/api.ts",
                "web/src/lib/own.ts",
                "web/src/routes.gen.ts",
                // Left out for what they are, tracked or not.
                "web/dist/lib/app.js",
                "web/src/lib/types.d.ts",
                "web/.next/lib/app.js",
                "web/src/lib/logo.txt",
                "vendor/lib/x.go",
            ],
        );
        assert_eq!(scanned(root), ["api/app.py"]);
        assert!(is_left_out(root, "web/src/lib/api.ts"));
        track(
            root,
            &[
                "web/src/lib/api.ts",
                "web/src/routes.gen.ts",
                "web/dist/lib/app.js",
                "web/src/lib/types.d.ts",
                "web/.next/lib/app.js",
                "web/src/lib/logo.txt",
                "vendor/lib/x.go",
            ],
        );
        assert_eq!(
            scanned(root),
            ["api/app.py", "web/src/lib/api.ts", "web/src/routes.gen.ts"]
        );
        assert!(!is_left_out(root, "web/src/lib/api.ts") && is_left_out(root, "web/src/lib/own.ts"));
        assert!(is_left_out(root, "web/dist/lib/app.js"));
        // A folder in it as the root.
        assert_eq!(scanned(&root.join("web/src")), ["lib/api.ts", "routes.gen.ts"]);
        // A file that is deleted and not yet taken out of git.
        fs::remove_file(root.join("web/src/lib/api.ts")).unwrap();
        assert_eq!(scanned(root), ["api/app.py", "web/src/routes.gen.ts"]);
    }

    #[test]
    fn an_ignore_file_hides_what_git_tracks_too() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, &["app.py", "data/old.py", "data/deep/older.py"]);
        track(&root, &["app.py", "data/old.py", "data/deep/older.py"]);
        append(&root, ".gitignore", "data/\n");
        assert_eq!(scanned(&root), ["app.py", "data/deep/older.py", "data/old.py"]);
        append(&root, ".ignore", "/data/deep/\n");
        assert_eq!(scanned(&root), ["app.py", "data/old.py"]);
        assert!(!is_left_out(&root, "data/old.py") && is_left_out(&root, "data/deep/older.py"));
    }

    #[test]
    fn a_plain_folder_goes_by_its_gitignore_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, &["app.py", "lib/api.py"]);
        append(&root, ".gitignore", "lib/\n");
        assert_eq!(scanned(&root), ["app.py"]);
    }

    #[test]
    fn each_repository_of_a_folder_and_each_submodule_says_what_it_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let shop = root.join("shop");
        for repository in [&shop, &root.join("tools")] {
            fill(repository);
        }
        for submodule in ["packages/shared", "lib/deep"] {
            add_submodule(&shop, submodule);
            fill(&shop.join(submodule));
        }
        let of_shop = [
            "app.py",
            "lib/api.py",
            "lib/deep/app.py",
            "lib/deep/lib/api.py",
            "packages/shared/app.py",
            "packages/shared/lib/api.py",
        ];
        assert_eq!(scanned(&shop), of_shop);
        assert!(!is_left_out(&shop, "packages/shared/lib/api.py"));
        assert_eq!(scanned(&shop.join("packages")), ["shared/app.py", "shared/lib/api.py"]);
        // A folder that only holds repositories is all of them.
        let mut of_both: Vec<String> = of_shop.iter().map(|f| format!("shop/{f}")).collect();
        of_both.extend(["tools/app.py".to_string(), "tools/lib/api.py".to_string()]);
        assert_eq!(scanned(&root), of_both);
        // A clone inside of a checkout stays out, with all that it tracks.
        fill(&shop.join("clone"));
        assert_eq!(scanned(&shop), of_shop);
    }

    /// Git keeps the old name of a file where the disk does not tell `Api.ts` from `api.ts`.
    #[test]
    fn a_file_whose_name_got_another_case_is_scanned_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, &["web/Api.ts"]);
        track(&root, &["web/Api.ts"]);
        fs::rename(root.join("web/Api.ts"), root.join("web/api.ts")).unwrap();
        assert_eq!(scanned(&root), ["web/api.ts"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_opened_is_passed_over_and_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(
            &root,
            &["app.py", "data/pgdata/base/1.py", "data/seed.py", "lib/api.py"],
        );
        append(&root, ".gitignore", "lib/\n");
        track(&root, &["lib/api.py"]);
        let mode = |folder: &str, mode| {
            fs::set_permissions(root.join(folder), PermissionsExt::from_mode(mode)).unwrap();
        };
        for folder in ["data/pgdata", "lib"] {
            mode(folder, 0o000);
        }
        let found = scan_telling(&root, 0).unwrap();
        let files: Vec<String> = found.files.into_iter().map(|f| f.rel_path).collect();
        let denied = |folder: &str| (folder.to_string(), "permission denied".to_string());
        assert_eq!(files, ["app.py", "data/seed.py"]);
        // The second is one that a .gitignore names, with files that git tracks.
        assert_eq!(found.closed, [denied("data/pgdata/"), denied("lib/")]);
        // The folder that was asked for is not passed over.
        assert!(scan(&root.join("data/pgdata"), 0).is_err());
        for folder in ["data/pgdata", "lib"] {
            mode(folder, 0o755);
        }
        assert_eq!(
            scanned(&root),
            ["app.py", "data/pgdata/base/1.py", "data/seed.py", "lib/api.py"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_is_too_large_is_left_out_like_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, &["app.py"]);
        for (name, bytes) in [("large.c", 17 << 20), ("small.c", 1 << 10)] {
            fs::File::create(root.join(name)).unwrap().set_len(bytes).unwrap();
            std::os::unix::fs::symlink(name, root.join(format!("link_to_{name}"))).unwrap();
        }
        assert_eq!(scanned(&root), ["app.py", "link_to_small.c", "small.c"]);
    }

    /// Whoever writes to a repository makes the links in it, and the graph is read by programs
    /// that cannot read the disk.
    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_out_of_the_folder_is_no_file_of_it() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().canonicalize().unwrap();
        let root = outside.join("shop");
        write(&outside, &["notes.py", "go.mod", "others/api.ts"]);
        write(&root, &["app.py", "web/a.ts"]);
        symlink("../notes.py", root.join("notes.py")).unwrap();
        symlink(outside.join("notes.py"), root.join("web/whole.py")).unwrap();
        symlink("web/whole.py", root.join("by_two.py")).unwrap();
        symlink("../go.mod", root.join("go.mod")).unwrap();
        symlink("../others", root.join("others")).unwrap();
        symlink("app.py", root.join("own.py")).unwrap();
        assert_eq!(scanned(&root), ["app.py", "own.py", "web/a.ts"]);
        // Also one that git keeps in spite of a `.gitignore`.
        track(&root, &["app.py", "notes.py"]);
        append(&root, ".gitignore", "notes.py\n");
        assert_eq!(scanned(&root), ["app.py", "own.py", "web/a.ts"]);
    }

    /// `CLAUDE.md` is often a link to `AGENTS.md`.
    #[cfg(unix)]
    #[test]
    fn a_page_that_is_a_link_to_another_one_counts_once() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().canonicalize().unwrap();
        let root = outside.join("shop");
        write(&outside, &["rules.md"]);
        write(
            &root,
            &[
                "AGENTS.md",
                "app.py",
                "private/notes.md",
                "private/rules.md",
                "web/theme.css",
            ],
        );
        append(&root, ".gitignore", "private/\n");
        let links = [
            ("AGENTS.md", "CLAUDE.md"),
            // A link to a link.
            ("../CLAUDE.md", "web/CLAUDE.md"),
            ("web/theme.css", "theme.css"),
            // The text of these is nowhere else, and is given once.
            ("private/rules.md", "RULES.md"),
            ("private/notes.md", "NOTES.md"),
            ("../private/notes.md", "web/NOTES.md"),
            // Another module in each folder.
            ("../app.py", "web/app.py"),
            ("gone.md", "OLD.md"),
            ("../rules.md", "OUT.md"),
        ];
        for (to, link) in links {
            symlink(to, root.join(link)).unwrap();
        }
        let expected = [
            "AGENTS.md",
            "NOTES.md",
            "RULES.md",
            "app.py",
            "web/app.py",
            "web/theme.css",
        ];
        assert_eq!(scanned(&root), expected);
    }
}

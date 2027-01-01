//! What a turn for a workspace cannot read.
//!
//! A part of what such a turn is told was written by others. So of the developer's files it
//! gets the folders it was started for, and nothing else: the home folder is closed but for
//! these and for the folders of tools ([`TOOLS`]), without which no test runs. Inside the
//! open folders files with keys are closed.

use argus_core::process::output;
use argus_core::programs::clean_env;
use argus_projects::commit::looks_secret;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Below the home folder: programs that commands start, with their libraries, and how git is
/// set up. None is a place for keys but for the files in [`KEYS`].
const TOOLS: [&str; 59] = [
    ".asdf",
    ".bun",
    ".cache/pypoetry/virtualenvs",
    ".cargo",
    ".config/git",
    ".deno",
    ".dotnet",
    ".fnm",
    ".gem",
    ".ghcup",
    ".gitattributes",
    ".gitconfig",
    ".gitignore",
    ".gitignore_global",
    ".goenv",
    ".gradle/caches",
    ".gradle/jdks",
    ".gradle/wrapper",
    ".jdks",
    ".jenv",
    ".juliaup",
    ".local/bin",
    ".local/lib",
    ".local/share/fnm",
    ".local/share/mise",
    ".local/share/pnpm",
    ".local/share/uv",
    ".local/share/virtualenvs",
    ".m2/repository",
    ".m2/wrapper",
    ".mix",
    ".npm-global",
    ".nuget/packages",
    ".nvm",
    ".opam",
    ".phpenv",
    ".proto",
    ".pub-cache",
    ".pyenv",
    ".rbenv",
    ".rustup",
    ".rvm",
    ".sdkman",
    ".swiftly",
    ".tool-versions",
    ".virtualenvs",
    ".volta",
    ".yarn/berry/cache",
    "Library/Android/sdk",
    "Library/Application Support/fnm",
    "Library/Caches/pypoetry/virtualenvs",
    "Library/Java",
    "Library/Python",
    "Library/pnpm",
    "anaconda3",
    "go/bin",
    "go/pkg",
    "miniconda3",
    "miniforge3",
];
/// The files with keys in [`TOOLS`].
const KEYS: [&str; 6] = [
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".config/git/credentials",
    ".dotnet/corefx",
    ".gem/credentials",
    ".pub-cache/credentials.json",
];

/// Closed by name at any depth of an open folder, whether git keeps them or not: nothing but
/// keys is ever called so.
const SECRETS: [&str; 14] = [
    ".env",
    ".env.*.local",
    ".env.local",
    ".envrc",
    ".git-credentials",
    "*.jks",
    "*.keystore",
    "*.p12",
    "*.pfx",
    "*.tfstate",
    "*.tfstate.*",
    "id_ecdsa",
    "id_ed25519",
    "id_rsa",
];
/// Names of files with keys that other files have too. They are closed by name only where git
/// cannot say which files it does not keep. Where it can, those are closed: a certificate
/// for a test, and the `.npmrc` of a project, are in the repository for everybody.
const MAYBE: [&str; 8] = [
    ".env.*",
    ".netrc",
    ".npmrc",
    ".pypirc",
    "*.key",
    "*.pem",
    "*credentials.json",
    "credentials",
];
/// Folders with what others published. Such packages are full of keys for tests.
const PUBLISHED: [&str; 7] = [
    ".venv",
    "Pods",
    "node_modules",
    "site-packages",
    "target",
    "vendor",
    "venv",
];
/// Outside the home folder: where programs are, and what every program may use. A link out of
/// the home folder that leads there closes nothing.
const SYSTEM: [&str; 16] = [
    "/Applications",
    "/Library",
    "/System",
    "/bin",
    "/dev",
    "/etc",
    "/lib",
    "/lib64",
    "/nix",
    "/opt",
    "/private/etc",
    "/private/tmp",
    "/sbin",
    "/tmp",
    "/usr",
    "/var/lib",
];

/// How long git may take to name the files it does not keep, and how much it may say:
/// `output` reads no more, so that the end of a longer list is missing.
const GIT_LIMIT: Duration = Duration::from_secs(20);
const LIST_MAX: usize = 8 * 1024 * 1024;

/// What is closed to a turn. No path in it goes through a symbolic link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Closed {
    /// Folders that are closed as a whole …
    pub places: Vec<PathBuf>,
    /// … but for these in them.
    pub open: Vec<PathBuf>,
    /// Closed wherever they are, each with all that is in it.
    pub files: Vec<PathBuf>,
    /// Closed at any depth of the folder: files of this name.
    pub named: Vec<(PathBuf, &'static str)>,
}

impl Closed {
    /// All that is closed path by path, for a CLI that cannot close a place as a whole.
    pub(crate) fn entries(&self) -> io::Result<Vec<PathBuf>> {
        let mut closed: BTreeSet<PathBuf> = self.files.iter().cloned().collect();
        for place in &self.places {
            match self.open.iter().any(|open| open.starts_with(place)) {
                true => closed.extend(closed_paths(place, &self.open)?),
                false => _ = closed.insert(place.clone()),
            }
        }
        Ok(closed.into_iter().collect())
    }

    /// Close files with keys in `folder`, which the turn may read. `one_by_one`: where they are
    /// now, and none by its name. Codex's sandbox lets no folder be moved or removed where a
    /// name is closed at any depth, and every build does that.
    pub(crate) fn close_secrets(&mut self, folder: &Path, one_by_one: bool) {
        let (files, maybe) = secrets_in(folder);
        self.files.extend(files);
        let mut names = maybe.to_vec();
        match one_by_one.then(|| called_so(folder)).flatten() {
            Some(files) => self.files.extend(files),
            None => names.extend(SECRETS),
        }
        self.named
            .extend(names.into_iter().map(|name| (folder.to_path_buf(), name)));
    }

    /// Close only what is always a key by its name, in a `folder` for files that come and go: a
    /// test makes a certificate there and reads it.
    pub(crate) fn close_keys(&mut self, folder: &Path) {
        self.named.extend(SECRETS.map(|name| (folder.to_path_buf(), name)));
    }
}

/// What to close so that in the folder `home` only the paths of `open` can be read: its
/// entries, and in one that holds something open the entries of that. The folder itself cannot
/// be closed: git walks up from a repository and gives up where it may not look. So the names
/// in `home` can be seen, and not what is behind them.
///
/// A link is not named, as a CLI closes what it leads to, which can be a repository. What
/// lies behind it outside of `home` is closed like an entry. No path in `open` goes through a
/// link; one can be a link itself, and then it is that alone which stays open.
///
/// An error when a folder on the way to something open cannot be listed.
pub fn closed_paths(home: &Path, open: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut closed = BTreeSet::new();
    let mut looked_in = BTreeSet::new();
    let mut folders = vec![home.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if !looked_in.insert(folder.clone()) {
            continue;
        }
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let mut path = entry.path();
            if entry.file_type()?.is_symlink() {
                match path.canonicalize() {
                    Ok(real) if is_apart(&real, home) => path = real,
                    _ => continue,
                }
            }
            if open.iter().any(|open| path.starts_with(open)) {
                continue;
            }
            match open.iter().any(|open| open.starts_with(&path)) {
                true => folders.push(path),
                false => _ = closed.insert(path),
            }
        }
    }
    Ok(closed.into_iter().collect())
}

/// Whether a link in `home` that leads to `real` leads to files of the developer's that no
/// entry of `home` stands for.
fn is_apart(real: &Path, home: &Path) -> bool {
    let is_system = SYSTEM.iter().any(|system| real.starts_with(system));
    !real.starts_with(home) && !home.starts_with(real) && !is_system
}

/// The folders of tools in `home` that are there.
pub(crate) fn tools(home: &Path) -> Vec<PathBuf> {
    let tools = TOOLS.iter().filter_map(|tool| home.join(tool).canonicalize().ok());
    // One that is a link to the home folder, or to a folder that it is in, opens nothing.
    tools.filter(|tool| !home.starts_with(tool)).collect()
}

/// The files with keys in the folders of [`tools`].
pub(crate) fn keys(home: &Path) -> Vec<PathBuf> {
    let keys = KEYS.iter().filter_map(|key| home.join(key).canonicalize().ok());
    keys.collect()
}

/// The files with keys in `folder` that git does not keep, and the names to close where it
/// does not say which these are.
fn secrets_in(folder: &Path) -> (Vec<PathBuf>, &'static [&'static str]) {
    match listed(folder, &["--others"]) {
        Some(files) => (with_behind(files.filter(|file| looks_secret(file)), folder), &[]),
        None => (Vec::new(), &MAYBE),
    }
}

/// The files in `folder` that have a name of [`SECRETS`], whether git keeps them or not. `None`
/// where it does not say.
fn called_so(folder: &Path) -> Option<Vec<PathBuf>> {
    let names = SECRETS.map(|name| format!(":(icase,glob)**/{name}"));
    let mut what = vec!["--cached", "--others", "--"];
    what.extend(names.iter().map(String::as_str));
    Some(with_behind(listed(folder, &what)?, folder))
}

/// The files that `git ls-files` gives for `what` in `folder`, without those of [`PUBLISHED`].
fn listed(folder: &Path, what: &[&str]) -> Option<impl Iterator<Item = String>> {
    let mut git = Command::new("git");
    clean_env(&mut git);
    // No program is started for it that a setting of the repository names.
    git.args(["-c", "core.fsmonitor=false", "-C"]).arg(folder);
    git.args(["ls-files", "-z"]);
    git.args(PUBLISHED.iter().flat_map(|name| ["-x", name])).args(what);
    let out = output(git, GIT_LIMIT).ok()?;
    let files: Vec<String> = out.stdout.split_terminator('\0').map(String::from).collect();
    (out.ok && out.stdout.len() < LIST_MAX).then(|| files.into_iter())
}

/// `files` of `folder`, and what those of them that are links lead to.
fn with_behind(files: impl Iterator<Item = String>, folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = files.map(|file| folder.join(file)).collect();
    let behind: Vec<PathBuf> = files.iter().filter_map(|file| behind(file, folder)).collect();
    files.extend(behind);
    files
}

/// The file that a link leads to, where that is another one of `folder`: a sandbox looks at
/// this one, and its name can say nothing of keys.
fn behind(link: &Path, folder: &Path) -> Option<PathBuf> {
    let file = link.canonicalize().ok()?;
    (link.is_symlink() && file.starts_with(folder) && file.is_file()).then_some(file)
}

/// `path` for a CLI that reads patterns: a letter that means something in one becomes `?`,
/// which stands for any letter. With a `\` before it, it would stay open. So does a quote:
/// Codex writes a pattern between two of them into the rules of the sandbox, which no command
/// starts with when a third one is there. `?` is one byte, so other letters stay as they are.
pub(crate) fn any_letter(path: &Path) -> String {
    let means_something = |c: char| matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\\' | '"') || c.is_ascii_control();
    path.to_string_lossy().replace(means_something, "?")
}

/// Whether a CLI takes `path` for a pattern, which then does not name this path.
pub(crate) fn is_pattern(path: &Path) -> bool {
    path.to_string_lossy().contains(['*', '?', '[', ']'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{create_dir_all, write};

    /// A home folder with these files in it.
    fn home(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap().join("home");
        for file in files {
            create_dir_all(home.join(file).parent().unwrap()).unwrap();
            write(home.join(file), "x").unwrap();
        }
        (temp, home)
    }

    /// The paths below `home`, as text.
    fn below(home: &Path, paths: &[PathBuf]) -> Vec<String> {
        let below = paths.iter().map(|path| path.strip_prefix(home).unwrap_or(path));
        below.map(|path| path.display().to_string()).collect()
    }

    #[test]
    fn only_the_way_to_something_open_is_gone_down() {
        let (_temp, home) = home(&[
            ".ssh/id_ed25519",
            ".zshrc",
            "Documents/cart-demo/.env",
            "Documents/pay-demo/src/a.rs",
            "Documents/taxes.pdf",
            "Music/x",
        ]);
        let closed = |open: &[&str]| {
            let open: Vec<PathBuf> = open.iter().map(|path| home.join(path)).collect();
            below(&home, &closed_paths(&home, &open).unwrap())
        };
        assert_eq!(closed(&[]), [".ssh", ".zshrc", "Documents", "Music"]);
        assert_eq!(
            closed(&["Documents/cart-demo"]),
            [".ssh", ".zshrc", "Documents/pay-demo", "Documents/taxes.pdf", "Music"]
        );
        assert_eq!(
            closed(&["Documents/cart-demo", "Documents/pay-demo/src", ".zshrc"]),
            [".ssh", "Documents/taxes.pdf", "Music"]
        );
        // One that is not there opens nothing, and closes nothing more.
        assert_eq!(closed(&["Nowhere/x"]), [".ssh", ".zshrc", "Documents", "Music"]);
        assert!(closed_paths(&home.join("Nowhere"), &[]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_closes_what_it_leads_to_only_outside_of_the_home_folder() {
        use std::os::unix::fs::symlink;
        let (temp, home) = home(&["Documents/cart-demo/a.rs", "Documents/other/a.rs"]);
        let disk = temp.path().canonicalize().unwrap().join("disk");
        create_dir_all(disk.join("photos")).unwrap();
        create_dir_all(disk.join("work/pay-demo")).unwrap();
        create_dir_all(disk.join("work/taxes")).unwrap();
        for (from, to) in [
            ("shop", home.join("Documents/cart-demo")),
            ("photos", disk.join("photos")),
            ("work", disk.join("work")),
            ("programs", "/usr/bin".into()),
            ("everything", "/".into()),
            ("gone", disk.join("gone")),
        ] {
            symlink(to, home.join(from)).unwrap();
        }
        let open = [home.join("Documents/cart-demo"), disk.join("work/pay-demo")];
        assert_eq!(
            closed_paths(&home, &open).unwrap(),
            [
                disk.join("photos"),
                disk.join("work/taxes"),
                home.join("Documents/other")
            ]
        );
    }

    #[test]
    fn a_place_without_anything_open_is_closed_as_one() {
        let (_temp, home) = home(&["a/b", "disk/c", "disk/open/d", "disk/key"]);
        let closed = Closed {
            places: vec![home.join("a"), home.join("disk")],
            open: vec![home.join("disk/open")],
            files: vec![home.join("disk/open/d")],
            named: Vec::new(),
        };
        assert_eq!(
            below(&home, &closed.entries().unwrap()),
            ["a", "disk/c", "disk/key", "disk/open/d"]
        );
    }

    #[test]
    fn tools_stay_open_without_their_keys() {
        let (_temp, home) = home(&[
            ".cargo/bin/cargo",
            ".cargo/credentials.toml",
            ".gradle/gradle.properties",
            ".gradle/caches/x",
            ".aws/credentials",
        ]);
        assert_eq!(below(&home, &tools(&home)), [".cargo", ".gradle/caches"]);
        assert_eq!(below(&home, &keys(&home)), [".cargo/credentials.toml"]);
        let closed = Closed {
            places: vec![home.clone()],
            open: tools(&home),
            files: keys(&home),
            named: Vec::new(),
        };
        assert_eq!(
            below(&home, &closed.entries().unwrap()),
            [".aws", ".cargo/credentials.toml", ".gradle/gradle.properties"]
        );
    }

    #[test]
    fn files_with_keys_are_closed_that_git_does_not_keep() {
        let (_temp, home) = home(&[
            "repo/.npmrc",
            "repo/tests/server.pem",
            "repo/.env.production",
            "repo/.env.example",
            "repo/deploy/live.pem",
            "repo/node_modules/x/test.pem",
            "repo/shared",
            "plain/live.pem",
        ]);
        let repo = home.join("repo");
        for (link, to) in [
            ("a.pem", repo.join("shared")),
            ("b.pem", repo.join("deploy")),
            ("c.pem", home.join("plain/live.pem")),
        ] {
            std::os::unix::fs::symlink(to, repo.join(link)).unwrap();
        }
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            clean_env(&mut git);
            assert!(git.arg("-C").arg(&repo).args(args).output().unwrap().status.success());
        };
        git(&["init", "-q"]);
        git(&["add", ".npmrc", "tests"]);
        let (files, maybe) = secrets_in(&repo);
        // Behind a link is what a sandbox closes: a file in here, and no folder. What is
        // outside is closed by itself.
        assert_eq!(
            below(&repo, &files),
            [
                ".env.production",
                "a.pem",
                "b.pem",
                "c.pem",
                "deploy/live.pem",
                "shared"
            ]
        );
        assert!(maybe.is_empty());
        let mut closed = Closed::default();
        closed.close_secrets(&home.join("plain"), false);
        assert!(closed.files.is_empty());
        assert_eq!(closed.named.len(), SECRETS.len() + MAYBE.len());
        assert!(closed.named.contains(&(home.join("plain"), "*.pem")));
        // Without git nobody knows where they are, so they are closed by name after all.
        let mut plain = Closed::default();
        plain.close_secrets(&home.join("plain"), true);
        assert_eq!(plain.files, closed.files);
        assert_eq!(plain.named, closed.named);
    }

    #[test]
    fn where_a_turn_changes_files_those_with_keys_are_closed_where_they_are() {
        let (_temp, home) = home(&[
            "repo/.env",
            "repo/.gitignore",
            "repo/kept/.ENV",
            "repo/kept/store.jks",
            "repo/kept/a.env",
            "repo/kept/.env.test.local",
            "repo/kept/server.pem",
            "repo/state/x.tfstate.backup",
            "repo/own/live.pem",
            "repo/own/deep/id_rsa",
            "repo/node_modules/x/.env",
            "repo/src/environment.rs",
        ]);
        let repo = home.join("repo");
        write(repo.join(".gitignore"), ".env\nown\n").unwrap();
        std::os::unix::fs::symlink(repo.join("src/environment.rs"), repo.join("own/.envrc")).unwrap();
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            clean_env(&mut git);
            assert!(git.arg("-C").arg(&repo).args(args).output().unwrap().status.success());
        };
        git(&["init", "-q"]);
        git(&["add", "-f", "kept"]);
        let mut closed = Closed::default();
        closed.close_secrets(&repo, true);
        assert!(closed.named.is_empty(), "{:?}", closed.named);
        let files: BTreeSet<PathBuf> = closed.files.into_iter().collect();
        let files: Vec<PathBuf> = files.into_iter().collect();
        assert_eq!(
            below(&repo, &files),
            [
                ".env",
                "kept/.ENV",
                "kept/.env.test.local",
                "kept/store.jks",
                "own/.envrc",
                "own/deep/id_rsa",
                "own/live.pem",
                "src/environment.rs",
                "state/x.tfstate.backup",
            ]
        );
    }

    #[test]
    fn a_letter_of_a_pattern_stands_for_itself() {
        let path = Path::new("/home/[old] {x}/a*b?/c\\d/ü \"q\"\n(1)");
        assert_eq!(any_letter(path), "/home/?old? ?x?/a?b?/c?d/ü ?q??(1)");
        assert!(is_pattern(path) && is_pattern(Path::new("/a[")));
        assert!(!is_pattern(Path::new("/a {b}\\c 'd'")));
    }
}

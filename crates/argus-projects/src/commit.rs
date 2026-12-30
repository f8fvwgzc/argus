//! The commit after an agent's turn, which nobody clicks: every change of a worktree that Argus
//! made, as the agent left it. The agent itself never commits.
//!
//! Left out and told are files that should not get to other people without somebody looking:
//! those that look like they hold passwords or keys, very large ones, repositories that only
//! lie in the folder, and links that lead out of it. Whatever is left out stays on the disk as
//! it is, and the index says so afterwards.
//!
//! Git runs as in `quiet`: no hook, no signature, no program of the repository's settings. The
//! project's own checks before a commit do not run either.

use crate::actions::{stopped_at, LIMIT};
use crate::checkout::made_here;
use crate::git;
use crate::lane::Copy;
use crate::quiet::{hold_for_a_step, Quiet};
use crate::review::{entries, is_nested, path_of, stage_some, unread, FileRow};
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// A larger file is left out.
const MAX_FILE: u64 = 10 * 1024 * 1024;
/// How far a file is read to see whether it holds a key: those with one are small.
const MAX_READ: u64 = 64 * 1024;
/// How many links lead from one to the next before it counts as leading nowhere.
pub(crate) const MAX_LINKS: usize = 40;

/// Whose name a commit gets when this computer has none set for git.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    pub email: String,
    /// An agent made the changes. What says how agents work here (`.claude/`, `.codex/`,
    /// `.mcp.json`) is left out then: one of them does not change that for the others.
    #[serde(default)]
    pub agent: bool,
}

/// What [`commit_all`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Committed {
    /// The new commit, `None` when there was nothing to commit.
    #[serde(default)]
    pub commit: Option<String>,
    /// How many files it changes, a renamed one under both names.
    #[serde(default)]
    pub files: usize,
    /// What was changed and is in no commit, also when there is none.
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
}

/// A file that was not committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Its path below the worktree.
    pub path: String,
    /// Why, as the end of a sentence: `it is larger than 10 MB`.
    pub why: String,
}

/// Why a file is kept back that [`looks_secret`], and one that [`holds_key`].
pub(crate) const SECRET_NAME: &str = "a file with this name often holds passwords or keys";
pub(crate) const HOLDS_KEY: &str = "it holds a private key";

/// The endings of a pattern for a file with values, which has none itself.
const PATTERNS: [&str; 4] = [".example", ".sample", ".template", ".dist"];
/// Names of files that hold passwords or keys, in small letters.
const SECRET_NAMES: [&str; 10] = [
    ".env",
    ".envrc",
    ".npmrc",
    ".netrc",
    "_netrc",
    ".pypirc",
    ".pgpass",
    ".git-credentials",
    ".htpasswd",
    ".vault-token",
];
/// What such a name begins with.
const SECRET_STARTS: [&str; 6] = [".env.", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials"];
/// What it ends with.
const SECRET_ENDINGS: [&str; 8] = [".pem", ".key", ".p8", ".p12", ".pfx", ".ppk", ".jks", ".keystore"];
/// Files of source code, by their endings. `credentials.rs` is a part of the program.
const CODE_ENDINGS: [&str; 40] = [
    "astro", "c", "cc", "clj", "cpp", "cs", "css", "cts", "dart", "ex", "exs", "fs", "go", "h", "hpp", "html", "java",
    "js", "jsx", "kt", "lua", "m", "md", "mdx", "mjs", "mm", "mts", "php", "proto", "py", "pyi", "rb", "rs", "scala",
    "scss", "svelte", "swift", "ts", "tsx", "vue",
];

/// Whether a file of this name is likely to hold passwords or keys. `path` is where it lies in a
/// project or only its name; its folders do not count.
pub fn looks_secret(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    if PATTERNS.iter().any(|end| name.ends_with(end)) {
        return false;
    }
    let is_code = || {
        let ending = name.rsplit_once('.').map(|(_, ending)| ending);
        ending.is_some_and(|ending| CODE_ENDINGS.contains(&ending))
    };
    SECRET_NAMES.contains(&name.as_str())
        || SECRET_STARTS.iter().any(|start| name.starts_with(start)) && !(name.starts_with("credentials") && is_code())
        || SECRET_ENDINGS.iter().any(|end| name.ends_with(end))
        || name.contains(".tfstate")
}

/// Whether what a file says is a key: the account file of a cloud service, or a private key,
/// whatever its name is. `path` as for [`looks_secret`].
pub fn holds_key(path: &str, text: &[u8]) -> bool {
    let has = |what: &[u8]| text.windows(what.len()).any(|here| here == what);
    let begin = text.trim_ascii_start();
    let is_key = || {
        let first = begin.split(|b| *b == b'\n').next().unwrap_or_default().trim_ascii_end();
        first.starts_with(b"-----BEGIN ") && first.ends_with(b"PRIVATE KEY-----")
    };
    let is_account = || {
        path.to_ascii_lowercase().ends_with(".json")
            && begin.starts_with(b"{")
            && has(b"\"service_account\"")
            && has(b"\"private_key\"")
    };
    is_key() || is_account()
}

/// Where the file `path` of the checkout `root` really is, with every link followed; `None` when it
/// is not there or a link leads out of `root`. Whoever reads a file for somebody else reads this
/// one: what lies in a checkout can be from an agent or from another computer, and a link in it
/// can name any file of the user's. `path` is what stands behind `root`, or a full path below it.
pub fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    real_inside(root, Path::new(path))
}

fn real_inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let real = root.join(path).canonicalize().ok()?;
    real.starts_with(&root).then_some(real)
}

/// What says how agents work in a project, in small letters.
const FOR_AGENTS: [&str; 3] = [".claude", ".codex", ".mcp.json"];

/// Whether the file says how agents work here: what they may start, and what is started for them.
pub(crate) fn guides_agents(path: &str) -> bool {
    let is_one = |part: &str| FOR_AGENTS.iter().any(|name| part.eq_ignore_ascii_case(name));
    path.split('/').any(is_one)
}

/// Whether the link at `path` below `root` leads out of `root`, by itself or by another link on
/// its way. One with a full path does: that is another place on another computer.
fn leads_out(root: &Path, path: &Path) -> bool {
    let parts = |path: &Path| -> Option<Vec<OsString>> {
        let mut parts = Vec::new();
        for part in path.components().rev() {
            match part {
                Component::RootDir | Component::Prefix(_) => return None,
                Component::CurDir => {}
                part => parts.push(part.as_os_str().to_owned()),
            }
        }
        Some(parts)
    };
    let Some(mut to_go) = parts(path) else {
        return true;
    };
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(part) = to_go.pop() {
        if part == ".." {
            if !at.pop() {
                return true;
            }
            continue;
        }
        at.push(part);
        if let Ok(target) = std::fs::read_link(root.join(&at)) {
            links += 1;
            let Some(on) = parts(&target).filter(|_| links <= MAX_LINKS) else {
                return true;
            };
            at.pop();
            to_go.extend(on);
        }
    }
    false
}

/// Whether the change `entry` is that the file is not there any more, in the folder or in git.
pub(crate) fn is_gone(entry: &[u8]) -> bool {
    entry[1] == b'D' || entry.starts_with(b"D ")
}

/// The end of a sentence about a file that git would send through a program of the repository's.
const OTHER_PROGRAM: &str = "the settings of this repository name a program for it, which Argus does not start";
/// So many changes are sorted by [`would_stay`]. Somebody who has more of them has another worry.
const MAX_SORTED: usize = 1_000;

/// Which of `changes`, as `git status` lists them for the worktree `dir`, a commit there would
/// leave out, each with the reason: what [`stage_wanted`] would find, and nothing is written for
/// it. `agent` as in [`Author`].
pub(crate) fn would_stay(git: &Quiet, dir: &Path, changes: &[Vec<u8>], agent: bool) -> Result<Vec<LeftOut>> {
    let mut stays: Vec<(&[u8], String)> = Vec::new();
    let mut goes: Vec<&[u8]> = Vec::new();
    for entry in changes.iter().take(MAX_SORTED) {
        match unwanted(dir, entry, agent) {
            Some(why) => stays.push((path_of(entry), why)),
            None if is_gone(entry) => {}
            None => goes.push(path_of(entry)),
        }
    }
    let foreign = &git.filters().foreign;
    if !foreign.is_empty() && !goes.is_empty() {
        let list: Vec<u8> = goes.iter().flat_map(|path| [*path, &[0]].concat()).collect();
        let said = git.fed(&["check-attr", "-z", "--stdin", "filter"], &list)?;
        // For each file its path, the word `filter`, and the name of its filter.
        let said: Vec<&[u8]> = said.split(|b| *b == 0).collect();
        let is_foreign = |name: &[u8]| foreign.iter().any(|one| one.as_bytes() == name);
        let behind = said.as_chunks::<3>().0.iter().filter(|one| is_foreign(one[2]));
        let behind: HashSet<&[u8]> = behind.map(|one| one[0]).collect();
        let behind = goes.iter().filter(|path| behind.contains(*path));
        stays.extend(behind.map(|path| (*path, OTHER_PROGRAM.to_string())));
    }
    stays.sort();
    let left_out = |(path, why): (&[u8], String)| LeftOut {
        path: String::from_utf8_lossy(path).trim_end_matches('/').to_string(),
        why,
    };
    Ok(stays.into_iter().map(left_out).collect())
}

/// Why the change `entry` of the worktree `root` is left out of a commit; `agent` as in [`Author`].
fn unwanted(root: &Path, entry: &[u8], agent: bool) -> Option<String> {
    if is_nested(entry) {
        return Some("it is a repository of its own".to_string());
    }
    let path = String::from_utf8_lossy(path_of(entry)).into_owned();
    if agent && guides_agents(&path) {
        return Some("it says how agents work here, and only a person changes that for the others".to_string());
    }
    // That gives nothing away: whoever takes a password out of the repository does it so.
    if is_gone(entry) {
        return None;
    }
    if looks_secret(&path) {
        return Some(SECRET_NAME.to_string());
    }
    let here = root.join(os_path(path_of(entry)));
    let meta = here.symlink_metadata().ok()?;
    if meta.is_symlink() {
        let out = leads_out(root, &os_path(path_of(entry)));
        return out.then(|| "it is a link that leads out of this folder".to_string());
    }
    // Of a submodule git notes the commit, which may be on this computer only.
    if meta.is_dir() {
        return Some("it is a repository of its own".to_string());
    }
    // One of its folders is a link now: this is a file of another place.
    let Some(here) = real_inside(root, &here) else {
        return Some("it is not in this folder".to_string());
    };
    if meta.len() > MAX_FILE {
        return Some(format!("it is larger than {} MB", MAX_FILE >> 20));
    }
    let key = meta.len() <= MAX_READ && std::fs::read(&here).is_ok_and(|text| holds_key(&path, &text));
    key.then(|| HOLDS_KEY.to_string())
}

#[cfg(unix)]
pub(crate) fn os_path(path: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(path))
}

#[cfg(not(unix))]
pub(crate) fn os_path(path: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(path).into_owned())
}

/// The index of a worktree as it was, which is put back unless [`Before::keep`] is called.
pub(crate) struct Before {
    index: PathBuf,
    /// What was in it, and when it was written: by that git knows which files it reads again.
    was: Option<(Vec<u8>, SystemTime)>,
}

impl Before {
    pub(crate) fn of(git: &Quiet) -> Result<Before> {
        let index = git.text(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
        let index = PathBuf::from(index);
        let written = index.metadata().and_then(|meta| meta.modified()).ok();
        let was = std::fs::read(&index).ok().zip(written);
        Ok(Before { index, was })
    }

    /// What is in the index now stays.
    pub(crate) fn keep(mut self) {
        self.was = None;
    }
}

impl Drop for Before {
    /// As git itself writes it: into a file beside it that says it is being written.
    fn drop(&mut self) {
        let Some((was, written)) = self.was.take() else {
            return;
        };
        let lock = self.index.with_extension("lock");
        let mut open = std::fs::OpenOptions::new();
        if let Ok(mut file) = open.write(true).create_new(true).open(&lock) {
            let done = std::io::Write::write_all(&mut file, &was).and_then(|()| file.set_modified(written));
            if done.and_then(|()| std::fs::rename(&lock, &self.index)).is_err() {
                let _ = std::fs::remove_file(&lock);
            }
        }
    }
}

/// Commit every change of `copy` that git does not ignore, new files among them, with `message`.
/// The copy is a worktree of `project` that Argus made below `data_dir`; it is refused for any
/// other, on the default branch, while another branch than its own is checked out there, and
/// while a merge or the like is not finished.
///
/// `author` is whose name stands in the commit when this computer has none set for git. What
/// is not committed is in [`Committed::left_out`] with the reason, and it lies in the folder as
/// before. A file of that kind that git tracks already stays in the commit as it was. When
/// something goes wrong, nothing is committed and the index is as before.
pub fn commit_all(
    project: &ProjectInfo,
    copy: &Copy,
    data_dir: &Path,
    message: &str,
    author: &Author,
) -> Result<Committed> {
    let message = message.trim();
    if message.is_empty() || message.contains('\0') {
        bail!("a commit needs a message, without NUL characters");
    }
    let _held = hold_for_a_step(&project.root)?;
    let place = made_here(project, &copy.path, data_dir)?;
    let git = Quiet::in_place(&place, LIMIT)?;
    git.refuse_programs()?;
    let status = git.status(&["--no-renames", "--untracked-files=no"])?;
    let branch = status
        .branch
        .ok_or_else(|| anyhow!("this worktree is on no branch, so Argus commits nothing in it"))?;
    let refs = git::refs(&project.root);
    if refs.is_empty() {
        bail!("git did not say which branches there are, so nothing was committed");
    }
    if git::default_branch(&refs).is_some_and(|(name, _)| name == branch) {
        bail!("{branch} is the default branch, and Argus commits nothing to it by itself");
    }
    if branch != copy.branch {
        bail!("another branch is checked out in this copy ({branch}), so Argus commits nothing in it");
    }
    if let Some(why) = stopped_at(&place.entry, status.unmerged) {
        bail!("{why}");
    }
    let head = status
        .oid
        .ok_or_else(|| anyhow!("{branch} has no commit yet, make a first one"))?;
    // Else the half of a step forward would go out as a change of this member.
    crate::lane::take_back(&git, &place, &head).context("nothing was committed")?;
    let before = Before::of(&git)?;
    let made = commit_changes(&git, &place.folder, &branch, &head, message, author);
    let made = made.context("nothing was committed")?;
    before.keep();
    Ok(made)
}

/// `git` with a name for a commit: the one this computer has for git, else the one of `author`.
/// Without either git makes one up from the names of the user and the computer.
pub(crate) fn with_name(git: &Quiet, author: &Author) -> Quiet {
    let has = |who: &str| {
        let asked = git.output(&["-c", "user.useConfigOnly=true", "var", who]);
        asked.is_ok_and(|out| out.ok)
    };
    if has("GIT_AUTHOR_IDENT") && has("GIT_COMMITTER_IDENT") {
        return git.clone();
    }
    let both = ["AUTHOR", "COMMITTER"].into_iter();
    both.fold(git.clone(), |git, who| {
        git.with(&format!("GIT_{who}_NAME"), &author.name)
            .with(&format!("GIT_{who}_EMAIL"), &author.email)
    })
}

/// What [`stage_wanted`] found in a worktree.
pub(crate) struct Staged {
    /// How many files are changed.
    pub changed: usize,
    /// Those that are not in the index as they are, by their paths, each with the reason.
    pub left_out: Vec<(FileRow, String)>,
}

/// Put every change of the worktree `dir` into the index that `git` works with, but those that
/// should not get to others without somebody looking: of them the index has what the commit
/// `head` has. An error when there are more than `most` changes. `agent` as in [`Author`].
pub(crate) fn stage_wanted(git: &Quiet, dir: &Path, head: &str, most: usize, agent: bool) -> Result<Staged> {
    stage_those(git, dir, head, most, agent, |_| true)
}

/// The same for the files that git tracks: a new one is as if it was not there.
pub(crate) fn stage_tracked(git: &Quiet, dir: &Path, head: &str, most: usize) -> Result<Staged> {
    stage_those(git, dir, head, most, false, |entry| !entry.starts_with(b"??"))
}

fn stage_those(
    git: &Quiet,
    dir: &Path,
    head: &str,
    most: usize,
    agent: bool,
    is_one: impl Fn(&[u8]) -> bool,
) -> Result<Staged> {
    let (variables, limit) = (git.variables(), git.limit());
    let listed = entries(dir, git.filters(), &variables, limit)?;
    let listed = listed.split(|b| *b == 0).filter(|entry| !path_of(entry).is_empty());
    let listed: Vec<&[u8]> = listed.filter(|entry| is_one(entry)).collect();
    let changed = listed.len();
    if changed > most {
        bail!("{changed} files are changed here, and Argus looks at no more than {most}");
    }
    let mut left_out: Vec<(&[u8], String)> = Vec::new();
    let mut wanted = Vec::new();
    for entry in listed {
        match unwanted(dir, entry, agent) {
            Some(why) => left_out.push((entry, why)),
            None => wanted.push(entry),
        }
    }
    let (gone, here): (Vec<&[u8]>, _) = wanted.into_iter().partition(|entry| is_gone(entry));
    // To take a file out needs no filter, so those behind one of the repository's go too.
    let mut filters = git.filters().clone();
    filters.foreign.clear();
    stage_some(dir, gone, &filters, &variables, limit)?;
    let behind = stage_some(dir, here.clone(), git.filters(), &variables, limit)?;
    let behind: HashSet<&str> = behind.iter().map(|row| row.path.as_str()).collect();
    for entry in here {
        if behind.contains(&*String::from_utf8_lossy(path_of(entry))) {
            left_out.push((entry, OTHER_PROGRAM.to_string()));
        }
    }
    // Somebody may have put them into the index already.
    let known = left_out.iter().filter(|(entry, _)| !entry.starts_with(b"??"));
    let known: Vec<u8> = known.flat_map(|(entry, _)| [path_of(entry), &[0]].concat()).collect();
    if !known.is_empty() {
        let back = [
            "reset",
            "--quiet",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
            head,
        ];
        git.clone().with("GIT_LITERAL_PATHSPECS", "1").fed(&back, &known)?;
    }
    let mut left_out: Vec<(FileRow, String)> = left_out.into_iter().map(|(entry, why)| (unread(entry), why)).collect();
    for (row, _) in &mut left_out {
        row.path.truncate(row.path.trim_end_matches('/').len());
    }
    left_out.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    Ok(Staged { changed, left_out })
}

/// The commit on `branch`, which is at `head`.
fn commit_changes(
    git: &Quiet,
    dir: &Path,
    branch: &str,
    head: &str,
    message: &str,
    author: &Author,
) -> Result<Committed> {
    let staged = stage_wanted(git, dir, head, usize::MAX, author.agent)?;
    let left_out = staged.left_out.into_iter();
    let left_out = left_out.map(|(row, why)| LeftOut { path: row.path, why });
    let left_out = left_out.collect();
    let tree = git.text(&["write-tree"])?;
    if tree == git.text(&["rev-parse", "--verify", &format!("{head}^{{tree}}")])? {
        return Ok(Committed {
            commit: None,
            files: 0,
            left_out,
        });
    }
    let make = ["commit-tree", &tree, "-p", head, "-F", "-"];
    let commit = with_name(git, author).fed(&make, format!("{message}\n").as_bytes())?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    let note = format!("commit: {}", message.lines().next().unwrap_or_default());
    // Not when the branch has moved in the meantime.
    git.run(&[
        "update-ref",
        "-m",
        &note,
        &format!("refs/heads/{branch}"),
        &commit,
        head,
    ])?;
    let args = ["diff-tree", "-r", "--no-renames", "--name-only", "-z", head, &commit];
    // It is made, whatever can be said about it.
    let files = git.run(&args).unwrap_or_default();
    Ok(Committed {
        commit: Some(commit),
        files: files.split(|b| *b == 0).filter(|name| !name.is_empty()).count(),
        left_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_whether_a_file_is_likely_to_hold_a_secret() {
        for path in [
            ".env",
            "web/.env",
            "web/.env/",
            ".env.local",
            ".ENV.Production",
            ".envrc",
            "certs/server.pem",
            "server.KEY",
            "a.p12",
            "a.pfx",
            "id_rsa",
            "id_rsa.pub",
            "ssh/id_ed25519_work",
            "release.keystore",
            "credentials",
            "credentials.json",
            "aws/credentials.csv",
            "config/credentials.yml.enc",
            ".npmrc",
            "web\\.netrc",
            ".pypirc",
            "terraform.tfstate",
            "terraform.tfstate.backup",
        ] {
            assert!(looks_secret(path), "{path}");
        }
        for path in [
            ".env.example",
            ".env.sample",
            ".env.template",
            "web/.env.dist",
            ".env.production.example",
            "credentials.json.example",
            "environment.ts",
            ".environment",
            "src/env.rs",
            "src/credentials.rs",
            "web/credentials-form.tsx",
            "keys.md",
            "monkey",
            "secrets/readme.md",
            "credentials/readme.md",
            "",
        ] {
            assert!(!looks_secret(path), "{path}");
        }
    }

    #[test]
    fn a_key_is_seen_in_what_a_file_says() {
        let account = br#"{ "type": "service_account", "project_id": "cart-demo", "private_key": "-----BEGIN" }"#;
        assert!(holds_key("infra/deploy.json", account));
        assert!(!holds_key("infra/deploy.ts", account));
        assert!(!holds_key("a.json", br#"{ "type": "service_account" }"#));
        for kind in ["", "RSA ", "OPENSSH ", "ENCRYPTED "] {
            let key = format!("\n-----BEGIN {kind}PRIVATE KEY-----\r\nMIIB\n-----END {kind}PRIVATE KEY-----\n");
            assert!(holds_key("deploy", key.as_bytes()), "{kind}");
        }
        assert!(!holds_key(
            "deploy.pub",
            b"-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----\n"
        ));
        let test = b"const KEY: &str = \"-----BEGIN PRIVATE KEY-----\";\n";
        assert!(!holds_key("src/key.rs", test), "a program that knows such files");
        assert!(!holds_key("empty", b""));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_followed_to_where_it_leads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("tree");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/file"), "x").unwrap();
        let link = |at: &str, to: &str| std::os::unix::fs::symlink(to, root.join(at)).unwrap();
        link("a/up", "../a/file");
        link("a/b/top", "../..");
        link("a/b/out", "../../../elsewhere");
        link("full", root.join("a/file").to_str().unwrap());
        link("there", "a/b/top/a/file");
        // By their names these two stay inside. `a/b/top` is the top folder, and above it is out.
        link("by_way", "a/b/top/../tree/a/file");
        link("self", "self");
        link("missing", "a/not/there");
        for inside in ["a/up", "a/b/top", "there", "missing", "a/file"] {
            assert!(!leads_out(&root, Path::new(inside)), "{inside}");
        }
        for outside in ["a/b/out", "full", "by_way", "self"] {
            assert!(leads_out(&root, Path::new(outside)), "{outside}");
        }
    }
}

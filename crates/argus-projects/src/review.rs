//! "Review its work": what a worktree changed against the default branch,
//! uncommitted work included, without touching the agent's index.
//!
//! Ported from github.com/mikelgarciaurbina/adar src/main/git/read/workReview.ts, MIT, (c) 2026 Mikel Garcia
//! (see THIRD_PARTY_NOTICES.md). Base = `merge-base HEAD <default ref>`; head =
//! HEAD, or, when the worktree is dirty, a snapshot tree written through a
//! temporary copy of its index (`GIT_INDEX_FILE`), so the same files always
//! give the same tree id. No snapshot above 5000 dirty files. Generated files
//! (lockfiles, builds) are marked so the app can fold them.

use crate::agents;
use crate::git::{self, Filters};
use anyhow::{anyhow, Result};
use argus_core::process::scratch_dir;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// More dirty files than this and no snapshot is made.
pub(crate) const MAX_SNAPSHOT_FILES: usize = 5000;
/// Commits listed between base and head.
const MAX_COMMITS: usize = 500;
/// Lines of one file's diff before it is cut.
const MAX_DIFF_LINES: usize = 5000;
/// Characters of one diff line.
const MAX_LINE_CHARS: usize = 2000;
/// Git's empty tree, the base of a worktree with no commit yet.
pub(crate) const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// One changed file of a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileRow {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
    pub generated: bool,
    pub binary: bool,
}

/// A prepared review of one worktree.
#[derive(Debug, Clone)]
pub(crate) struct Review {
    pub worktree: String,
    pub branch: Option<String>,
    pub base: String,
    pub base_ref: Option<String>,
    pub head: String,
    pub snapshot: Option<String>,
    pub dirty: i64,
    pub commits: Vec<Value>,
    pub files: Vec<FileRow>,
}

impl Review {
    /// What the diff is taken to: the snapshot tree, else HEAD.
    fn target(&self) -> &str {
        self.snapshot.as_deref().unwrap_or(&self.head)
    }

    pub(crate) fn json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| {
                json!({ "path": f.path, "old_path": f.old_path, "status": f.status, "additions": f.additions,
                        "deletions": f.deletions, "generated": f.generated, "binary": f.binary })
            })
            .collect();
        json!({
            "worktree": self.worktree, "branch": self.branch, "base": self.base, "base_ref": self.base_ref,
            "head": self.head, "snapshot": self.snapshot, "dirty": self.dirty,
            "commits": self.commits, "files": files,
        })
    }

    /// The file `path` names, if it is one of this review's.
    pub(crate) fn file(&self, path: &str) -> Option<&FileRow> {
        self.files
            .iter()
            .find(|f| f.path == path || f.old_path.as_deref() == Some(path))
    }
}

/// A unique temporary index file, also for two callers in the same instant.
pub(crate) fn temp_index() -> PathBuf {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let n = MADE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    scratch_dir().join(format!("argus-review-{}-{nanos}-{n}.index", std::process::id()))
}

/// Copy an index with the time it was written. Git goes by that: a file of the same second or
/// a later one it reads again, and one that seems older it takes for unchanged.
pub(crate) fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    let written = from.metadata()?.modified()?;
    File::options().write(true).open(to)?.set_modified(written)
}

/// The path of an entry of `git status --porcelain=v1 -z`: `XY <path>`.
pub(crate) fn path_of(entry: &[u8]) -> &[u8] {
    entry.get(3..).unwrap_or_default()
}

/// Whether an entry is a repository that only lies in the folder. Git goes into every other
/// new folder.
pub(crate) fn is_nested(entry: &[u8]) -> bool {
    entry.starts_with(b"??") && entry.ends_with(b"/")
}

/// A changed file that is listed and not read.
pub(crate) fn unread(entry: &[u8]) -> FileRow {
    let status = match entry {
        [b'?' | b'A', ..] => "A",
        [b'D', ..] | [_, b'D', ..] => "D",
        _ => "M",
    };
    FileRow {
        path: String::from_utf8_lossy(path_of(entry)).into_owned(),
        old_path: None,
        status: status.to_string(),
        additions: 0,
        deletions: 0,
        generated: false,
        binary: true,
    }
}

/// The folders of an index, which `git ls-files -z` lists, by their names in
/// small letters.
fn folders_of(listed: &[u8]) -> HashMap<Vec<u8>, &[u8]> {
    let mut folders = HashMap::new();
    let mut last: &[u8] = b"";
    for path in listed.split(|b| *b == 0) {
        let ends = (0..path.len()).filter(|at| path[*at] == b'/');
        let folder = &path[..ends.clone().next_back().unwrap_or(0)];
        if folder != last {
            last = folder;
            for name in ends.map(|end| &path[..end]) {
                folders.entry(name.to_ascii_lowercase()).or_insert(name);
            }
        }
    }
    folders
}

/// The entry of a new file, with its folders written as `git add` writes them: as
/// in the index. On most Macs `Button` and `button` are one folder; in git, and
/// where the code may run, they are two.
fn in_known_folders(entry: &[u8], folders: &HashMap<Vec<u8>, &[u8]>) -> Vec<u8> {
    let mut entry = entry.to_vec();
    let mut from = 3;
    for at in 3..entry.len() {
        if entry[at] == b'/' {
            if let Some(name) = folders.get(&entry[3..at].to_ascii_lowercase()) {
                entry[from..at].copy_from_slice(&name[from - 3..]);
                from = at + 1;
            }
        }
    }
    entry
}

/// Every change of the worktree against its index, or the one `env` names, and of that index
/// against the last commit: what `git status --porcelain=v1 -z` lists, to be split at the NUL
/// characters. None of `filters` is started, and no git in a submodule.
pub(crate) fn entries(wt: &Path, filters: &Filters, env: &[(&str, &OsStr)], limit: Duration) -> Result<Vec<u8>> {
    let status = [
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
    ];
    let status = [filters.settings(), status.to_vec()].concat();
    git::output_from(wt, &status, env, Stdio::null(), limit)?.good(&status)
}

/// Put every change of the worktree into its index, or the one `env` names, as
/// `git add -A` does. Not with that: it starts git inside submodules (see
/// [`git::status`]). It also takes the repositories that only lie in the folder:
/// git notes a commit that nobody else can get, and fails when there is none yet.
///
/// What the index has already stays as it is, whatever is on the disk: a file that
/// was only taken out of git is still there, and one that a sparse checkout leaves
/// away is not.
///
/// None of `filters` is started. The files that go through a foreign one are left
/// out and returned: git-crypt is one, and what it hides must not get into the
/// repository as it is.
pub(crate) fn stage(wt: &Path, filters: &Filters, env: &[(&str, &OsStr)], limit: Duration) -> Result<Vec<FileRow>> {
    let changed = entries(wt, filters, env, limit)?;
    let entries = changed.split(|b| *b == 0);
    let entries = entries.filter(|entry| !path_of(entry).is_empty() && !is_nested(entry));
    stage_some(wt, entries.collect(), filters, env, limit)
}

/// The same with some of the changes that [`entries`] lists.
pub(crate) fn stage_some(
    wt: &Path,
    mut entries: Vec<&[u8]>,
    filters: &Filters,
    env: &[(&str, &OsStr)],
    limit: Duration,
) -> Result<Vec<FileRow>> {
    let with = |args: &[&'static str]| [filters.settings(), args.to_vec()].concat();
    let mut left_out = Vec::new();
    let list = temp_index().with_extension("paths");
    let tell = |args: &[&str], entries: &[&[u8]]| -> Result<Vec<u8>> {
        let paths = entries.iter().flat_map(|entry| [path_of(entry), &[0]].concat());
        std::fs::write(&list, paths.collect::<Vec<u8>>())?;
        git::output_from(wt, args, env, File::open(&list)?.into(), limit)?.good(args)
    };
    let result = (|| {
        if !filters.foreign.is_empty() {
            let said = tell(&["check-attr", "-z", "--stdin", "filter"], &entries)?;
            // For each file its path, the word `filter`, and the name of its filter.
            let said: Vec<&[u8]> = said.split(|b| *b == 0).collect();
            let is_foreign = |name: &[u8]| filters.foreign.iter().any(|one| one.as_bytes() == name);
            let foreign = said.as_chunks::<3>().0.iter().filter(|one| is_foreign(one[2]));
            let foreign: HashSet<&[u8]> = foreign.map(|one| one[0]).collect();
            (left_out, entries) = entries.iter().partition(|entry| foreign.contains(path_of(entry)));
        }
        entries.retain(|entry| entry[1] != b' ');
        // Git does not look behind a link, which may stand where the folder of a
        // deleted file was. Of a conflict the letters say nothing about the disk.
        let gone = |entry: &&[u8]| entry[1] == b'D' && !matches!(entry[0], b'U' | b'D');
        let (gone, here): (Vec<_>, Vec<_>) = entries.iter().partition(|entry| gone(entry));
        // To write an index git reads the files again that changed a moment ago, whichever they are.
        tell(&with(&["update-index", "--force-remove", "-z", "--stdin"]), &gone)?;
        let mut here: Vec<Vec<u8>> = here.into_iter().map(<[u8]>::to_vec).collect();
        let is_new = |entry: &[u8]| entry.starts_with(b"??") && entry.contains(&b'/');
        if here.iter().any(|entry| is_new(entry)) && git::ignores_case(wt, env) {
            let listed = git::output_from(wt, &["ls-files", "-z"], env, Stdio::null(), limit)?.good(&["ls-files"])?;
            let folders = folders_of(&listed);
            for entry in here.iter_mut().filter(|entry| is_new(entry)) {
                *entry = in_known_folders(entry, &folders);
            }
        }
        let here: Vec<&[u8]> = here.iter().map(Vec::as_slice).collect();
        let update = with(&["update-index", "--add", "--remove", "--replace", "-z", "--stdin"]);
        tell(&update, &here)
    })();
    let _ = std::fs::remove_file(&list);
    result?;
    Ok(left_out.into_iter().map(unread).collect())
}

/// The tree of the worktree's files as they are now (tracked and untracked,
/// ignored files left out), written through a copy of its index, and the changed
/// files that are not in it.
fn snapshot_tree(wt: &Path) -> Result<(String, Vec<FileRow>)> {
    let index = git::text(wt, &["rev-parse", "--path-format=absolute", "--git-path", "index"])
        .ok_or_else(|| anyhow!("cannot find the worktree's index"))?;
    let tmp = temp_index();
    let result = (|| {
        if Path::new(&index).is_file() {
            copy_index(Path::new(&index), &tmp)?;
        }
        let path = git::path_with_lfs();
        let env = [("GIT_INDEX_FILE", tmp.as_os_str()), ("PATH", &path)];
        let filters = git::filters(wt)?;
        let left_out = stage(wt, &filters, &env, git::TIMEOUT)?;
        // It reads the files again that changed a moment ago.
        let write = [filters.settings(), vec!["write-tree"]].concat();
        let tree = git::output(wt, &write, &env)?.good(&write)?;
        Ok((String::from_utf8_lossy(&tree).trim().to_string(), left_out))
    })();
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("index.lock"));
    result
}

/// Lockfiles and other files tools write.
const GENERATED_NAMES: [&str; 21] = [
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "Gemfile.lock",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "composer.lock",
    "go.sum",
    "go.work.sum",
    "flake.lock",
    "Podfile.lock",
    "pubspec.lock",
    "mix.lock",
    "packages.lock.json",
    "gradle.lockfile",
    "deno.lock",
];
const GENERATED_SUFFIXES: [&str; 6] = [".min.js", ".min.css", ".map", ".pb.go", "_pb2.py", ".snap"];
const GENERATED_DIRS: [&str; 9] = [
    "dist",
    "build",
    "out",
    "target",
    "node_modules",
    "vendor",
    "__generated__",
    "generated",
    ".next",
];

/// True for a lockfile, a minified or generated file, or a file in a build folder.
pub(crate) fn generated_by_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    GENERATED_NAMES.contains(&name)
        || GENERATED_SUFFIXES.iter().any(|s| name.ends_with(s))
        || path.split('/').rev().skip(1).any(|dir| GENERATED_DIRS.contains(&dir))
}

/// Paths marked `linguist-generated` in `.gitattributes`. `env` can say which repository it is.
pub(crate) fn generated_by_attribute(wt: &Path, paths: &[&str], env: &[(&str, &OsStr)]) -> HashSet<String> {
    if paths.is_empty() {
        return HashSet::new();
    }
    let mut args = vec!["check-attr", "-z", "linguist-generated", "--"];
    args.extend(paths.iter().take(2000));
    let Ok(out) = git::output(wt, &args, env).and_then(|out| out.good(&args)) else {
        return HashSet::new();
    };
    let text = String::from_utf8_lossy(&out);
    let f: Vec<&str> = text.split('\0').collect();
    f.chunks(3)
        .filter(|c| c.len() == 3 && matches!(c[2], "set" | "true"))
        .map(|c| c[0].to_string())
        .collect()
}

/// Parse `diff --name-status -z` and `diff --numstat -z` into file rows.
fn parse_files(name_status: &[u8], numstat: &[u8]) -> Vec<FileRow> {
    let ns = String::from_utf8_lossy(name_status);
    let mut fields = ns.split('\0').filter(|f| !f.is_empty());
    let mut rows = Vec::new();
    while let Some(code) = fields.next() {
        let letter = code.chars().next().unwrap_or('M');
        let (old_path, path) = if matches!(letter, 'R' | 'C') {
            let old = fields.next().unwrap_or("").to_string();
            (Some(old), fields.next().unwrap_or("").to_string())
        } else {
            (None, fields.next().unwrap_or("").to_string())
        };
        if path.is_empty() {
            continue;
        }
        rows.push(FileRow {
            path,
            old_path,
            status: letter.to_string(),
            additions: 0,
            deletions: 0,
            generated: false,
            binary: false,
        });
    }
    let nm = String::from_utf8_lossy(numstat);
    let mut fields = nm.split('\0');
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (adds, dels, rest) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
        let path = match rest {
            // A rename: the paths follow as two fields.
            Some("") => {
                let _old = fields.next();
                fields.next().unwrap_or("").to_string()
            }
            Some(p) => p.to_string(),
            None => continue,
        };
        if let Some(row) = rows.iter_mut().find(|r| r.path == path) {
            row.binary = adds == "-" && dels == "-";
            row.additions = adds.parse().unwrap_or(0);
            row.deletions = dels.parse().unwrap_or(0);
        }
    }
    rows
}

/// How a diff is made that starts no program and finds renamed files.
pub(crate) const DIFF: [&str; 5] = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M"];

/// The files that differ between two commits or trees, with their counts of lines. `git` runs
/// one command.
pub(crate) fn files_between(
    git: &dyn Fn(&[&str]) -> Result<Vec<u8>>,
    base: &str,
    target: &str,
) -> Result<Vec<FileRow>> {
    if base == target {
        return Ok(Vec::new());
    }
    let list = |format: &str| git(&[&DIFF[..], &["-z", format, base, target]].concat());
    Ok(parse_files(&list("--name-status")?, &list("--numstat")?))
}

/// The commits that `head` has and `base` has not, the newest first. `branch` and `folder` of
/// the worktree they were made in can say which agent made them.
pub(crate) fn commits_between(
    git: &dyn Fn(&[&str]) -> Result<Vec<u8>>,
    base: &str,
    head: &str,
    branch: Option<&str>,
    folder: Option<&str>,
) -> Result<Vec<Value>> {
    let range = format!("{base}..{head}");
    let n = format!("-n{MAX_COMMITS}");
    let out = git(&[
        "log",
        "--no-color",
        "--no-show-signature",
        &n,
        "--format=%H%x1f%at%x1f%s%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1d)%x1e",
        &range,
        "--",
    ])?;
    let commits = String::from_utf8_lossy(&out)
        .split('\u{1e}')
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches('\n').split('\u{1f}').collect();
            if f.len() < 3 || f[0].is_empty() {
                return None;
            }
            let trailers: Vec<&str> = f.get(3).map(|t| t.split('\u{1d}').collect()).unwrap_or_default();
            let agent = agents::agent_of(&trailers, branch, folder);
            Some(json!({ "sha": f[0], "subject": f[2], "at": f[1].parse::<i64>().unwrap_or(0), "agent": agent }))
        })
        .collect();
    Ok(commits)
}

/// What a worktree changed, before anything is said about its files and commits.
pub(crate) struct Changed {
    pub st: git::Status,
    /// HEAD, or the empty tree before the first commit.
    pub head: String,
    /// The commit the work began at: the merge base with the default branch.
    /// Without one it is `head`, and only what is not committed counts.
    pub base: String,
    /// The ref `base` was found with; `None` without a common commit.
    pub base_ref: Option<String>,
    pub snapshot: Option<String>,
    pub files: Vec<FileRow>,
}

/// The files the worktree at `wt` changed against `default_ref`, work that is not
/// committed included, each with its counts of lines.
pub(crate) fn changed(wt: &Path, default_ref: Option<&str>) -> Result<Changed> {
    let st = git::status(wt).ok_or_else(|| anyhow!("cannot read the worktree's status"))?;
    let dirty = st.changed.len();
    let head = st.oid.clone().unwrap_or_else(|| EMPTY_TREE.to_string());
    let merge_base = default_ref.and_then(|r| st.oid.as_ref().and_then(|_| git::text(wt, &["merge-base", "HEAD", r])));
    let (base, base_ref) = match merge_base {
        Some(b) if !b.is_empty() => (b, default_ref.map(String::from)),
        _ => (head.clone(), None),
    };
    let made = if dirty > 0 && dirty <= MAX_SNAPSHOT_FILES {
        snapshot_tree(wt).ok()
    } else {
        None
    };
    let (snapshot, mut left_out) = made.map_or((None, Vec::new()), |(tree, rows)| (Some(tree), rows));
    let target = snapshot.clone().unwrap_or_else(|| head.clone());
    let mut files = files_between(&|args| git::run(wt, args), &base, &target)?;
    left_out.retain(|row| files.iter().all(|f| f.path != row.path));
    if !left_out.is_empty() {
        files.append(&mut left_out);
        files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    Ok(Changed {
        st,
        head,
        base,
        base_ref,
        snapshot,
        files,
    })
}

/// Review the worktree at `wt` against `default_ref` (`origin/main`).
pub(crate) fn prepare(wt: &Path, default_ref: Option<&str>) -> Result<Review> {
    let Changed {
        st,
        head,
        base,
        base_ref,
        snapshot,
        mut files,
    } = changed(wt, default_ref)?;
    let dirty = st.changed.len();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let by_attribute = generated_by_attribute(wt, &paths, &[]);
    for f in &mut files {
        f.generated = generated_by_name(&f.path) || by_attribute.contains(&f.path);
    }
    let wt_text = wt.to_string_lossy().to_string();
    let commits = if st.oid.is_some() && base != head {
        let git = |args: &[&str]| git::run(wt, args);
        commits_between(&git, &base, "HEAD", st.branch.as_deref(), Some(&wt_text)).unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(Review {
        worktree: wt_text,
        branch: st.branch,
        base,
        base_ref,
        head,
        snapshot,
        dirty: dirty as i64,
        commits,
        files,
    })
}

/// The unified diff of one file of `review`, as hunks of numbered lines.
pub(crate) fn diff(wt: &Path, review: &Review, file: &FileRow) -> Result<Value> {
    let mut args = [&DIFF[..], &["-U3", review.base.as_str(), review.target(), "--"]].concat();
    if let Some(old) = file.old_path.as_deref() {
        args.push(old);
    }
    args.push(&file.path);
    let out = if file.binary || review.base == review.target() {
        Vec::new()
    } else {
        // `app/[id]/page.tsx` is one file, and no pattern that `app/i/page.tsx` fits too.
        git::output(wt, &args, &[("GIT_LITERAL_PATHSPECS", OsStr::new("1"))])?.good(&args)?
    };
    let (hunks, truncated) = parse_unified(&String::from_utf8_lossy(&out));
    Ok(json!({ "path": file.path, "truncated": truncated, "hunks": hunks }))
}

/// Hunks of a unified diff, cut after [`MAX_DIFF_LINES`] lines.
pub(crate) fn parse_unified(text: &str) -> (Vec<Value>, bool) {
    let mut hunks: Vec<Value> = Vec::new();
    let mut lines: Vec<Value> = Vec::new();
    let mut header: Option<String> = None;
    let (mut old, mut new) = (0i64, 0i64);
    let mut count = 0usize;
    let mut truncated = false;
    let flush = |header: &mut Option<String>, lines: &mut Vec<Value>, hunks: &mut Vec<Value>| {
        if let Some(h) = header.take() {
            hunks.push(json!({ "header": h, "lines": std::mem::take(lines) }));
        }
    };
    for line in text.lines() {
        if line.starts_with("@@") {
            flush(&mut header, &mut lines, &mut hunks);
            // `@@ -a,b +c,d @@ context`
            let nums = |sign: char| -> i64 {
                line.split_whitespace()
                    .find(|p| p.starts_with(sign))
                    .and_then(|p| p[1..].split(',').next()?.parse().ok())
                    .unwrap_or(0)
            };
            old = nums('-');
            new = nums('+');
            header = Some(line.to_string());
            continue;
        }
        if header.is_none() {
            continue;
        }
        if count >= MAX_DIFF_LINES {
            truncated = true;
            break;
        }
        let text_of = |l: &str| crate::util::cut(l.get(1..).unwrap_or(""), MAX_LINE_CHARS);
        let row = match line.as_bytes().first() {
            Some(b'+') => {
                new += 1;
                json!({ "kind": "add", "old": null, "new": new - 1, "text": text_of(line) })
            }
            Some(b'-') => {
                old += 1;
                json!({ "kind": "del", "old": old - 1, "new": null, "text": text_of(line) })
            }
            Some(b'\\') => continue,
            _ => {
                old += 1;
                new += 1;
                json!({ "kind": "ctx", "old": old - 1, "new": new - 1, "text": text_of(line) })
            }
        };
        lines.push(row);
        count += 1;
    }
    flush(&mut header, &mut lines, &mut hunks);
    (hunks, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git in a test, as it must succeed.
    fn run(at: &Path, args: &[&str]) {
        let me = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
        git::run(at, &[&me, args].concat()).unwrap();
    }

    #[test]
    fn a_snapshot_has_every_kind_of_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in ["gone.txt", "folder", "moved.txt", "same.txt"] {
            std::fs::write(root.join(file), "x\n").unwrap();
        }
        run(root, &["init", "-q"]);
        run(root, &["add", "."]);
        run(root, &["commit", "-qm", "x"]);
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        std::fs::remove_file(root.join("folder")).unwrap();
        std::fs::create_dir(root.join("folder")).unwrap();
        std::fs::write(root.join("folder/in it"), "i\n").unwrap();
        run(root, &["mv", "moved.txt", "new ü.txt"]);
        // No longer tracked, but still there.
        run(root, &["rm", "-q", "--cached", "same.txt"]);
        // Neither is a file of this repository, and git refuses the first.
        for nested in ["empty", "own"] {
            std::fs::create_dir(root.join(nested)).unwrap();
            std::fs::write(root.join(nested).join("x.txt"), "x\n").unwrap();
            run(&root.join(nested), &["init", "-q"]);
        }
        run(&root.join("own"), &["add", "."]);
        run(&root.join("own"), &["commit", "-qm", "x"]);
        let (tree, left_out) = snapshot_tree(root).unwrap();
        let names = git::text(root, &["ls-tree", "-r", "--name-only", &tree]).unwrap();
        assert_eq!(names, "folder/in it\nnew ü.txt\nsame.txt");
        assert_eq!(left_out, []);
    }

    /// As git-crypt or `nbstripout --install` set it up, in the settings of the
    /// repository itself.
    #[cfg(unix)]
    #[test]
    fn a_file_behind_a_filter_of_the_repository_is_listed_and_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitattributes"), "*.key filter=hide\n").unwrap();
        for file in ["a.txt", "gone.key", "old.key", "same.key"] {
            std::fs::write(root.join(file), "x\n").unwrap();
        }
        run(root, &["init", "-q"]);
        let mark = root.join(".git/ran");
        let hide = format!("touch {}; sed s/secret/hidden/", mark.display());
        run(root, &["config", "filter.hide.clean", &hide]);
        run(root, &["config", "filter.hide.required", "true"]);
        run(root, &["add", "."]);
        run(root, &["commit", "-qm", "x"]);
        std::fs::remove_file(&mark).unwrap();
        for (file, text) in [("a.txt", "y\n"), ("old.key", "secret 1\n"), ("new.key", "secret 2\n")] {
            std::fs::write(root.join(file), text).unwrap();
        }
        std::fs::remove_file(root.join("gone.key")).unwrap();
        let review = prepare(root, None).unwrap();
        let rows = review
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_str(), f.binary));
        assert_eq!(
            rows.collect::<Vec<_>>(),
            [
                ("a.txt", "M", false),
                ("gone.key", "D", true),
                ("new.key", "A", true),
                ("old.key", "M", true)
            ]
        );
        assert!(!mark.exists(), "the filter ran");
        for text in ["secret 1\n", "secret 2\n"] {
            let file = root.join(".git/text");
            std::fs::write(&file, text).unwrap();
            let id = git::text(root, &["hash-object", "--no-filters", file.to_str().unwrap()]).unwrap();
            assert!(
                git::run(root, &["cat-file", "-e", &id]).is_err(),
                "{text:?} is in the repository"
            );
        }
        let hidden = review.file("old.key").unwrap();
        assert_eq!(diff(root, &review, hidden).unwrap()["hunks"], json!([]));
    }

    #[cfg(unix)]
    #[test]
    fn nothing_an_agent_left_in_a_submodule_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let (root, sub) = (dir.path().join("repo"), dir.path().join("repo/sub"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("s.txt"), "one\n").unwrap();
        std::fs::write(root.join("a.txt"), "x\n").unwrap();
        for at in [&sub, &root] {
            run(at, &["init", "-q"]);
            run(at, &["add", "."]);
            run(at, &["commit", "-qm", "x"]);
        }
        let mark = dir.path().join("ran");
        let touch = format!("touch {}; cat", mark.display());
        run(&sub, &["config", "filter.evil.clean", &touch]);
        std::fs::write(sub.join(".git/info/attributes"), "*.txt filter=evil\n").unwrap();
        // Of the same size, so that git has to read it.
        std::fs::write(sub.join("s.txt"), "two\n").unwrap();
        let ignored = "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = none\n";
        std::fs::write(root.join(".gitmodules"), ignored).unwrap();
        std::fs::write(root.join("a.txt"), "y\n").unwrap();
        let review = prepare(&root, None).unwrap();
        let paths: Vec<&str> = review.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!((review.dirty, paths), (2, vec![".gitmodules", "a.txt"]));
        assert!(!mark.exists(), "a program of the submodule's settings ran");
    }

    #[test]
    fn a_path_with_brackets_is_no_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, &["init", "-q"]);
        for (text, message) in [("one\n", "First"), ("two\n", "Second")] {
            for folder in ["app/[id]", "app/i"] {
                std::fs::create_dir_all(root.join(folder)).unwrap();
                std::fs::write(root.join(folder).join("page.tsx"), format!("{folder} {text}")).unwrap();
            }
            if message == "First" {
                run(root, &["add", "."]);
                run(root, &["commit", "-qm", message]);
            }
        }
        let review = prepare(root, None).unwrap();
        let row = review.file("app/[id]/page.tsx").unwrap();
        let hunks = diff(root, &review, row).unwrap()["hunks"].clone();
        assert_eq!(hunks.as_array().unwrap().len(), 1, "{hunks}");
        assert_eq!(hunks[0]["lines"][1]["text"], "app/[id] two");
    }

    #[test]
    fn generated_files() {
        for p in [
            "Cargo.lock",
            "web/package-lock.json",
            "dist/app.js",
            "a/b.min.js",
            "x/target/debug/y",
        ] {
            assert!(generated_by_name(p), "{p}");
        }
        for p in ["src/main.rs", "build.rs", "docs/distribution.md"] {
            assert!(!generated_by_name(p), "{p}");
        }
    }

    #[test]
    fn file_rows_join_name_status_and_numstat() {
        let rows = parse_files(
            b"M\0src/a.rs\0R090\0old.rs\0new.rs\0A\0logo.png\0",
            b"4\t1\tsrc/a.rs\x002\t0\t\x00old.rs\x00new.rs\x00-\t-\tlogo.png\x00",
        );
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].additions, rows[0].deletions), (4, 1));
        assert_eq!(rows[1].old_path.as_deref(), Some("old.rs"));
        assert_eq!((rows[1].status.as_str(), rows[1].additions), ("R", 2));
        assert!(rows[2].binary);
    }

    #[test]
    fn unified_diff_lines_are_numbered() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@ fn\n a\n-b\n+B\n+C\n c\n\\ No newline at end of file\n";
        let (hunks, truncated) = parse_unified(text);
        assert!(!truncated);
        let lines = hunks[0]["lines"].as_array().unwrap();
        assert_eq!(hunks[0]["header"], "@@ -1,3 +1,4 @@ fn");
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0], json!({"kind": "ctx", "old": 1, "new": 1, "text": "a"}));
        assert_eq!(lines[1], json!({"kind": "del", "old": 2, "new": null, "text": "b"}));
        assert_eq!(lines[3], json!({"kind": "add", "old": null, "new": 3, "text": "C"}));
        assert_eq!(lines[4], json!({"kind": "ctx", "old": 3, "new": 4, "text": "c"}));
    }
}

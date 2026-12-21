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
use crate::git;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};

/// More dirty files than this and no snapshot is made.
const MAX_SNAPSHOT_FILES: usize = 5000;
/// Commits listed between base and head.
const MAX_COMMITS: usize = 500;
/// Lines of one file's diff before it is cut.
const MAX_DIFF_LINES: usize = 5000;
/// Characters of one diff line.
const MAX_LINE_CHARS: usize = 2000;
/// Git's empty tree, the base of a worktree with no commit yet.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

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

/// A unique temporary index file.
fn temp_index() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!("argus-review-{}-{nanos}.index", std::process::id()))
}

/// The changed paths of `git status --porcelain=v1 -z --no-renames`, for
/// `git update-index -z --stdin`.
fn paths_to_update(status: &[u8]) -> Vec<u8> {
    let entries = status.split(|b| *b == 0).filter_map(|entry| entry.get(3..));
    // A repository inside this one is listed with a `/` at its end.
    let paths = entries.map(|path| path.strip_suffix(b"/").unwrap_or(path));
    paths.flat_map(|path| [path, &[0]].concat()).collect()
}

/// The tree of the worktree's files as they are now (tracked and untracked,
/// ignored files left out), written through a copy of its index. Not with
/// `git add`, which starts git inside submodules (see [`git::status`]).
fn snapshot_tree(wt: &Path) -> Result<String> {
    let changed = git::run(
        wt,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ],
    )?;
    let index = git::text(wt, &["rev-parse", "--path-format=absolute", "--git-path", "index"])
        .ok_or_else(|| anyhow!("cannot find the worktree's index"))?;
    let tmp = temp_index();
    let list = tmp.with_extension("paths");
    let result = (|| {
        if Path::new(&index).is_file() {
            std::fs::copy(&index, &tmp)?;
        }
        std::fs::write(&list, paths_to_update(&changed))?;
        let env = [("GIT_INDEX_FILE", tmp.as_os_str())];
        let args = ["update-index", "--add", "--remove", "--replace", "-z", "--stdin"];
        let update = git::output_from(wt, &args, &env, File::open(&list)?.into())?;
        if !update.ok {
            bail!(
                "git update-index failed: {}",
                String::from_utf8_lossy(&update.stderr).trim()
            );
        }
        let tree = git::output(wt, &["write-tree"], &env)?;
        if !tree.ok {
            bail!(
                "git write-tree failed: {}",
                String::from_utf8_lossy(&tree.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&tree.stdout).trim().to_string())
    })();
    let _ = std::fs::remove_file(&list);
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

/// Paths marked `linguist-generated` in `.gitattributes`.
fn generated_by_attribute(wt: &Path, paths: &[&str]) -> HashSet<String> {
    if paths.is_empty() {
        return HashSet::new();
    }
    let mut args = vec!["check-attr", "-z", "linguist-generated", "--"];
    args.extend(paths.iter().take(2000));
    let Ok(out) = git::run(wt, &args) else {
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

/// Review the worktree at `wt` against `default_ref` (`origin/main`).
pub(crate) fn prepare(wt: &Path, default_ref: Option<&str>) -> Result<Review> {
    let st = git::status(wt).ok_or_else(|| anyhow!("cannot read the worktree's status"))?;
    let dirty = st.changed.len();
    let head = st.oid.clone().unwrap_or_else(|| EMPTY_TREE.to_string());
    let merge_base = default_ref.and_then(|r| st.oid.as_ref().and_then(|_| git::text(wt, &["merge-base", "HEAD", r])));
    let (base, base_ref) = match merge_base {
        Some(b) if !b.is_empty() => (b, default_ref.map(String::from)),
        _ => (head.clone(), None),
    };
    let snapshot = if dirty > 0 && dirty <= MAX_SNAPSHOT_FILES {
        snapshot_tree(wt).ok()
    } else {
        None
    };
    let target = snapshot.clone().unwrap_or_else(|| head.clone());
    let diff_args = |format: &'static str| {
        vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "-z",
            format,
            base.as_str(),
            target.as_str(),
        ]
    };
    let mut files = if base == target {
        Vec::new()
    } else {
        let names = git::run(wt, &diff_args("--name-status"))?;
        let counts = git::run(wt, &diff_args("--numstat"))?;
        parse_files(&names, &counts)
    };
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let by_attribute = generated_by_attribute(wt, &paths);
    for f in &mut files {
        f.generated = generated_by_name(&f.path) || by_attribute.contains(&f.path);
    }
    let wt_text = wt.to_string_lossy().to_string();
    let commits = if st.oid.is_some() && base != head {
        let range = format!("{base}..HEAD");
        let n = format!("-n{MAX_COMMITS}");
        let out = git::run(
            wt,
            &[
                "log",
                "--no-color",
                "--no-show-signature",
                &n,
                "--format=%H%x1f%at%x1f%s%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1d)%x1e",
                &range,
                "--",
            ],
        )
        .unwrap_or_default();
        String::from_utf8_lossy(&out)
            .split('\u{1e}')
            .filter_map(|rec| {
                let f: Vec<&str> = rec.trim_start_matches('\n').split('\u{1f}').collect();
                if f.len() < 3 || f[0].is_empty() {
                    return None;
                }
                let trailers: Vec<&str> = f.get(3).map(|t| t.split('\u{1d}').collect()).unwrap_or_default();
                let agent = agents::agent_of(&trailers, st.branch.as_deref(), Some(&wt_text));
                Some(json!({ "sha": f[0], "subject": f[2], "at": f[1].parse::<i64>().unwrap_or(0), "agent": agent }))
            })
            .collect()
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
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "-U3",
        review.base.as_str(),
        review.target(),
        "--",
    ];
    if let Some(old) = file.old_path.as_deref() {
        args.push(old);
    }
    args.push(&file.path);
    let out = if file.binary || review.base == review.target() {
        Vec::new()
    } else {
        git::run(wt, &args)?
    };
    let (hunks, truncated) = parse_unified(&String::from_utf8_lossy(&out));
    Ok(json!({ "path": file.path, "truncated": truncated, "hunks": hunks }))
}

/// Hunks of a unified diff, cut after [`MAX_DIFF_LINES`] lines.
fn parse_unified(text: &str) -> (Vec<Value>, bool) {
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
        let tree = snapshot_tree(root).unwrap();
        let names = git::text(root, &["ls-tree", "-r", "--name-only", &tree]).unwrap();
        assert_eq!(names, "folder/in it\nnew ü.txt\nsame.txt");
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

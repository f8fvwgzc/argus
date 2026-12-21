//! Reading a repository: committed objects only, through `git`.
//!
//! Nothing of the repository runs: no hooks, no external diff, no text
//! conversion, no file system monitor, no filter (see `snapshot`). Only a fetch
//! uses the ssh command and the sign-in its settings name, as the user's own
//! does. A name that comes from outside (the
//! API, the model, GitHub) is checked and resolved to a commit id first; paths
//! are literal and always follow `--`. So no text can be read as an option,
//! and no path leaves the repository.

use crate::process::{run, stream, Cancel, Output};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const READ: Duration = Duration::from_secs(30);
const FETCH: Duration = Duration::from_secs(120);
/// A file larger than this is not read.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// What variables of the daemon's own environment could redirect git to.
const REMOVED: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
];

/// A repository, read from one of its checkouts.
#[derive(Debug, Clone)]
pub(crate) struct Repo {
    pub root: PathBuf,
    pub cancel: Cancel,
    /// More settings for every call, as `name=value`.
    pub settings: Vec<String>,
}

/// One commit of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Commit {
    pub sha: String,
    pub at: i64,
    pub author: String,
    pub subject: String,
    pub body: String,
}

/// Lines that one commit changed last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Blamed {
    pub first: usize,
    pub last: usize,
    pub sha: String,
    pub author: String,
    pub at: i64,
    pub subject: String,
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub path: String,
    pub old_path: Option<String>,
    /// git's letter: `A`, `M`, `D`, `R`, `C`, `T`.
    pub status: char,
    pub additions: i64,
    pub deletions: i64,
    pub binary: bool,
    pub generated: bool,
}

/// What a path is in one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    Text(String),
    Binary(u64),
    TooLarge(u64),
    /// A symbolic link, with its target. It is never followed.
    Link(String),
    Submodule(String),
    Folder,
}

/// One line of a diff, with its numbers in the old and the new file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DiffLine {
    Hunk(String),
    Added(usize, String),
    Removed(usize, String),
    Same(usize, usize, String),
}

/// `path` as git names it: relative to the repository's top, without `.` and
/// `..`. Refused when it could mean a place outside.
pub(crate) fn clean_path(path: &str) -> Result<String> {
    let path = path.trim().trim_start_matches("./");
    if path.is_empty() || path.len() > 1024 || path.chars().any(char::is_control) {
        bail!("that is not a path of the repository");
    }
    if path.starts_with(['/', '~']) || path.contains('\\') {
        bail!("give the path from the top of the repository, like `src/main.rs`");
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.contains(&"..") || parts.iter().any(|p| p.eq_ignore_ascii_case(".git")) {
        bail!("the path leaves the repository");
    }
    Ok(parts.join("/"))
}

/// True for a text git can take as the name of a branch or a commit: never an
/// option, a range or an expression.
pub(crate) fn is_ref_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 250
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
}

fn is_sha(text: &str) -> bool {
    (4..=64).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

impl Repo {
    pub(crate) fn new(root: &Path, cancel: Cancel) -> Repo {
        Repo {
            root: root.to_path_buf(),
            cancel,
            settings: Vec::new(),
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.args(["--no-optional-locks", "--literal-pathspecs", "--no-pager"]);
        for setting in [
            "core.fsmonitor=false",
            "core.hooksPath=/dev/null",
            "core.quotepath=false",
            "color.ui=false",
            "log.showSignature=false",
            // Else a diff starts git in a submodule, with that one's settings.
            "diff.submodule=short",
        ] {
            cmd.args(["-c", setting]);
        }
        for setting in &self.settings {
            cmd.args(["-c", setting]);
        }
        cmd.arg("-C").arg(&self.root);
        cmd.env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .env("LC_ALL", "C");
        for name in REMOVED {
            cmd.env_remove(name);
        }
        cmd
    }

    pub(crate) fn output(&self, args: &[&str], limit: Duration) -> Result<Output> {
        let mut cmd = self.command();
        cmd.args(args);
        self.run(cmd, args, None, limit)
    }

    fn run(&self, cmd: Command, args: &[&str], stdin: Option<Vec<u8>>, limit: Duration) -> Result<Output> {
        let what = format!("git {}", args.first().unwrap_or(&""));
        run(cmd, &what, stdin, limit, &self.cancel)
    }

    /// The output of a call that must succeed.
    pub(crate) fn text(&self, args: &[&str]) -> Result<String> {
        self.checked(args, self.output(args, READ)?)
    }

    /// The same of a call on the index file `index`, which reads `stdin`.
    pub(crate) fn text_on(&self, index: &Path, args: &[&str], stdin: Vec<u8>) -> Result<String> {
        let mut cmd = self.command();
        cmd.args(args).env("GIT_INDEX_FILE", index);
        self.checked(args, self.run(cmd, args, Some(stdin), FETCH)?)
    }

    fn checked(&self, args: &[&str], out: Output) -> Result<String> {
        if !out.ok {
            let why = crate::text::one_line(&out.stderr, 300);
            bail!("git {} failed: {why}", args.first().unwrap_or(&""));
        }
        Ok(out.text())
    }

    /// The commit a checked name stands for, if there is one.
    fn commit_of(&self, name: &str) -> Result<Option<String>> {
        let name = format!("{name}^{{commit}}");
        let out = self.output(&["rev-parse", "--verify", "--quiet", "--end-of-options", &name], READ)?;
        let sha = out.text().trim().to_string();
        Ok((out.ok && is_sha(&sha)).then_some(sha))
    }

    /// The commit `name` stands for: a commit id, a branch, or a branch of `origin`.
    pub(crate) fn resolve(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if !is_ref_name(name) {
            bail!(
                "`{}` is not the name of a branch or a commit",
                crate::text::one_line(name, 80)
            );
        }
        for full in [
            format!("refs/heads/{name}"),
            format!("refs/remotes/{name}"),
            format!("refs/remotes/origin/{name}"),
            name.to_string(),
        ] {
            if let Some(sha) = self.commit_of(&full)? {
                return Ok(sha);
            }
        }
        bail!("the repository has no branch or commit `{name}`")
    }

    /// True when the object database holds this commit.
    pub(crate) fn has_commit(&self, sha: &str) -> bool {
        is_sha(sha) && self.commit_of(sha).is_ok_and(|c| c.is_some())
    }

    pub(crate) fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>> {
        let out = self.output(&["merge-base", a, b], READ)?;
        let sha = out.text().trim().to_string();
        Ok((out.ok && is_sha(&sha)).then_some(sha))
    }

    /// True when `old` is `new` or one of its ancestors.
    pub(crate) fn contains(&self, new: &str, old: &str) -> bool {
        is_sha(new)
            && is_sha(old)
            && self
                .output(&["merge-base", "--is-ancestor", old, new], READ)
                .is_ok_and(|out| out.ok)
    }

    /// The first parent of a commit; `None` for a root commit. Read from the
    /// commit itself: at the edge of a shallow clone git hides the parent, and
    /// the commit must not be taken for a root.
    pub(crate) fn first_parent(&self, sha: &str) -> Result<Option<String>> {
        if !is_sha(sha) {
            bail!("that is not a commit");
        }
        let commit = self.text(&["cat-file", "commit", sha])?;
        let header = commit.lines().take_while(|l| !l.is_empty());
        let Some(parent) = header.filter_map(|l| l.strip_prefix("parent ")).next() else {
            return Ok(None);
        };
        if !self.has_commit(parent) {
            bail!("the parent of that commit is not in this repository (is it a shallow clone?)");
        }
        Ok(Some(parent.to_string()))
    }

    /// The id of the version without any file.
    pub(crate) fn empty_tree(&self) -> Result<String> {
        let id = self.text(&["hash-object", "-t", "tree", "/dev/null"])?;
        Ok(id.trim().to_string())
    }

    /// Fetch what `origin` (else the only remote) has under `what` into
    /// FETCH_HEAD: objects only, no branch or tag is created or moved.
    pub(crate) fn fetch(&self, what: &str) -> Result<()> {
        if !is_ref_name(what) {
            bail!("that cannot be fetched");
        }
        let remotes = lines_of(&self.text(&["remote"])?);
        let remote = match remotes.iter().find(|r| *r == "origin").or(remotes.first()) {
            Some(remote) if is_ref_name(remote) => remote,
            _ => bail!("the repository has no remote to fetch from"),
        };
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--refmap=",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
            remote,
            "--",
            what,
        ];
        // `--` comes after the remote: git reads the rest as names to fetch.
        self.checked(&args, self.output(&args, FETCH)?).map(|_| ())
    }

    /// The checked-out commit and the branch it is on.
    pub(crate) fn head(&self) -> Result<(String, Option<String>)> {
        let sha = self
            .commit_of("HEAD")?
            .ok_or_else(|| anyhow!("the folder has no commit yet"))?;
        let branch = self.output(&["symbolic-ref", "--quiet", "--short", "HEAD"], READ)?;
        Ok((sha, branch.ok.then(|| branch.text().trim().to_string())))
    }

    /// Local branches and those only a remote has, the last used first.
    pub(crate) fn branches(&self) -> Result<Vec<String>> {
        let refs = self.text(&[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ])?;
        let names: Vec<&str> = refs
            .lines()
            .filter_map(|l| l.split_once('\0'))
            .filter(|(_, symref)| symref.is_empty())
            .map(|(name, _)| name)
            .collect();
        let local: HashSet<&str> = names.iter().filter_map(|n| n.strip_prefix("refs/heads/")).collect();
        Ok(names
            .iter()
            .filter_map(|n| match n.strip_prefix("refs/heads/") {
                Some(name) => Some(name),
                None => n.strip_prefix("refs/remotes/").filter(|short| {
                    let name = short.split_once('/').map_or("", |(_, name)| name);
                    !local.contains(name)
                }),
            })
            .map(str::to_string)
            .collect())
    }

    /// Up to `limit` commits of `range`, newest first, optionally those that
    /// touched `path`.
    pub(crate) fn log(&self, range: &str, path: Option<&str>, limit: usize) -> Result<Vec<Commit>> {
        let count = format!("-n{limit}");
        let mut args = vec![
            "log",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-show-signature",
            &count,
            "--format=%H%x1f%at%x1f%an%x1f%s%x1f%b%x1e",
        ];
        if path.is_some() {
            args.push("--follow");
        }
        args.extend(["--end-of-options", range, "--"]);
        args.extend(path);
        let out = self.text(&args)?;
        Ok(out
            .split('\u{1e}')
            .filter_map(|record| {
                let f: Vec<&str> = record.trim_start_matches('\n').split('\u{1f}').collect();
                let [sha, at, author, subject, body] = f.as_slice() else {
                    return None;
                };
                Some(Commit {
                    sha: sha.to_string(),
                    at: at.parse().unwrap_or(0),
                    author: author.to_string(),
                    subject: subject.to_string(),
                    body: body.trim().to_string(),
                })
            })
            .collect())
    }

    /// Who last changed the lines `from..=to` of `path` in `commit`.
    pub(crate) fn blame(&self, commit: &str, path: &str, from: usize, to: usize) -> Result<Vec<Blamed>> {
        let range = format!("{from},{to}");
        let out = self.text(&[
            "blame",
            "--no-textconv",
            "--line-porcelain",
            "-L",
            &range,
            commit,
            "--",
            path,
        ])?;
        let mut rows: Vec<Blamed> = Vec::new();
        let mut now = Blamed::default();
        for text in out.lines() {
            if text.starts_with('\t') {
                match rows.last_mut() {
                    Some(last) if last.sha == now.sha && last.last + 1 == now.last => last.last = now.last,
                    _ => rows.push(now.clone()),
                }
            } else if let Some(name) = text.strip_prefix("author ") {
                now.author = name.to_string();
            } else if let Some(time) = text.strip_prefix("author-time ") {
                now.at = time.parse().unwrap_or(0);
            } else if let Some(summary) = text.strip_prefix("summary ") {
                now.subject = summary.to_string();
            } else {
                // `<commit> <line then> <line now> [<count>]` starts each line.
                let mut words = text.split(' ');
                let first = words.next().unwrap_or("");
                if first.len() >= 40 && is_sha(first) {
                    now.sha = first.to_string();
                    now.first = words.nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
                    now.last = now.first;
                }
            }
        }
        Ok(rows)
    }

    /// The files that differ between two versions. Generated files are told by
    /// name and by the `.gitattributes` of the *base*: a change that could
    /// mark its own files as generated could hide them from the review, as one
    /// that has git ignore a submodule (`.gitmodules`) could.
    pub(crate) fn changes(&self, base: &str, head: &str) -> Result<Vec<Change>> {
        let diff = |format: &str| {
            self.text(&[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "-M",
                "-z",
                format,
                "--end-of-options",
                base,
                head,
                "--",
            ])
        };
        let mut changes = parse_changes(&diff("--name-status")?, &diff("--numstat")?);
        let source = format!("--source={base}");
        let mut args = vec!["check-attr", &source, "-z", "linguist-generated", "--"];
        let paths: Vec<String> = changes.iter().take(2000).map(|c| c.path.clone()).collect();
        args.extend(paths.iter().map(String::as_str));
        // An older git has no `--source`; then the names decide alone.
        let marked: HashSet<String> = match self.text(&args) {
            Ok(text) if !paths.is_empty() => {
                let fields: Vec<&str> = text.split('\0').collect();
                fields
                    .chunks(3)
                    .filter(|c| c.len() == 3 && matches!(c[2], "set" | "true"))
                    .map(|c| c[0].to_string())
                    .collect()
            }
            _ => HashSet::new(),
        };
        for change in &mut changes {
            change.generated = generated_name(&change.path) || marked.contains(&change.path);
        }
        Ok(changes)
    }

    /// The diff of one file, its lines numbered.
    pub(crate) fn diff(&self, base: &str, head: &str, change: &Change, context: usize) -> Result<Vec<DiffLine>> {
        let context = format!("-U{context}");
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-M",
            &context,
            "--end-of-options",
            base,
            head,
            "--",
        ];
        args.extend(change.old_path.as_deref());
        args.push(&change.path);
        Ok(parse_diff(&self.text(&args)?))
    }

    /// What `path` is in the version `tree`; `None` when it is not there.
    pub(crate) fn entry(&self, tree: &str, path: &str) -> Result<Option<Entry>> {
        let listed = self.text(&["ls-tree", "-z", "--full-tree", tree, "--", path])?;
        let Some((meta, _)) = listed.split('\0').next().and_then(|l| l.split_once('\t')) else {
            return Ok(None);
        };
        let fields: Vec<&str> = meta.split(' ').collect();
        let [mode, kind, oid] = fields.as_slice() else {
            return Ok(None);
        };
        match *kind {
            "tree" => return Ok(Some(Entry::Folder)),
            "commit" => return Ok(Some(Entry::Submodule(oid.to_string()))),
            _ => {}
        }
        let size: u64 = self.text(&["cat-file", "-s", oid])?.trim().parse().unwrap_or(0);
        if size > MAX_FILE_BYTES {
            return Ok(Some(Entry::TooLarge(size)));
        }
        let out = self.output(&["cat-file", "blob", oid], READ)?;
        if !out.ok {
            bail!("git cat-file failed: {}", crate::text::one_line(&out.stderr, 300));
        }
        if *mode == "120000" {
            return Ok(Some(Entry::Link(out.text())));
        }
        // git's own rule for a binary file: a NUL in its first 8000 bytes.
        if out.stdout.iter().take(8000).any(|b| *b == 0) {
            return Ok(Some(Entry::Binary(size)));
        }
        Ok(Some(Entry::Text(out.text())))
    }

    /// The text of a file in a version, for a check of what it holds.
    pub(crate) fn file_text(&self, tree: &str, path: &str) -> Result<Option<String>> {
        Ok(match self.entry(tree, path)? {
            Some(Entry::Text(text)) => Some(text),
            _ => None,
        })
    }

    /// Every path of a version.
    pub(crate) fn paths(&self, tree: &str) -> Result<Vec<String>> {
        let out = self.text(&["ls-tree", "-r", "--name-only", "-z", "--full-tree", tree])?;
        Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
    }

    /// Lines of a version that match, as `path:line|text`.
    pub(crate) fn grep(
        &self,
        tree: &str,
        pattern: &str,
        regex: bool,
        any_case: bool,
        path: Option<&str>,
    ) -> Result<Vec<String>> {
        let mut args = vec![
            "grep",
            "--no-color",
            "--no-textconv",
            "-z",
            "-n",
            "-I",
            if regex { "-E" } else { "-F" },
        ];
        if any_case {
            args.push("-i");
        }
        args.extend(["-e", pattern, tree, "--"]);
        args.extend(path);
        let out = self.output(&args, READ)?;
        // Exit code 1 says that nothing matched.
        if !out.ok && out.code != Some(1) {
            bail!("{}", crate::text::one_line(&out.stderr, 300));
        }
        Ok(out
            .text()
            .lines()
            .filter_map(|l| {
                let mut fields = l.splitn(3, '\0');
                let path = fields.next()?.strip_prefix(tree)?.strip_prefix(':')?;
                Some(format!("{path}:{}|{}", fields.next()?, fields.next()?))
            })
            .collect())
    }

    /// What is left until `until`, for a look that must not take long.
    fn left(until: Instant) -> Result<Duration> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("there is no time left");
        }
        Ok(left)
    }

    /// The output of a call that must succeed before `until`, and all of it:
    /// who asks whether something is *not* there cannot use a part.
    fn whole(&self, args: &[&str], until: Instant) -> Result<String> {
        let out = self.output(args, Repo::left(until)?)?;
        if out.cut {
            bail!("git {} gave more than can be read", args.first().unwrap_or(&""));
        }
        self.checked(args, out)
    }

    /// Every path of a version; an error when there are too many to read.
    pub(crate) fn every_path(&self, tree: &str, until: Instant) -> Result<Vec<String>> {
        let out = self.whole(&["ls-tree", "-r", "--name-only", "-z", "--full-tree", tree], until)?;
        Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
    }

    /// The diff of two versions as one text.
    pub(crate) fn whole_diff(&self, base: &str, head: &str, until: Instant) -> Result<String> {
        let args = [
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-M",
            "--end-of-options",
            base,
            head,
            "--",
        ];
        self.whole(&args, until)
    }

    /// Hand over every line of every file of a version, in pieces that end
    /// anywhere, until `each` returns false. One pass of `git grep`, which
    /// reads on several threads. The words are looked for by the caller: with
    /// many patterns git reads the rest of a file again for each of them after
    /// each match, and 40 names took 6 to 16 s in a tree that is handed over
    /// in less than 1 s. Binary files are read too (`-a`), because git calls a
    /// text file binary when its attributes say `-diff`.
    pub(crate) fn every_line(&self, tree: &str, until: Instant, each: &mut dyn FnMut(&[u8]) -> bool) -> Result<()> {
        let limit = Repo::left(until)?;
        let mut cmd = self.command();
        cmd.args([
            "grep",
            "--no-color",
            "--no-textconv",
            "--no-recurse-submodules",
            "-a",
            "-h",
            "-e",
            "",
            tree,
            "--",
        ]);
        stream(cmd, "git grep", limit, &self.cancel, each)
    }

    /// How many lines these files have in a version. A path that is no file
    /// there, or an empty file, is left out.
    pub(crate) fn line_counts(&self, tree: &str, paths: &[&str], until: Instant) -> Result<HashMap<String, usize>> {
        if paths.is_empty() {
            return Ok(HashMap::new());
        }
        let mut args = vec![
            "grep",
            "--no-color",
            "--no-textconv",
            "--no-recurse-submodules",
            "-a",
            "-z",
            "-c",
            "-e",
            "",
            tree,
            "--",
        ];
        args.extend(paths);
        let out = self.output(&args, Repo::left(until)?)?;
        // Exit code 1 says that none of them has a line.
        if !out.ok && out.code != Some(1) {
            bail!("{}", crate::text::one_line(&out.stderr, 300));
        }
        Ok(out
            .text()
            .lines()
            .filter_map(|l| {
                let (path, count) = l.split_once('\0')?;
                let path = path.strip_prefix(tree)?.strip_prefix(':')?;
                Some((path.to_string(), count.parse().ok()?))
            })
            .collect())
    }
}

/// Lockfiles and other files tools write (the list of the Review screen).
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
const GENERATED_FOLDERS: [&str; 9] = [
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

/// True for a file that tools write, by its name or its folder.
pub(crate) fn generated_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    GENERATED_NAMES.contains(&name)
        || GENERATED_SUFFIXES.iter().any(|s| name.ends_with(s))
        || path.split('/').rev().skip(1).any(|f| GENERATED_FOLDERS.contains(&f))
}

/// Parse `diff --name-status -z` and `diff --numstat -z`.
fn parse_changes(name_status: &str, numstat: &str) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    let mut fields = name_status.split('\0').filter(|f| !f.is_empty());
    while let Some(code) = fields.next() {
        let status = code.chars().next().unwrap_or('M');
        let old_path = if matches!(status, 'R' | 'C') {
            fields.next().map(str::to_string)
        } else {
            None
        };
        let Some(path) = fields.next() else { break };
        changes.push(Change {
            path: path.to_string(),
            old_path,
            status,
            additions: 0,
            deletions: 0,
            binary: false,
            generated: false,
        });
    }
    let mut counts: HashMap<&str, (&str, &str)> = HashMap::new();
    let mut fields = numstat.split('\0');
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        // A rename: its two paths follow as fields of their own.
        let path = if path.is_empty() {
            fields.next();
            fields.next().unwrap_or("")
        } else {
            path
        };
        counts.insert(path, (added, removed));
    }
    for change in &mut changes {
        if let Some((added, removed)) = counts.get(change.path.as_str()) {
            change.binary = *added == "-" && *removed == "-";
            change.additions = added.parse().unwrap_or(0);
            change.deletions = removed.parse().unwrap_or(0);
        }
    }
    changes
}

/// The hunks of a unified diff, each line with its number.
fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    // Lines of the current hunk still to come, by its header: a removed line
    // `-- x` reads like a file header, so only the counts tell them apart.
    let (mut old_left, mut new_left) = (0usize, 0usize);
    let (mut old, mut new) = (0usize, 0usize);
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if old_left == 0 && new_left == 0 {
            if let Some((from, to)) = hunk_header(line) {
                (old, old_left) = from;
                (new, new_left) = to;
                lines.push(DiffLine::Hunk(line.to_string()));
            }
            continue;
        }
        let rest = line.get(1..).unwrap_or("").to_string();
        match line.as_bytes().first() {
            Some(b'+') => {
                lines.push(DiffLine::Added(new, rest));
                new += 1;
                new_left = new_left.saturating_sub(1);
            }
            Some(b'-') => {
                lines.push(DiffLine::Removed(old, rest));
                old += 1;
                old_left = old_left.saturating_sub(1);
            }
            Some(b'\\') => {}
            _ => {
                lines.push(DiffLine::Same(old, new, rest));
                old += 1;
                new += 1;
                old_left = old_left.saturating_sub(1);
                new_left = new_left.saturating_sub(1);
            }
        }
    }
    lines
}

/// `@@ -a,b +c,d @@ …` as ((a, b), (c, d)); a missing count is 1.
fn hunk_header(line: &str) -> Option<((usize, usize), (usize, usize))> {
    let mut words = line.strip_prefix("@@ ")?.split(' ');
    let side = |word: Option<&str>, sign: char| {
        let word = word?.strip_prefix(sign)?;
        let (start, count) = word.split_once(',').unwrap_or((word, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((side(words.next(), '-')?, side(words.next(), '+')?))
}

#[cfg(test)]
mod tests;

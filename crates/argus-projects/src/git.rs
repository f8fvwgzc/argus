//! `git` as a child process: argument arrays only, `GIT_OPTIONAL_LOCKS=0` and
//! `--no-optional-locks` so a look never takes the `index.lock` an agent needs,
//! a 5 s timeout, and parsers for the `-z` porcelain formats.
//!
//! The settings of a repository can name programs that git starts, and whoever
//! works in it can write them. A look starts none of them: what would is turned
//! off for every call here, and filters where files are read ([`filters`]).
//!
//! Ported from github.com/mikelgarciaurbina/adar src/main/git/read/worktrees.ts and
//! src/main/git/read/activity.ts, MIT, (c) 2026 Mikel Garcia (see THIRD_PARTY_NOTICES.md):
//! the worktree-list parsing (blocks of `worktree`, `HEAD`, `branch`, `bare`,
//! `locked`, `prunable`; the first entry is the main worktree), the status
//! read per worktree, and running every look with `GIT_OPTIONAL_LOCKS=0`.

use crate::checkout::last_lines;
use anyhow::{bail, Context, Result};
use argus_core::process::{own_group, signal_group, Collected, Signal};
use argus_core::programs::{clean_env, find_program};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Longest a git call may take before it is ended.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(5);
/// What a git that is ended has to take its lock away.
const TIDY: Duration = Duration::from_secs(2);

/// What a finished git call gave.
pub(crate) struct Output {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Run `git -C dir args…` with extra environment `env`. Fails when git cannot
/// start or runs past [`TIMEOUT`]; a non-zero exit is reported in `ok`.
pub(crate) fn output(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Output> {
    output_from(dir, args, env, Stdio::null(), TIMEOUT)
}

/// Folders of copies. A test fails when git is started in one of them without being told where the
/// repository is: it would ask a file that whoever works there can write.
#[cfg(test)]
pub(crate) mod copies {
    use std::cell::{Cell, RefCell};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    thread_local! {
        static COPIES: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        static STARTED: Cell<usize> = const { Cell::new(0) };
    }

    /// How many gits this thread has started.
    pub(crate) fn started() -> usize {
        STARTED.get()
    }

    pub(crate) fn watch(folder: &Path) {
        COPIES.with_borrow_mut(|copies| copies.push(folder.to_path_buf()));
    }

    /// For what is not made for a copy.
    pub(crate) fn forget() {
        COPIES.with_borrow_mut(Vec::clear);
    }

    pub(super) fn look(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) {
        STARTED.set(STARTED.get() + 1);
        let told = |name: &str| env.iter().any(|(known, _)| *known == name);
        let is_copy = COPIES.with_borrow(|copies| copies.iter().any(|copy| dir.starts_with(copy)));
        assert!(
            !is_copy || told("GIT_DIR") && told("GIT_WORK_TREE"),
            "git {args:?} asks the file .git of a copy where its repository is"
        );
    }
}

/// `git -C dir args…` as every call here starts it: no hooks, no prompts, no program
/// that watches files, and nothing of the session this process was started from. In a
/// process group of its own; the caller says where its input and output go.
pub(crate) fn command(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Command {
    #[cfg(test)]
    copies::look(dir, args, env);
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            // Else a diff starts git in a submodule, see `status`.
            "-c",
            "diff.submodule=short",
            // A program for the commits of a repository that this one takes objects from.
            "-c",
            "core.alternateRefsCommand=true",
            // Another place that a fetch would load commits from first.
            "-c",
            "fetch.bundleURI=",
            "-c",
            "core.quotepath=false",
            "-c",
            "color.ui=false",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Else a partial clone gets what it lacks, with a program the settings name.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    clean_env(&mut cmd);
    for (k, v) in env {
        cmd.env(k, v);
    }
    own_group(&mut cmd);
    cmd
}

/// The folder of objects `path` as one of `GIT_ALTERNATE_OBJECT_DIRECTORIES`: in quotes, as a colon
/// would end the path.
pub(crate) fn in_a_list(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The same of a call that reads `stdin` and may take until `limit`.
pub(crate) fn output_from(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &OsStr)],
    stdin: Stdio,
    limit: Duration,
) -> Result<Output> {
    let mut cmd = command(dir, args, env);
    cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = argus_core::process::spawn(&mut cmd).context("cannot run git")?;
    let stdout = Collected::of(child.stdout.take(), usize::MAX);
    let stderr = Collected::of(child.stderr.take(), usize::MAX);
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            end(&mut child);
            bail!("git {} took longer than {} s", subcommand(args), limit.as_secs());
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    Ok(Output {
        ok: status.success(),
        stdout: stdout.bytes(),
        stderr: stderr.bytes(),
    })
}

/// The PATH for a git that reads files: this process's, and behind it the folder
/// of git-lfs. Git starts that for the files it keeps, and has no status of the
/// worktree without it; a daemon started by launchd has only the system folders.
pub(crate) fn path_with_lfs() -> OsString {
    let own = std::env::var_os("PATH").unwrap_or_default();
    let lfs = find_program("git-lfs").and_then(|lfs| Some(lfs.parent()?.to_path_buf()));
    std::env::join_paths(std::env::split_paths(&own).chain(lfs)).unwrap_or(own)
}

/// End a git that takes too long, and what it started. It is asked first: a git
/// that is killed leaves its lock in the repository, and none works there again.
pub(crate) fn end(child: &mut Child) {
    let group = i32::try_from(child.id()).unwrap_or(0);
    signal_group(group, Signal::Term);
    let deadline = Instant::now() + TIDY;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            signal_group(group, Signal::Kill);
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What `args` have git do: they may begin with settings (`-c name=value`).
fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match *word {
            "-c" => _ = words.next(),
            word => return word,
        }
    }
    ""
}

impl Output {
    /// Standard output, or an error with git's last words when it failed.
    pub(crate) fn good(self, args: &[&str]) -> Result<Vec<u8>> {
        if !self.ok {
            let why = last_lines(&String::from_utf8_lossy(&self.stderr), 12, 1_600);
            bail!("git {} failed: {why}", subcommand(args));
        }
        Ok(self.stdout)
    }
}

/// Standard output of a git call that must succeed.
pub(crate) fn run(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    output(dir, args, &[])?.good(args)
}

/// Standard output as text, trailing line break removed; `None` when git failed.
pub(crate) fn text(dir: &Path, args: &[&str]) -> Option<String> {
    let out = run(dir, args).ok()?;
    let s = String::from_utf8_lossy(&out).trim_end_matches(['\n', '\r']).to_string();
    Some(s)
}

/// Where a folder's repository is: its common git dir and its top level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoOf {
    pub common_dir: PathBuf,
    pub toplevel: PathBuf,
}

/// The folder that all checkouts of the repository of `dir` share.
pub(crate) fn common_dir(dir: &Path) -> Option<PathBuf> {
    let said = text(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let common = PathBuf::from(said.trim_end_matches(['\n', '\r']));
    (common.is_absolute()).then(|| common.canonicalize().unwrap_or(common))
}

/// The repository `dir` is in, or `None` for a folder outside any work tree.
pub(crate) fn repo_of(dir: &Path) -> Option<RepoOf> {
    let out = text(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-toplevel",
        ],
    )?;
    let mut lines = out.lines();
    let common = lines.next()?.trim();
    let top = lines.next()?.trim();
    if common.is_empty() || top.is_empty() {
        return None;
    }
    let common = PathBuf::from(common);
    Some(RepoOf {
        common_dir: common.canonicalize().unwrap_or(common),
        toplevel: PathBuf::from(top),
    })
}

/// One entry of `git worktree list --porcelain -z`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WorktreeEntry {
    pub path: String,
    pub head: String,
    /// Short branch name; `None` when detached (or bare).
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Parse `git worktree list --porcelain -z`: attributes end with NUL, an
/// empty attribute ends an entry. The first entry is the main worktree.
pub(crate) fn parse_worktrees(bytes: &[u8]) -> Vec<WorktreeEntry> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    let mut cur: Option<WorktreeEntry> = None;
    for field in text.split('\0') {
        if field.is_empty() {
            if let Some(e) = cur.take() {
                out.push(e);
            }
            continue;
        }
        let (key, value) = field.split_once(' ').unwrap_or((field, ""));
        if key == "worktree" {
            if let Some(e) = cur.take() {
                out.push(e);
            }
            cur = Some(WorktreeEntry {
                path: value.to_string(),
                ..WorktreeEntry::default()
            });
            continue;
        }
        let Some(e) = cur.as_mut() else { continue };
        match key {
            "HEAD" => e.head = value.to_string(),
            "branch" => e.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
            "detached" => e.detached = true,
            "bare" => e.bare = true,
            "locked" => e.locked = true,
            "prunable" => e.prunable = true,
            _ => {}
        }
    }
    if let Some(e) = cur.take() {
        out.push(e);
    }
    out
}

/// What `git status --porcelain=v2 -z --branch` says about a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Status {
    /// `None` before the first commit.
    pub oid: Option<String>,
    /// `None` when detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: i64,
    pub behind: i64,
    /// Changed, staged, unmerged and untracked paths, in git's order.
    pub changed: Vec<String>,
    /// The same as `git status --porcelain=v1 -z` writes them: two letters, a space and the path.
    pub entries: Vec<Vec<u8>>,
    /// How many of them wait for somebody to settle a conflict.
    pub unmerged: usize,
}

/// Parse `git status --porcelain=v2 -z --branch --untracked-files=normal`.
pub(crate) fn parse_status(bytes: &[u8]) -> Status {
    let mut st = Status::default();
    // Git lists a file that was only taken out of the index a second time, as a new one.
    let mut taken_out = BTreeSet::new();
    let mut fields = bytes.split(|b| *b == 0);
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if let Some(header) = field.strip_prefix(b"# ") {
            let header = String::from_utf8_lossy(header);
            let (key, value) = header.split_once(' ').unwrap_or((&header, ""));
            match key {
                "branch.oid" if value != "(initial)" => st.oid = Some(value.to_string()),
                "branch.head" if value != "(detached)" => st.branch = Some(value.to_string()),
                "branch.upstream" => st.upstream = Some(value.to_string()),
                "branch.ab" => {
                    for part in value.split_whitespace() {
                        if let Some(n) = part.strip_prefix('+') {
                            st.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            st.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        // Fields before the path: `1` has 8, `2` has 9 (then the original
        // path follows as its own NUL field), `u` has 10, `?` and `!` none.
        let behind = |n: usize| field.splitn(n + 1, |b| *b == b' ').nth(n);
        let path = match field[0] {
            b'1' => {
                let path = behind(8);
                taken_out.extend(path.filter(|_| field.starts_with(b"1 D")));
                path
            }
            b'2' => {
                let _orig = fields.next();
                behind(9)
            }
            b'u' => {
                st.unmerged += 1;
                behind(10)
            }
            b'?' => field.get(2..).filter(|path| !taken_out.contains(path)),
            _ => None,
        };
        if let Some(path) = path {
            st.changed.push(String::from_utf8_lossy(path).into_owned());
            let letters = match field {
                [b'?', ..] => *b"??",
                [_, _, x, y, ..] => [*x, *y].map(|letter| if letter == b'.' { b' ' } else { letter }),
                _ => *b"  ",
            };
            st.entries.push([&letters[..], b" ", path].concat());
        }
    }
    st
}

/// The status of the worktree at `dir`. What is changed inside a submodule is
/// not looked at: git would start there with settings an agent can have written,
/// and they can name a program, which no sandbox holds here.
pub(crate) fn status(dir: &Path) -> Option<Status> {
    status_with(dir, &["--untracked-files=normal"], TIMEOUT).ok()
}

/// The same with more options and a limit, or an error in git's words.
pub(crate) fn status_with(dir: &Path, options: &[&str], limit: Duration) -> Result<Status> {
    let filters = filters(dir)?;
    let mut args = filters.settings();
    args.extend([
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--ignore-submodules=dirty",
    ]);
    args.extend(options);
    let path = path_with_lfs();
    let out = output_from(dir, &args, &[("PATH", &path)], Stdio::null(), limit)?;
    Ok(parse_status(&out.good(&args)?))
}

/// Whether the file system makes no difference between `a` and `A`, as git found
/// when it made the repository at `dir`, or the one that `env` names.
pub(crate) fn ignores_case(dir: &Path, env: &[(&str, &OsStr)]) -> bool {
    let said = output(dir, &["config", "--type=bool", "core.ignorecase"], env);
    said.is_ok_and(|said| said.ok && said.stdout.trim_ascii() == b"true")
}

/// The filters that a repository's own settings name. A filter is a program that
/// git runs over a file to see whether it has changed, and over one that it writes
/// into a checkout: whoever could write the settings chose it. By default there are
/// none, and every filter runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filters {
    /// `-c` settings with which git starts none of them. What the user set up for
    /// the account (git-lfs) runs as always, also where the repository names
    /// something else for it.
    off: Vec<String>,
    /// Those the account does not have, of the ones that files are read through.
    pub foreign: Vec<String>,
}

impl Filters {
    /// The settings, to go before a git command.
    pub(crate) fn settings(&self) -> Vec<&str> {
        self.off.iter().map(String::as_str).collect()
    }
}

/// The [`Filters`] of the repository at `dir`.
pub(crate) fn filters(dir: &Path) -> Result<Filters> {
    filters_with(dir, &[])
}

/// The same with variables that say which repository it is.
pub(crate) fn filters_with(dir: &Path, env: &[(&str, &OsStr)]) -> Result<Filters> {
    filters_but(dir, env, false)
}

/// The same with those of the account too when `all` is set, for a folder in which somebody else
/// chooses which file goes through which filter.
pub(crate) fn filters_but(dir: &Path, env: &[(&str, &OsStr)], all: bool) -> Result<Filters> {
    let args = [
        "config",
        "--show-scope",
        "-z",
        "--get-regexp",
        r"^filter\..*\.(clean|smudge|process|required)$",
    ];
    let out = output(dir, &args, env)?;
    // Git says nothing when there are none.
    if !out.ok && out.stderr.is_empty() {
        return Ok(Filters::default());
    }
    let text = String::from_utf8_lossy(&out.good(&args)?).into_owned();
    let mut fields = text.split('\0');
    // Each with what the repository names of it.
    let mut of_repository: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut of_user = BTreeMap::new();
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        let (name, value) = setting.split_once('\n').unwrap_or((setting, "true"));
        if !all && !matches!(scope, "local" | "worktree") {
            of_user.insert(name, value);
        } else if let Some((filter, key)) = name.rsplit_once('.') {
            of_repository.entry(filter).or_default().insert(key);
        }
    }
    let mut filters = Filters::default();
    for (filter, named) in of_repository {
        // `-c` ends a name at the first `=`.
        if filter.contains('=') {
            bail!("the settings of git name a filter with `=` in its name, which Argus cannot turn off");
        }
        let of_user = |key: &str| of_user.get(format!("{filter}.{key}").as_str()).copied();
        // Only what is named: git takes an empty `process` for one, and asks neither of the
        // other two then, which the account may have.
        for key in &named {
            let off = if *key == "required" { "false" } else { "" };
            let value = of_user(key).unwrap_or(off);
            filters
                .off
                .extend(["-c".to_string(), format!("{filter}.{key}={value}")]);
        }
        // Files are read through `clean` or `process`. The account's `clean` cannot be had where
        // the repository names a `process` and the account has none.
        let reads = named.iter().any(|key| *key != "smudge");
        let has = match named.contains("process") {
            true => of_user("process"),
            false => of_user("clean").or(of_user("process")),
        };
        if reads && has.is_none() {
            let name = filter.strip_prefix("filter.").unwrap_or(filter);
            filters.foreign.push(name.to_string());
        }
    }
    Ok(filters)
}

/// One ref of `for-each-ref`, read with [`REF_FORMAT`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RefEntry {
    /// Full name: `refs/heads/main`, `refs/remotes/origin/main`.
    pub refname: String,
    pub tip: String,
    pub upstream: Option<String>,
    pub committed_at: i64,
    /// The target of a symbolic ref (`refs/remotes/origin/HEAD`).
    pub symref: Option<String>,
    /// `Co-authored-by` values of the tip commit.
    pub coauthors: Vec<String>,
}

/// Fields separated by NUL, values of the trailer by GS (0x1d).
pub(crate) const REF_FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(upstream:short)%00%(committerdate:unix)%00%(symref)%00%(trailers:key=Co-authored-by,valueonly,separator=%1d)";

/// Parse `for-each-ref` output written with [`REF_FORMAT`].
pub(crate) fn parse_refs(bytes: &[u8]) -> Vec<RefEntry> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\0').collect();
            if f.len() < 5 || f[0].is_empty() {
                return None;
            }
            let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
            Some(RefEntry {
                refname: f[0].to_string(),
                tip: f[1].to_string(),
                upstream: opt(f[2]),
                committed_at: f[3].parse().unwrap_or(0),
                symref: opt(f[4]),
                coauthors: f
                    .get(5)
                    .map(|t| {
                        t.split('\u{1d}')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// The local and remote branches of the repository at `dir`.
pub(crate) fn refs(dir: &Path) -> Vec<RefEntry> {
    run(dir, &["for-each-ref", REF_FORMAT, "refs/heads", "refs/remotes"])
        .map(|b| parse_refs(&b))
        .unwrap_or_default()
}

/// The default branch, as Codex finds it (codex-rs worktree/src/git.rs):
/// a `refs/remotes/*/HEAD` symref (origin first), else `origin/main`,
/// `origin/master`, `main`, `master`. Returns (branch name, ref to compare
/// with), e.g. (`main`, `origin/main`).
pub(crate) fn default_branch(refs: &[RefEntry]) -> Option<(String, String)> {
    let mut heads: Vec<&RefEntry> = refs
        .iter()
        .filter(|r| r.refname.starts_with("refs/remotes/") && r.refname.ends_with("/HEAD") && r.symref.is_some())
        .collect();
    heads.sort_by_key(|r| r.refname != "refs/remotes/origin/HEAD");
    if let Some(target) = heads.first().and_then(|r| r.symref.as_deref()) {
        if let Some(short) = target.strip_prefix("refs/remotes/") {
            let branch = short.split_once('/').map_or(short, |(_, b)| b);
            return Some((branch.to_string(), short.to_string()));
        }
    }
    let has = |name: &str| refs.iter().any(|r| r.refname == name);
    for (full, branch, short) in [
        ("refs/remotes/origin/main", "main", "origin/main"),
        ("refs/remotes/origin/master", "master", "origin/master"),
        ("refs/heads/main", "main", "main"),
        ("refs/heads/master", "master", "master"),
    ] {
        if has(full) {
            return Some((branch.to_string(), short.to_string()));
        }
    }
    None
}

/// A remote URL without user name or password (`https://user:token@host/x`
/// becomes `https://host/x`).
pub(crate) fn strip_userinfo(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        if path.is_empty() && !rest.contains('/') {
            return format!("{scheme}://{host}");
        }
        return format!("{scheme}://{host}/{path}");
    }
    url.to_string()
}

/// A remote URL in a form two spellings of the same repository share:
/// `git@github.com:o/r.git`, `https://github.com/o/r` and `ssh://git@github.com/o/r.git`
/// all become `github.com/o/r`.
pub fn normalize_remote(url: &str) -> String {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        // scp-like: `user@host:path`
        None => match url.split_once(':') {
            Some((host, path)) if !host.contains('/') => format!("{host}/{path}"),
            _ => url.to_string(),
        },
    };
    let rest = rest.rsplit_once('@').map_or(rest.as_str(), |(_, r)| r).to_string();
    let rest = rest
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/');
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    }
}

/// The URL of `origin`, without credentials.
pub(crate) fn origin_url(dir: &Path) -> Option<String> {
    text(dir, &["config", "--get", "remote.origin.url"])
        .filter(|s| !s.is_empty())
        .map(|s| strip_userinfo(&s))
}

/// `git rev-list --left-right --count <base>...HEAD` in `dir`: (behind, ahead).
pub(crate) fn behind_ahead(dir: &Path, base: &str) -> Option<(i64, i64)> {
    let range = format!("{base}...HEAD");
    let out = text(dir, &["rev-list", "--left-right", "--count", &range, "--"])?;
    let mut parts = out.split_whitespace();
    let behind = parts.next()?.parse().ok()?;
    let ahead = parts.next()?.parse().ok()?;
    Some((behind, ahead))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_list() {
        let raw = b"worktree /r\0HEAD aaa\0branch refs/heads/main\0\0worktree /w\0HEAD bbb\0detached\0locked reason\0\0worktree /gone\0HEAD ccc\0branch refs/heads/feat/x\0prunable gitdir file points to non-existent location\0\0";
        let w = parse_worktrees(raw);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert!(w[1].detached && w[1].locked && w[1].branch.is_none());
        assert!(w[2].prunable);
        assert_eq!(w[2].branch.as_deref(), Some("feat/x"));
    }

    #[test]
    fn status_v2() {
        let raw = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 aaa aaa src/a b.rs\0\
1 D. N... 100644 000000 000000 aaa 000 gone.rs\0\
1 D. N... 100644 000000 000000 aaa 000 still here.rs\0\
2 R. N... 100644 100644 100644 aaa aaa R100 new.rs\0old.rs\0\
? still here.rs\0? untracked.txt\0";
        let s = parse_status(raw);
        assert_eq!(s.oid.as_deref(), Some("abc"));
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        let changed = ["src/a b.rs", "gone.rs", "still here.rs", "new.rs", "untracked.txt"];
        assert_eq!(s.changed, changed, "each once");
        let entries: Vec<_> = s.entries.iter().map(|entry| String::from_utf8_lossy(entry)).collect();
        assert_eq!(
            entries,
            [
                " M src/a b.rs",
                "D  gone.rs",
                "D  still here.rs",
                "R  new.rs",
                "?? untracked.txt"
            ],
            "as the older form has them"
        );
        let d = parse_status(b"# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!((d.oid, d.branch), (None, None));
    }

    #[test]
    fn default_branch_order() {
        let r = |name: &str, symref: Option<&str>| RefEntry {
            refname: name.to_string(),
            symref: symref.map(String::from),
            ..RefEntry::default()
        };
        let refs = vec![
            r("refs/heads/main", None),
            r("refs/remotes/upstream/HEAD", Some("refs/remotes/upstream/dev")),
            r("refs/remotes/origin/HEAD", Some("refs/remotes/origin/trunk")),
        ];
        assert_eq!(
            default_branch(&refs),
            Some(("trunk".to_string(), "origin/trunk".to_string()))
        );
        assert_eq!(
            default_branch(&refs[..1]),
            Some(("main".to_string(), "main".to_string()))
        );
        assert_eq!(default_branch(&[]), None);
    }

    #[test]
    fn remotes() {
        assert_eq!(
            strip_userinfo("https://u:t@github.com/o/r.git"),
            "https://github.com/o/r.git"
        );
        assert_eq!(strip_userinfo("git@github.com:o/r.git"), "git@github.com:o/r.git");
        for url in [
            "git@github.com:o/r.git",
            "https://github.com/o/r",
            "ssh://git@GitHub.com/o/r.git",
            "https://u:t@github.com/o/r/",
        ] {
            assert_eq!(normalize_remote(url), "github.com/o/r", "{url}");
        }
    }
}

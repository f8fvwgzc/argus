//! `git` as a child process: argument arrays only, `GIT_OPTIONAL_LOCKS=0` and
//! `--no-optional-locks` so a look never takes the `index.lock` an agent needs,
//! a 5 s timeout, and parsers for the `-z` porcelain formats.
//!
//! Ported from github.com/mikelgarciaurbina/adar src/main/git/read/worktrees.ts and
//! src/main/git/read/activity.ts, MIT, (c) 2026 Mikel Garcia (see THIRD_PARTY_NOTICES.md):
//! the worktree-list parsing (blocks of `worktree`, `HEAD`, `branch`, `bare`,
//! `locked`, `prunable`; the first entry is the main worktree), the status
//! read per worktree, and running every look with `GIT_OPTIONAL_LOCKS=0`.

use anyhow::{anyhow, bail, Context, Result};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Longest a git call may take before it is killed.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(5);

/// What a finished git call gave.
pub(crate) struct Output {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Run `git -C dir args…` with extra environment `env`. Fails when git cannot
/// start or runs past [`TIMEOUT`]; a non-zero exit is reported in `ok`.
pub(crate) fn output(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Output> {
    output_from(dir, args, env, Stdio::null())
}

/// The same of a call that reads `stdin`.
pub(crate) fn output_from(dir: &Path, args: &[&str], env: &[(&str, &OsStr)], stdin: Stdio) -> Result<Output> {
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
            "-c",
            "core.quotepath=false",
            "-c",
            "color.ui=false",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    argus_core::programs::clean_env(&mut cmd);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().context("cannot run git")?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let err = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;
    let reading_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let reading_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.take(64 * 1024).read_to_end(&mut v);
        v
    });
    let deadline = Instant::now() + TIMEOUT;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            // The readers are left to finish on their own: a process git
            // started may still hold the pipes.
            bail!(
                "git {} took longer than {} s",
                args.first().unwrap_or(&""),
                TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    let stdout = reading_out.join().unwrap_or_default();
    let stderr = reading_err.join().unwrap_or_default();
    Ok(Output {
        ok: status.success(),
        stdout,
        stderr,
    })
}

/// Standard output of a git call that must succeed.
pub(crate) fn run(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = output(dir, args, &[])?;
    if !out.ok {
        bail!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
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
}

/// Parse `git status --porcelain=v2 -z --branch --untracked-files=normal`.
pub(crate) fn parse_status(bytes: &[u8]) -> Status {
    let text = String::from_utf8_lossy(bytes);
    let mut st = Status::default();
    let mut fields = text.split('\0');
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if let Some(header) = field.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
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
        let kind = field.as_bytes()[0];
        // Fields before the path: `1` has 8, `2` has 9 (then the original
        // path follows as its own NUL field), `u` has 10, `?` and `!` none.
        let path = match kind {
            b'1' => field.splitn(9, ' ').nth(8),
            b'2' => {
                let p = field.splitn(10, ' ').nth(9);
                let _orig = fields.next();
                p
            }
            b'u' => field.splitn(11, ' ').nth(10),
            b'?' => field.get(2..),
            _ => None,
        };
        if let Some(p) = path {
            st.changed.push(p.to_string());
        }
    }
    st
}

/// The status of the worktree at `dir`. What is changed inside a submodule is
/// not looked at: git would start there with settings an agent can have written,
/// and they can name a program, which no sandbox holds here.
pub(crate) fn status(dir: &Path) -> Option<Status> {
    run(
        dir,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
    )
    .ok()
    .map(|b| parse_status(&b))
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
pub(crate) fn normalize_remote(url: &str) -> String {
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
2 R. N... 100644 100644 100644 aaa aaa R100 new.rs\0old.rs\0\
? untracked.txt\0";
        let s = parse_status(raw);
        assert_eq!(s.oid.as_deref(), Some("abc"));
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        assert_eq!(s.changed, vec!["src/a b.rs", "new.rs", "untracked.txt"]);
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

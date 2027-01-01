//! Git for a branch that several computers work on together.
//!
//! Every computer keeps what it knows of such a branch in refs of its own, which nobody checks
//! out: the line, which is the branch itself, and beside it the commits of members that the line
//! does not have yet, each under a name that says whose it is and which commit it is. Commits are
//! put together among git's objects, without a folder ([`join`]); a ref moves only with the value
//! it had named, and several move together or not at all ([`move_refs`]).
//!
//! People and agents work in copies: worktrees below Argus's data folder, each with a local branch
//! of its own ([`make_copy`]). A copy changes in one way only, forward to a commit that has
//! everything it has ([`forward`]), and git itself refuses that where a file would be lost. A
//! conflict is settled in a copy as well ([`settle_start`]).
//!
//! Nothing here decides who does what: that is the caller's part. Every call that changes the
//! repository waits until nobody else of this process does ([`crate::quiet::hold`]). None starts a
//! hook, a filter or a merge program that the repository names, and in a copy none reads the
//! settings that lie there. Do not call them from a thread that must not wait.

mod check;
mod copies;
mod halfway;
mod joined;
mod known;
pub mod modules;
mod reading;
mod settle;
mod undo;

pub use check::check_tree;
pub(crate) use check::check_with;
pub use copies::{
    forward, leave_copy, look, look_sorted, make_copy, make_guest_copy, remove_copy, take_back_copy, Copy, Forward,
    Seen, Whose,
};
pub(crate) use halfway::take_back;
pub use joined::{can_merge, contains, has, join, Joined};
pub use known::{dates, heads_of, meets, only_mine, shared};
pub use reading::{reading_folder, readings, ready_to_read, remove_reading};
pub use settle::{settle_done, settle_left, settle_start, settle_stop, Settling, FIT};
pub use undo::undo;

use crate::bundle::{check_branch, is_commit_id, shown};
use crate::git::{self, Output};
use crate::quiet::hold_for_a_step;
use crate::review::DIFF;
use crate::ProjectInfo;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// Below it are the refs of all workspaces: `<workspace>/<branch>/line` and
/// `<workspace>/<branch>/open/<member>/<commit>`.
pub const WORKSPACE_REFS: &str = "refs/argus/ws/";
/// How many characters of a member's id stand in a ref.
pub const MEMBER_PART: usize = 16;
/// Longest name of a branch.
pub const SLUG_MAX: usize = 40;
/// How many names of files a list has at most.
const NAMES_TOLD: usize = 100;
/// For a git that only looks. A computer that builds something meanwhile takes its time.
const LOOK: Duration = Duration::from_secs(30);

/// The names of the refs of one branch of a workspace. What comes from another computer gets into
/// the name of a ref only through this.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lane {
    /// `<workspace>/<branch>`, by their ids.
    ids: String,
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `id` is `front` with 1 to 64 small hex digits behind it.
fn is_id(id: &str, front: &str) -> bool {
    id.strip_prefix(front)
        .is_some_and(|rest| (1..=64).contains(&rest.len()) && is_hex(rest))
}

/// What became of a git that looks into the repository. That it failed is no error here.
fn ask(repository: &Path, args: &[&str]) -> Result<Output> {
    git::output_from(repository, args, &[], Stdio::null(), LOOK)
}

/// What it says, as text without the line break at its end; an error when it failed.
fn told(repository: &Path, args: &[&str]) -> Result<String> {
    let said = ask(repository, args)?.good(args)?;
    Ok(String::from_utf8_lossy(&said)
        .trim_end_matches(['\n', '\r'])
        .to_string())
}

/// The commit that `name` stands for; `None` when there is none.
fn commit_of(repository: &Path, name: &str) -> Result<Option<String>> {
    let said = ask(
        repository,
        &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")],
    )?;
    let id = String::from_utf8_lossy(&said.stdout).trim().to_string();
    Ok(Some(id).filter(|id| said.ok && is_commit_id(id)))
}

/// An error unless `id` is a full commit id. It says nothing about whether the commit is here.
fn check_id(id: &str) -> Result<()> {
    match is_commit_id(id) {
        true => Ok(()),
        false => bail!("`{}` is not a full commit id", shown(id)),
    }
}

/// The files in what `git cat-file --batch` says, in the order in which they were asked for.
/// `None` for one that is not here.
fn blobs(mut said: &[u8]) -> Vec<Option<&[u8]>> {
    let mut found = Vec::new();
    // `<id> blob <size>`, a line break, that many bytes and another line break. Of one that is
    // not here git says so in the same place, and nothing more.
    while let Some(end) = said.iter().position(|b| *b == b'\n') {
        let (front, rest) = (String::from_utf8_lossy(&said[..end]), &said[end + 1..]);
        let size: Option<usize> = front.rsplit(' ').next().and_then(|size| size.parse().ok());
        match size.filter(|size| *size < rest.len()) {
            Some(size) => {
                found.push(Some(&rest[..size]));
                said = &rest[size + 1..];
            }
            None => {
                found.push(None);
                said = rest;
            }
        }
    }
    found
}

/// The names in a list that git ends with NUL characters.
pub(crate) fn names_in(listed: &[u8]) -> Vec<String> {
    let names = listed.split(|b| *b == 0).filter(|name| !name.is_empty());
    names.map(|name| String::from_utf8_lossy(name).into_owned()).collect()
}

impl Lane {
    /// `None` unless `workspace` is `w_` and `lid` is `b_`, each with hex digits behind it.
    pub fn new(workspace: &str, lid: &str) -> Option<Lane> {
        (is_id(workspace, "w_") && is_id(lid, "b_")).then(|| Lane {
            ids: format!("{workspace}/{lid}"),
        })
    }

    /// The ids of the workspace and of the branch.
    pub(crate) fn ids(&self) -> (&str, &str) {
        self.ids.split_once('/').unwrap_or_default()
    }

    /// The ref of the branch as this computer knows it.
    pub fn line(&self) -> String {
        format!("{WORKSPACE_REFS}{}/line", self.ids)
    }

    /// The ref of a commit of a member that the line does not have yet. `member16` is the
    /// beginning of the member's id, 16 hex digits; `None` for anything else, and unless `commit`
    /// is a full commit id.
    pub fn open(&self, member16: &str, commit: &str) -> Option<String> {
        let fits = member16.len() == MEMBER_PART && is_hex(member16) && is_commit_id(commit);
        fits.then(|| format!("{WORKSPACE_REFS}{}/open/{member16}/{commit}", self.ids))
    }
}

/// What the refs of one branch say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refs {
    pub line: Option<String>,
    /// The commits that wait, each with the beginning of the id of the member whose it is.
    pub open: Vec<(String /* member16 */, String /* commit */)>,
}

/// The refs of every branch of `workspace` in the repository, by the ids of the branches. One git
/// for all of them.
pub fn refs_of(repository: &Path, workspace: &str) -> Result<BTreeMap<String, Refs>> {
    Ok(refs_and_heads(repository, workspace, &[])?.0)
}

/// The same, and the commit each of these local `branches` is at, as [`heads_of`] says it: still
/// one git.
pub fn refs_and_heads(
    repository: &Path,
    workspace: &str,
    branches: &[String],
) -> Result<(BTreeMap<String, Refs>, BTreeMap<String, String>)> {
    if !is_id(workspace, "w_") {
        bail!("`{}` is not the id of a workspace", shown(workspace));
    }
    let below = format!("{WORKSPACE_REFS}{workspace}/");
    let names = known::names_of(branches);
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)", &below];
    args.extend(names.iter().map(String::as_str));
    let listed = told(repository, &args)?;
    Ok((refs_in(&listed, &below), known::heads_in(&listed, branches)))
}

/// What a list of refs has `below` the name of a workspace.
fn refs_in(listed: &str, below: &str) -> BTreeMap<String, Refs> {
    let mut branches: BTreeMap<String, Refs> = BTreeMap::new();
    for line in listed.lines() {
        let Some((id, name)) = line.split_once(' ') else {
            continue;
        };
        let Some(name) = name.strip_prefix(below).filter(|_| is_commit_id(id)) else {
            continue;
        };
        match name.split('/').collect::<Vec<_>>()[..] {
            [lid, "line"] if is_id(lid, "b_") => {
                branches.entry(lid.to_string()).or_default().line = Some(id.to_string());
            }
            // Its name says which commit it is. One that says something else is not from here.
            [lid, "open", member, commit] if is_id(lid, "b_") && commit == id => {
                let open = &mut branches.entry(lid.to_string()).or_default().open;
                open.push((member.to_string(), id.to_string()));
            }
            _ => {}
        }
    }
    branches
}

/// One ref that changes. `None`: it is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// From [`Lane::line`] or [`Lane::open`].
    pub name: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// Whether [`Lane::line`] or [`Lane::open`] gives this name.
fn is_ours(name: &str) -> bool {
    let parts = name.strip_prefix(WORKSPACE_REFS).unwrap_or_default().split('/');
    let (lane, open) = match parts.collect::<Vec<_>>()[..] {
        [workspace, lid, "line"] => (Lane::new(workspace, lid), None),
        [workspace, lid, "open", member, commit] => (Lane::new(workspace, lid), Some((member, commit))),
        _ => return false,
    };
    lane.is_some_and(|lane| open.is_none_or(|(member, commit)| lane.open(member, commit).is_some()))
}

/// Change several refs together or none of them. False when one of them did not have the value
/// `from`: then nothing has changed.
pub fn move_refs(repository: &Path, moves: &[Move]) -> Result<bool> {
    const NONE: &str = "0000000000000000000000000000000000000000";
    let mut names = HashSet::new();
    for one in moves {
        if !is_ours(&one.name) || !names.insert(&one.name) {
            bail!("`{}` is not a ref that Argus moves here", shown(&one.name));
        }
        [&one.from, &one.to]
            .into_iter()
            .flatten()
            .try_for_each(|id| check_id(id))?;
    }
    if moves.is_empty() {
        return Ok(true);
    }
    let _held = hold_for_a_step(repository)?;
    // What is new comes first and what goes comes last. Git writes one ref after the other: when
    // the computer stops in between, there is a ref too many and none too few.
    let mut moves: Vec<&Move> = moves.iter().collect();
    moves.sort_by_key(|one| match (&one.from, &one.to) {
        (None, Some(_)) => 0,
        (_, Some(_)) => 1,
        (_, None) => 2,
    });
    let line = |one: &&Move| {
        let from = one.from.as_deref().unwrap_or(NONE);
        match (&one.from, &one.to) {
            (_, Some(to)) => format!("update {}\0{to}\0{from}\0", one.name),
            (Some(_), None) => format!("delete {}\0{from}\0", one.name),
            (None, None) => format!("verify {}\0{from}\0", one.name),
        }
    };
    let input: String = moves.iter().map(line).collect();
    let args = ["update-ref", "-z", "--stdin"];
    let done = fed(repository, &args, input.as_bytes())?;
    if done.ok {
        return Ok(true);
    }
    for one in &moves {
        // Not as a commit: whatever is there, it is another value.
        let said = ask(repository, &["show-ref", "--verify", "--hash", &one.name])?;
        let now = said
            .ok
            .then(|| String::from_utf8_lossy(&said.stdout).trim().to_string());
        if now != one.from {
            return Ok(false);
        }
    }
    done.good(&args)?;
    Ok(false)
}

/// Give the commit of a line that a new one of the same branch replaces a ref of its own: no other
/// may have it. It stays with the workspace it was given to, and nobody is offered it.
pub fn keep_before(repository: &Path, lane: &Lane, commit: &str) -> Result<()> {
    check_id(commit)?;
    let _held = hold_for_a_step(repository)?;
    let name = format!("{WORKSPACE_REFS}{}/before/{commit}", lane.ids);
    told(repository, &["update-ref", &name, commit]).map(drop)
}

/// A git that reads `input`.
fn fed(repository: &Path, args: &[&str], input: &[u8]) -> Result<Output> {
    let file: File = crate::quiet::file_with(input)?;
    git::output_from(repository, args, &[], file.into(), LOOK)
}

/// The commit of the default branch that others have too: the one of the remote when there is a
/// remote, else the local one. `None` when it is not known.
fn default_commit(root: &Path) -> Result<Option<String>> {
    let has_remote = !told(root, &["remote"])?.is_empty();
    let refs = git::refs(root);
    let Some((_, compare)) = git::default_branch(&refs) else {
        return Ok(None);
    };
    let places = ["refs/remotes/", "refs/heads/"]
        .into_iter()
        .take(if has_remote { 1 } else { 2 });
    let mut found = places.map(|place| format!("{place}{compare}"));
    Ok(found.find_map(|name| refs.iter().find(|one| one.refname == name).map(|one| one.tip.clone())))
}

/// The commit a new branch begins at. `from` is a branch of the user's (`fix-login`,
/// `origin/fix-login`). Without one it is the default branch: as the remote has it when there is
/// a remote, else the local one, so that commits nobody pushed do not go to others unasked.
/// Nothing is fetched.
pub fn start_point(project: &ProjectInfo, from: Option<&str>) -> Result<String> {
    let root = &project.root;
    if let Some(from) = from {
        check_branch(from)?;
        for place in ["refs/heads/", "refs/remotes/"] {
            if let Some(commit) = commit_of(root, &format!("{place}{from}"))? {
                return Ok(commit);
            }
        }
        bail!("{} has no branch {from}, choose another", project.name);
    }
    if let Some(commit) = default_commit(root)? {
        return Ok(commit);
    }
    if !told(root, &["remote"])?.is_empty() {
        bail!(
            "{} does not know the default branch of its remote yet: choose the branch to begin at",
            project.name
        );
    }
    let head = commit_of(root, "HEAD")?;
    head.ok_or_else(|| anyhow!("{} has no commit yet, make a first one", project.name))
}

/// Where the work of `line` begins: the last commit it has in common with the default branch, for
/// [`numbers`] and for the diff of the branch. `None` when there is none.
pub fn base_of(project: &ProjectInfo, line: &str) -> Result<Option<String>> {
    check_id(line)?;
    let Some(default) = default_commit(&project.root)? else {
        return Ok(None);
    };
    let said = ask(&project.root, &["merge-base", line, &default])?;
    if !said.ok && !said.stderr.is_empty() {
        said.good(&["merge-base"])?;
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&said.stdout).trim().to_string()).filter(|id| is_commit_id(id)))
}

/// What a branch changes against the commit it began at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Numbers {
    pub files: u32,
    /// Its commits that `base` does not have.
    pub ahead: u32,
    /// The changed files, at most 100 of them.
    pub paths: Vec<String>,
}

pub fn numbers(project: &ProjectInfo, base: &str, line: &str) -> Result<Numbers> {
    [base, line].into_iter().try_for_each(check_id)?;
    let list = [&DIFF[..], &["--name-only", "-z", base, line]].concat();
    let mut paths = names_in(&ask(&project.root, &list)?.good(&list)?);
    let files = paths.len() as u32;
    paths.truncate(NAMES_TOLD);
    let ahead = told(
        &project.root,
        &["rev-list", "--count", &format!("{base}..{line}"), "--"],
    )?;
    Ok(Numbers {
        files,
        ahead: ahead.parse()?,
        paths,
    })
}

/// The name of a branch from what somebody typed: small letters and digits, `.`, `_` and `-`,
/// at most 40. A blank and a `/` become `-`, any other sign goes. `None` when no letter is left:
/// "Use letters and digits".
pub fn slug(typed: &str) -> Option<String> {
    let mut name = String::new();
    for sign in typed.trim().chars() {
        let sign = match sign {
            '/' => '-',
            sign if sign.is_whitespace() => '-',
            sign => sign.to_ascii_lowercase(),
        };
        let last = name.chars().next_back();
        let fits = match sign {
            'a'..='z' | '0'..='9' => true,
            '_' => last.is_some(),
            // One of them is enough, and git takes no two dots.
            '-' | '.' => last.is_some_and(|last| !matches!(last, '-' | '.')),
            _ => false,
        };
        if fits {
            name.push(sign);
        }
    }
    name.truncate(SLUG_MAX);
    loop {
        let short = name.trim_end_matches(['.', '-', '_']);
        let short = short.strip_suffix(".lock").unwrap_or(short);
        if short.len() == name.len() {
            break;
        }
        name.truncate(short.len());
    }
    is_slug(&name).then_some(name)
}

/// Whether `name` can be the name of a branch as it is, as every name that [`slug`] gives.
pub fn is_slug(name: &str) -> bool {
    let sign = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-');
    (1..=SLUG_MAX).contains(&name.len())
        && name.bytes().all(sign)
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.contains(|c: char| c.is_ascii_lowercase())
        && !name.contains("..")
        && !name.ends_with('.')
        && !name.ends_with(".lock")
}

#[cfg(all(test, unix))]
mod tests;

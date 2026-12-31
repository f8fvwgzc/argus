//! A branch as one file, from one computer of a team to another: the owner
//! writes the commits of a branch that the receiver lacks into a git bundle
//! ([`bundle_create`]), and the receiver takes them into a ref of its own under
//! [`TEAM_REFS`] ([`bundle_fetch`]). [`add_worktree_from_ref`] then opens that
//! ref as a worktree.
//!
//! The names and ids in these calls come from another computer. Each one is
//! checked before git sees it ([`check_branch`], [`check_team_ref`],
//! [`is_commit_id`]), a name never stands where git reads an option, and no
//! call starts a hook, asks a question or follows a submodule.
//!
//! Taking a bundle changes the commits and one ref of the repository, never a
//! working tree or an index. A bundle that is refused leaves nothing: it is
//! read into a folder beside it first, with every object checked, and only one
//! that passes is fetched.
//!
//! [`add_worktree_from_ref`]: crate::checkout::add_worktree_from_ref

mod lane;

pub use lane::{lane_bundle, lane_fetch};

use crate::checkout::last_lines;
use crate::lane::check_with;
use crate::{after, git, review, ProjectInfo};
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::Collected;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Where the branches of teammates go. Argus pushes one named branch only, so
/// nothing under it is ever pushed.
pub const TEAM_REFS: &str = "refs/argus/team/";
/// The largest bundle that is taken, in bytes.
pub const BUNDLE_MAX: u64 = 200 * 1024 * 1024;
/// How many commits a receiver may name as the ones it has.
pub const HAVE_MAX: usize = 256;
/// How many of them are looked up here.
const HAVE_USED: usize = 64;
/// Longest branch or ref name, in bytes.
const NAME_MAX: usize = 250;
/// The lines before the commits of a bundle are at most this long together.
const HEADER_MAX: usize = 256 * 1024;
/// For writing a bundle, checking one and fetching from one.
const LONG: Duration = Duration::from_secs(300);
/// How long git may look at the commits of a small bundle, and a second more for each MB: some
/// bytes can hold a file of gigabytes, which git reads through to know what it is.
const READ: Duration = Duration::from_secs(30);
/// For `git bundle verify`, which walks the commits of the repository.
const VERIFY: Duration = Duration::from_secs(60);

/// Whether `text` is a full commit id: 40 lower-case hex digits.
pub fn is_commit_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Why `name` is no ref name for git (`git check-ref-format`), if it is none.
fn ref_fault(name: &str) -> Option<&'static str> {
    let forbidden = |c: char| c.is_control() || " ~^:?*[\\".contains(c);
    let part_fault = |part: &str| part.is_empty() || part.starts_with('.') || part.ends_with(".lock");
    Some(match name {
        "" => "it is empty",
        name if name.len() > NAME_MAX => "it is too long",
        name if name.starts_with('-') => "it begins with `-`",
        name if name.chars().any(forbidden) => "it has a character git does not allow in a name",
        name if name.contains("..") || name.contains("@{") || name == "@" => "it has `..` or `@{` in it",
        name if name.ends_with('.') => "it ends with a dot",
        name if name.split('/').any(part_fault) => "a part of it is empty, begins with a dot or ends with `.lock`",
        _ => return None,
    })
}

/// Refuse a branch name that git would not take, or that it could read as
/// something else: an option, a range, a path out of `refs/heads/`.
pub fn check_branch(name: &str) -> Result<()> {
    let fault = match name {
        "HEAD" => Some("git keeps that name for itself"),
        name => ref_fault(name),
    };
    match fault {
        Some(fault) => bail!("`{}` is not a branch name: {fault}", shown(name)),
        None => Ok(()),
    }
}

/// Refuse a ref that is not `refs/argus/team/<member>/<branch>`.
pub fn check_team_ref(name: &str) -> Result<()> {
    let rest = name.strip_prefix(TEAM_REFS);
    let fault = match rest.map(|rest| rest.split_once('/')) {
        None => Some("it is not under refs/argus/team/"),
        Some(None) => Some("it needs a member and a branch behind refs/argus/team/"),
        Some(Some(_)) => ref_fault(name),
    };
    match fault {
        Some(fault) => bail!("`{}` is not a ref for a teammate's branch: {fault}", shown(name)),
        None => Ok(()),
    }
}

/// A name from elsewhere for an error message: short, and on one line.
pub(crate) fn shown(name: &str) -> String {
    let clean = |c: char| if c.is_control() { '?' } else { c };
    name.chars().take(80).map(clean).collect()
}

/// The commit `name` points to in the repository of `dir`.
fn commit(dir: &Path, name: &str) -> Option<String> {
    let args = ["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")];
    git::text(dir, &args).filter(|id| is_commit_id(id))
}

/// Removes a file, and a folder of this module beside it, when it goes out of
/// scope; the file stays once it is [`kept`](Gone::keep).
struct Gone<'a> {
    file: Option<&'a Path>,
    folder: Option<PathBuf>,
}

impl Gone<'_> {
    fn keep(&mut self) {
        self.file = None;
    }
}

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file {
            let _ = std::fs::remove_file(file);
        }
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// The lines a bundle begins with.
#[derive(Debug, PartialEq, Eq)]
struct Header {
    /// What it holds: commit and full ref name.
    refs: Vec<(String, String)>,
    /// The commits the receiver must have.
    needs: Vec<String>,
    /// Where the commits begin, in bytes from the start.
    pack_at: u64,
}

/// Read the header of the bundle `file`. Only the form with SHA-1 ids and
/// without options is taken, which is what [`bundle_create`] writes.
fn read_header(file: &mut File) -> Result<Header> {
    const FIRST: &[u8] = b"# v2 git bundle\n";
    let mut start = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(HEADER_MAX as u64).read_to_end(&mut start)?;
    let Some(rest) = start.strip_prefix(FIRST) else {
        bail!("the file is not a git bundle of the kind Argus writes");
    };
    let mut header = Header {
        refs: Vec::new(),
        needs: Vec::new(),
        pack_at: FIRST.len() as u64,
    };
    for line in rest.split_inclusive(|b| *b == b'\n') {
        let Some(text) = line.strip_suffix(b"\n") else {
            break;
        };
        header.pack_at += line.len() as u64;
        if text.is_empty() {
            let pack = &start[(header.pack_at as usize).min(start.len())..];
            if !pack.starts_with(b"PACK") {
                bail!("the bundle is damaged: no commits follow its first lines");
            }
            return Ok(header);
        }
        let text =
            std::str::from_utf8(text).map_err(|_| anyhow!("the bundle is damaged: its first lines are no text"))?;
        let (id, name) = text.split_once(' ').unwrap_or((text, ""));
        match id.strip_prefix('-') {
            Some(need) if is_commit_id(need) => header.needs.push(need.to_string()),
            None if is_commit_id(id) && !name.is_empty() => header.refs.push((id.to_string(), name.to_string())),
            _ => bail!("the bundle is damaged: a line of it names no commit"),
        }
    }
    bail!("the bundle is damaged: its first lines do not end")
}

/// A bundle that was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundled {
    /// The commit of the branch in it.
    pub head: String,
    /// Its size in bytes.
    pub bytes: u64,
}

/// Write the commits of `branch` in `repository` that the receiver lacks into
/// the new file `output`: all of the branch without the commits in `have`,
/// which the receiver says it has (ids this repository does not know are left
/// out). A receiver that has all of it gets the last commit alone.
///
/// Refused, with nothing left at `output`: a name that is no branch name, an
/// id in `have` that is no full commit id, more than [`HAVE_MAX`] of them, a
/// branch that is not there, a file that exists, and a bundle of more than
/// `cap` bytes, which is ended as soon as it has grown past them.
pub fn bundle_create(repository: &Path, branch: &str, have: &[String], output: &Path, cap: u64) -> Result<Bundled> {
    check_branch(branch)?;
    write_bundle(repository, &format!("refs/heads/{branch}"), branch, have, output, cap)
}

/// The same for the ref with the full name `name`, which the user knows as `branch`.
fn write_bundle(
    repository: &Path,
    name: &str,
    branch: &str,
    have: &[String],
    output: &Path,
    cap: u64,
) -> Result<Bundled> {
    if have.len() > HAVE_MAX {
        bail!(
            "{} commits are named as known, at most {HAVE_MAX} are taken",
            have.len()
        );
    }
    if let Some(wrong) = have.iter().find(|id| !is_commit_id(id)) {
        bail!("`{}` is not a full commit id", shown(wrong));
    }
    if !output.is_absolute() {
        bail!("the bundle needs a full path");
    }
    let Some(head) = commit(repository, name) else {
        bail!("there is no branch {branch} with a commit here");
    };
    let known = have.iter().filter(|id| commit(repository, id).is_some());
    let mut without: Vec<String> = known.take(HAVE_USED).map(|id| format!("^{id}")).collect();
    if !without.is_empty() {
        // Git writes no bundle without a commit in it.
        let mut new = vec!["rev-list", "--max-count=1", head.as_str()];
        new.extend(without.iter().map(String::as_str));
        if git::run(repository, &new)?.is_empty() {
            let parents = git::text(repository, &["rev-parse", &format!("{head}^@")]).unwrap_or_default();
            let parents = parents.lines().filter(|id| is_commit_id(id));
            without = parents.map(|id| format!("^{id}")).collect();
        }
    }
    let mut args = vec!["bundle", "create", "-", name];
    args.extend(without.iter().map(String::as_str));

    // Not over a file that is there: the path is the caller's, the name could be anyone's.
    let file = File::options().write(true).create_new(true).open(output);
    let file = file.with_context(|| format!("cannot write the bundle {}", output.display()))?;
    let mut gone = Gone {
        file: Some(output),
        folder: None,
    };
    let mut command = git::command(repository, &args, &[]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(file.try_clone()?))
        .stderr(Stdio::piped());
    let mut child = argus_core::process::spawn(&mut command).context("cannot run git")?;
    let stderr = Collected::of(child.stderr.take(), 64 * 1024);
    let deadline = Instant::now() + LONG;
    let written = || file.metadata().map_or(0, |meta| meta.len());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let late = Instant::now() >= deadline;
        if late || written() > cap {
            git::end(&mut child);
            match late {
                true => bail!("git took longer than {} s to write the bundle", LONG.as_secs()),
                false => bail!("{}", too_large(branch, cap)),
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !status.success() {
        let why = last_lines(&String::from_utf8_lossy(&stderr.bytes()), 5, 800);
        bail!("git could not write the bundle: {why}");
    }
    let bytes = written();
    if bytes > cap {
        bail!("{}", too_large(branch, cap));
    }
    drop(file);
    // The branch can have moved since it was looked at: the file says what it holds.
    let header = read_header(&mut File::open(output)?)?;
    let head = match &header.refs[..] {
        [(id, held)] if held == name => id.clone(),
        _ => bail!("git wrote a bundle that does not hold {branch} alone"),
    };
    gone.keep();
    Ok(Bundled { head, bytes })
}

/// What git has against the commits in a bundle, as the end of a sentence. Its own words are lines
/// about the ids of objects, as `error: object 3646144b…: hasDotgit: contains '.git'`.
fn not_allowed(said: &str) -> String {
    let rule = |line: &str| {
        line.strip_prefix("error: object ")?
            .split(": ")
            .nth(1)
            .map(String::from)
    };
    match said.lines().find_map(rule).as_deref() {
        Some("hasDotgit") => "it has a file or a folder with the name .git".to_string(),
        Some(rule) => format!("it breaks a rule of git: {rule}"),
        None => {
            let why = last_lines(said, 1, 400);
            format!("the bundle is damaged or holds something git does not allow: {why}")
        }
    }
}

fn too_large(branch: &str, cap: u64) -> String {
    format!(
        "{branch} is too large to share: its commits take more than {} MB",
        cap / (1024 * 1024)
    )
}

/// Take `branch` out of the file `bundle` into `dest`, a ref under
/// [`TEAM_REFS`] of `repository`, which is set to `head`, the commit the owner
/// named. The bundle file is deleted, however the call ends.
///
/// In this order: the names and the id are checked; the file must be a bundle
/// that holds `branch` at `head` and nothing else; `git bundle verify` must
/// find every commit it builds on; every object in it is checked in a folder
/// beside it, and the files of the commit are measured there
/// ([`crate::lane::check_tree`]); then git fetches it with its own check of the objects on, hooks
/// off, without tags and without submodules. Nothing of a working tree or an
/// index is touched. When any step fails, `dest` is as it was before: absent,
/// or at the commit of an earlier fetch.
pub fn bundle_fetch(repository: &Path, bundle: &Path, branch: &str, dest: &str, head: &str) -> Result<()> {
    let gone = Gone {
        file: Some(bundle),
        folder: None,
    };
    check_branch(branch)?;
    check_team_ref(dest)?;
    let name = format!("refs/heads/{branch}");
    let is_it = |held: &str| held == name;
    let taken = take_bundle(repository, bundle, gone, branch, &is_it, dest, head, &|_| Ok(None))?;
    taken.map_err(|why| anyhow!("{branch} cannot be taken here: {why}"))
}

/// A reason why a commit cannot be taken, looked for with the variables that let git see it.
type WhyNot<'a> = &'a dyn Fn(&[(&str, &OsStr)]) -> Result<Option<String>>;

/// The work of [`bundle_fetch`]; `is_it` says whether the ref of this full name can be the one in
/// the bundle, which the user knows as `branch`. The inner error is a reason in what the bundle
/// holds, as the end of a sentence: it is the same when it comes again. `why_not` looks at the
/// commit before a ref is there.
#[allow(clippy::too_many_arguments)]
fn take_bundle(
    repository: &Path,
    bundle: &Path,
    mut gone: Gone,
    branch: &str,
    is_it: &dyn Fn(&str) -> bool,
    dest: &str,
    head: &str,
    why_not: WhyNot,
) -> Result<Result<(), String>> {
    if !is_commit_id(head) {
        bail!("`{}` is not a full commit id", shown(head));
    }
    let Some(path) = bundle.to_str().filter(|_| bundle.is_absolute()) else {
        bail!("the bundle needs a full path that is text");
    };
    // The file itself, not what a link at its place points to.
    let meta = std::fs::symlink_metadata(bundle).context("the bundle file is not there")?;
    if !meta.is_file() {
        bail!("the bundle is not a file");
    }
    if meta.len() > BUNDLE_MAX {
        bail!("the bundle is larger than {} MB", BUNDLE_MAX / (1024 * 1024));
    }
    let mut file = File::open(bundle).context("cannot read the bundle")?;
    let header = read_header(&mut file)?;
    let name = match &header.refs[..] {
        [(id, held)] if is_it(held) && id == head => held,
        [(_, held)] if is_it(held) => {
            bail!("the bundle holds another commit of {branch} than the one that was shared")
        }
        _ => bail!("the bundle does not hold {branch} alone"),
    };

    let verify = ["bundle", "verify", "--quiet", path];
    let out = git::output_from(repository, &verify, &[], Stdio::null(), VERIFY)?;
    if !out.ok {
        let why = last_lines(&String::from_utf8_lossy(&out.stderr), 5, 800);
        bail!("git does not take the bundle: {why}");
    }

    // Every object is read and checked where nothing of the repository changes: a
    // fetch that git refuses half way leaves a file among the repository's commits.
    let Some(objects) = git::text(
        repository,
        &["rev-parse", "--path-format=absolute", "--git-path", "objects"],
    ) else {
        bail!("{} is not a git repository", repository.display());
    };
    let scratch = PathBuf::from(format!("{path}.check"));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir(&scratch).context("cannot make a folder to check the bundle in")?;
    gone.folder = Some(scratch.clone());
    file.seek(SeekFrom::Start(header.pack_at))?;
    let objects = git::in_a_list(&objects);
    let apart: [(&str, &OsStr); 2] = [
        ("GIT_OBJECT_DIRECTORY", scratch.as_os_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", OsStr::new(&objects)),
    ];
    let check = ["index-pack", "--strict", "--fix-thin", "--stdin"];
    let (began, limit) = (Instant::now(), LONG.min(READ + Duration::from_secs(meta.len() >> 20)));
    let out = match git::output_from(repository, &check, &apart, Stdio::from(file), limit) {
        Err(_) if began.elapsed() >= limit => {
            let limit = limit.as_secs();
            return Ok(Err(format!(
                "git took longer than {limit} seconds to look at its commits"
            )));
        }
        out => out?,
    };
    if !out.ok {
        return Ok(Err(not_allowed(&String::from_utf8_lossy(&out.stderr))));
    }
    if let Some(why) = check_with(repository, &apart, head)? {
        return Ok(Err(why));
    }
    if let Some(why) = why_not(&apart)? {
        return Ok(Err(why));
    }

    let before = commit(repository, dest);
    let refspec = format!("+{name}:{dest}");
    let fetch = [
        "-c",
        "fetch.fsckObjects=true",
        "-c",
        "transfer.fsckObjects=true",
        "-c",
        "fetch.recurseSubmodules=false",
        "-c",
        "submodule.recurse=false",
        // Nothing is tidied up behind it: that would start a hook of its own kind.
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "-c",
        "fetch.writeCommitGraph=false",
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        // No rule of the settings says where else the branch goes.
        "--refmap=",
        "--",
        path,
        refspec.as_str(),
    ];
    // Only a file is read, whatever the settings make of its path.
    let only_files: [(&str, &OsStr); 1] = [("GIT_ALLOW_PROTOCOL", OsStr::new("file"))];
    let fetched = git::output_from(repository, &fetch, &only_files, Stdio::null(), LONG);
    let failure = match fetched {
        Ok(out) if out.ok => match commit(repository, dest) {
            Some(now) if now == head => return Ok(Ok(())),
            _ => "it did not bring the commit that was shared".to_string(),
        },
        Ok(out) => last_lines(&String::from_utf8_lossy(&out.stderr), 5, 800),
        Err(error) => format!("{error:#}"),
    };
    put_back(repository, dest, before.as_deref());
    bail!("git could not fetch the bundle: {failure}")
}

/// Set `dest` to what it was before a fetch that failed.
fn put_back(repository: &Path, dest: &str, before: Option<&str>) {
    if commit(repository, dest).as_deref() == before {
        return;
    }
    let _ = match before {
        Some(before) => git::output(repository, &["update-ref", dest, before], &[]),
        None => git::output(repository, &["update-ref", "-d", dest], &[]),
    };
}

/// The commits a receiver names as the ones it has, for [`bundle_create`] on the
/// owner's computer: the tips of its branches, of the branches of its remotes
/// and of what it fetched from teammates and workspaces, the newest first, at most `max`.
pub fn have_ids(repository: &Path, max: usize) -> Vec<String> {
    let count = format!("--count={}", max.min(HAVE_MAX) * 2);
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(objectname) %(objecttype)",
        count.as_str(),
        "refs/heads",
        "refs/remotes",
        "refs/argus/team",
        "refs/argus/ws",
    ];
    let listed = git::text(repository, &args).unwrap_or_default();
    let mut ids: Vec<String> = Vec::new();
    for line in listed.lines() {
        if let Some(id) = line.strip_suffix(" commit").filter(|id| is_commit_id(id)) {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
    }
    ids.truncate(max.min(HAVE_MAX));
    ids
}

/// A branch as its owner sees it before sharing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchChanges {
    /// Its last commit.
    pub head: String,
    /// How many files it changes against the default branch of the project, by
    /// its commits alone: work that is not committed is not shared. Against
    /// nothing, so every file of it, when the two have no commit in common or
    /// the project has no default branch.
    pub files: usize,
}

/// What sharing `branch` of `project` would send.
pub fn branch_changes(project: &ProjectInfo, branch: &str) -> Result<BranchChanges> {
    check_branch(branch)?;
    let root = &project.root;
    let Some(head) = commit(root, &format!("refs/heads/{branch}")) else {
        bail!("{} has no branch {branch} with a commit", project.name);
    };
    let default = project.default_branch.as_ref();
    let tip = default.and_then(|default| after::base_ref(root, default));
    let start = tip.and_then(|(_, tip)| git::text(root, &["merge-base", &head, &tip]));
    let start = start.filter(|id| is_commit_id(id));
    let start = start.unwrap_or_else(|| review::EMPTY_TREE.to_string());
    if start == head {
        return Ok(BranchChanges { head, files: 0 });
    }
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "--name-only",
        "-z",
        start.as_str(),
        head.as_str(),
        "--",
    ];
    let names = git::run(root, &args)?;
    let files = names.split(|b| *b == 0).filter(|name| !name.is_empty()).count();
    Ok(BranchChanges { head, files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::add_worktree_from_ref;
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::process::Command;

    /// Git as a person at a terminal runs it, with nothing of this machine's settings.
    fn git_with(dir: &Path, args: &[&str], input: &[u8]) -> (bool, String) {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Dev")
            .env("GIT_AUTHOR_EMAIL", "dev@example.com")
            .env("GIT_COMMITTER_NAME", "Dev")
            .env("GIT_COMMITTER_EMAIL", "dev@example.com")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let (ok, said) = git_with(dir, args, b"");
        assert!(ok, "git {args:?} in {}", dir.display());
        said
    }

    fn commit_file(repo: &Path, file: &str, text: &[u8]) -> String {
        let path = repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", "Change"]);
        git(repo, &["rev-parse", "HEAD"])
    }

    /// The owner's repository with `main` and, two commits on, `feat`; and the
    /// receiver's, a clone of it from before `feat`.
    struct Lab {
        dir: PathBuf,
        owner: PathBuf,
        receiver: PathBuf,
        main: String,
        feat: String,
        _temp: tempfile::TempDir,
    }

    const DEST: &str = "refs/argus/team/bat/feat";

    fn lab() -> Lab {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let (owner, receiver) = (dir.join("cart-demo"), dir.join("receiver"));
        std::fs::create_dir(&owner).unwrap();
        git(&owner, &["init", "-q", "-b", "main"]);
        let main = commit_file(&owner, "a.txt", b"one\n");
        git(&dir, &["clone", "-q", "cart-demo", "receiver"]);
        git(&owner, &["checkout", "-q", "-b", "feat"]);
        commit_file(&owner, "b.txt", b"two\n");
        let feat = commit_file(&owner, "src/c.txt", b"three\n");
        git(&owner, &["checkout", "-q", "main"]);
        Lab {
            dir,
            owner,
            receiver,
            main,
            feat,
            _temp: temp,
        }
    }

    impl Lab {
        /// A bundle of `feat` for a receiver that has `main`.
        fn bundle(&self, name: &str) -> PathBuf {
            let out = self.dir.join(name);
            let made = bundle_create(&self.owner, "feat", std::slice::from_ref(&self.main), &out, BUNDLE_MAX);
            assert_eq!(made.unwrap().head, self.feat);
            out
        }

        fn project(&self, root: &Path) -> ProjectInfo {
            ProjectInfo {
                id: "p".into(),
                name: "cart-demo".into(),
                root: root.to_path_buf(),
                git: true,
                default_branch: Some(("main".into(), "main".into())),
                worktrees: vec![root.to_path_buf()],
            }
        }
    }

    /// Every file under `dir` with its bytes; `.git` only where `inside` says so.
    fn files(dir: &Path, inside: bool) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if inside || entry.file_name() != ".git" {
                        folders.push(path);
                    }
                } else {
                    found.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        found
    }

    /// The working tree of a checkout, its index and what it has checked out.
    fn checkout_of(repo: &Path) -> (BTreeMap<PathBuf, Vec<u8>>, Vec<u8>, Vec<u8>) {
        let index = std::fs::read(repo.join(".git/index")).unwrap();
        let head = std::fs::read(repo.join(".git/HEAD")).unwrap();
        (files(repo, false), index, head)
    }

    /// A hook of `repo` that leaves a mark when git starts it.
    fn hook(repo: &Path, name: &str, mark: &Path) {
        let path = repo.join(".git/hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        program(&path, &format!("#!/bin/sh\ntouch '{}'\n", mark.display()));
    }

    /// Written by another process: this one must not hold a program open for
    /// writing while a test in another thread starts one.
    fn program(path: &Path, text: &str) {
        let mut sh = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
    }

    fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    /// Nobody works in the folder.
    fn nobody(_folder: &Path) -> Option<String> {
        None
    }

    /// A worktree of the receiver on `feat`, and the owner with it checked out.
    fn opened(lab: &Lab) -> (ProjectInfo, PathBuf, PathBuf) {
        bundle_fetch(&lab.receiver, &lab.bundle("feat.bundle"), "feat", DEST, &lab.feat).unwrap();
        let (project, data) = (lab.project(&lab.receiver), lab.dir.join("data"));
        let path = add_worktree_from_ref(&project, DEST, "team/bat/feat", &data).unwrap();
        git(&lab.owner, &["checkout", "-q", "feat"]);
        (project, data, path)
    }

    /// The receiver fetches what the owner has on `feat` now.
    fn fetch_again(lab: &Lab) -> String {
        let out = lab.dir.join("again.bundle");
        let made = bundle_create(&lab.owner, "feat", &have_ids(&lab.receiver, 32), &out, BUNDLE_MAX).unwrap();
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &made.head).unwrap();
        made.head
    }

    #[test]
    fn a_branch_goes_from_one_clone_into_a_worktree_of_another() {
        let lab = lab();
        let have = have_ids(&lab.receiver, 32);
        assert_eq!(
            have,
            std::slice::from_ref(&lab.main),
            "the receiver has main and nothing else"
        );
        let out = lab.dir.join("feat.bundle");
        let made = bundle_create(&lab.owner, "feat", &have, &out, BUNDLE_MAX).unwrap();
        assert_eq!(made.head, lab.feat);
        assert_eq!(made.bytes, std::fs::metadata(&out).unwrap().len());
        let header = read_header(&mut File::open(&out).unwrap()).unwrap();
        assert_eq!(
            header.needs,
            std::slice::from_ref(&lab.main),
            "only what the receiver lacks"
        );
        assert_eq!(header.refs, [(lab.feat.clone(), "refs/heads/feat".to_string())]);

        let mark = lab.dir.join("a-hook-ran");
        for name in ["reference-transaction", "post-checkout", "pre-auto-gc"] {
            hook(&lab.receiver, name, &mark);
        }
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &made.head).unwrap();
        assert!(!out.exists() && !lab.dir.join("feat.bundle.check").exists());
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), lab.feat);
        assert!(!lab.receiver.join(".git/FETCH_HEAD").exists());
        assert_eq!(
            git(&lab.receiver, &["branch", "--list", "feat"]),
            "",
            "no branch of its own"
        );

        let data = lab.dir.join("data");
        let project = lab.project(&lab.receiver);
        let path = add_worktree_from_ref(&project, DEST, "team/bat/feat", &data).unwrap();
        assert_eq!(path, data.join("worktrees/cart-demo/team-bat-feat"));
        assert_eq!(std::fs::read(path.join("src/c.txt")).unwrap(), b"three\n");
        assert_eq!(git(&path, &["symbolic-ref", "--short", "HEAD"]), "team/bat/feat");
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), lab.feat);
        let (upstream, _) = git_with(&path, &["rev-parse", "--abbrev-ref", "@{upstream}"], b"");
        assert!(!upstream, "a plain push there has no aim");
        assert!(!mark.exists(), "no hook ran");
        assert_eq!(
            crate::checkout::worktree_of(&project, &data, path.to_str().unwrap()).unwrap(),
            path,
            "the project knows it as one of its worktrees"
        );

        // A second time: the branch is there, then the folder.
        let again = refused(add_worktree_from_ref(&project, DEST, "team/bat/feat", &data));
        assert!(again.contains("the branch team/bat/feat is there already"), "{again}");
        git(
            &lab.receiver,
            &["worktree", "remove", "--force", path.to_str().unwrap()],
        );
        git(&lab.receiver, &["branch", "-D", "team/bat/feat"]);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("kept.txt"), "mine").unwrap();
        let again = refused(add_worktree_from_ref(&project, DEST, "team/bat/feat", &data));
        assert!(again.contains("team-bat-feat is there already"), "{again}");
        assert_eq!(std::fs::read(path.join("kept.txt")).unwrap(), b"mine");
        assert_eq!(git(&lab.receiver, &["branch", "--list", "team/*"]), "");
    }

    #[test]
    fn a_teammates_worktree_moves_forward_only_when_nothing_can_be_lost() {
        use crate::checkout::{changed_files, changed_tracked_files, forward_worktree_to_ref};
        let lab = lab();
        let out = lab.bundle("feat.bundle");
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat).unwrap();
        let (project, data) = (lab.project(&lab.receiver), lab.dir.join("data"));
        let path = add_worktree_from_ref(&project, DEST, "team/bat/feat", &data).unwrap();
        let forward = |path: &Path| forward_worktree_to_ref(&project, DEST, "team/bat/feat", path, &data, &nobody);
        let head = |path: &Path| git(path, &["rev-parse", "HEAD"]);
        // The owner commits and shares again, and the receiver fetches again.
        let fetch_more = |text: &[u8], have: &String| {
            git(&lab.owner, &["checkout", "-q", "feat"]);
            let newer = commit_file(&lab.owner, "src/c.txt", text);
            git(&lab.owner, &["checkout", "-q", "main"]);
            let out = lab.dir.join("more.bundle");
            bundle_create(&lab.owner, "feat", std::slice::from_ref(have), &out, BUNDLE_MAX).unwrap();
            bundle_fetch(&lab.receiver, &out, "feat", DEST, &newer).unwrap();
            newer
        };
        // Nothing new was fetched: nothing happens.
        forward(&path).unwrap();
        let second = fetch_more(b"four\n", &lab.feat);
        assert_eq!(head(&path), lab.feat, "a fetch moves no worktree");
        let still = format!(
            "still at the older commit {}, not at the fetched {}",
            &lab.feat[..8],
            &second[..8]
        );

        // A changed file of the user: it stays, and the refusal says where the worktree is.
        std::fs::write(path.join("b.txt"), "mine\n").unwrap();
        let said = refused(forward(&path));
        assert!(
            said.contains(&still) && said.contains("changes that are not committed"),
            "{said}"
        );
        assert_eq!(
            (head(&path), std::fs::read(path.join("b.txt")).unwrap()),
            (lab.feat.clone(), b"mine\n".to_vec())
        );
        git(&path, &["checkout", "-q", "--", "b.txt"]);
        // On another branch.
        git(&path, &["checkout", "-q", "-b", "mine"]);
        let said = refused(forward(&path));
        assert!(
            said.contains(&still) && said.contains("not on the branch team/bat/feat"),
            "{said}"
        );
        git(&path, &["checkout", "-q", "team/bat/feat"]);
        // A folder Argus did not make, though the project knows it.
        let plain = lab.dir.join("plain");
        git(
            &lab.receiver,
            &["worktree", "add", "-q", "--detach", plain.to_str().unwrap(), &lab.feat],
        );
        let mut knows = lab.project(&lab.receiver);
        knows.worktrees.push(plain.clone());
        let said = refused(forward_worktree_to_ref(
            &knows,
            DEST,
            "team/bat/feat",
            &plain,
            &data,
            &nobody,
        ));
        assert!(said.contains("Argus did not make this folder"), "{said}");
        assert_eq!(head(&plain), lab.feat);
        let said = refused(forward(&lab.dir.join("nowhere")));
        assert!(said.contains("there is no folder"), "{said}");

        // Clean: it moves, a new file of the user stays, and no hook runs.
        std::fs::write(path.join("notes.txt"), "mine\n").unwrap();
        assert_eq!(changed_files(&path), ["notes.txt"]);
        assert!(
            changed_tracked_files(&path).is_empty(),
            "a file git does not track is not listed"
        );
        let mark = lab.dir.join("a-hook-ran");
        for name in ["post-merge", "post-checkout", "reference-transaction"] {
            hook(&lab.receiver, name, &mark);
        }
        forward(&path).unwrap();
        assert_eq!(head(&path), second);
        assert_eq!(std::fs::read(path.join("src/c.txt")).unwrap(), b"four\n");
        assert_eq!(std::fs::read(path.join("notes.txt")).unwrap(), b"mine\n");
        assert!(!mark.exists(), "a hook ran");
        std::fs::remove_dir_all(lab.receiver.join(".git/hooks")).unwrap();

        // Commits of its own in the worktree: the fetched commit does not build on them.
        let own = commit_file(&path, "own.txt", b"own\n");
        let third = fetch_more(b"five\n", &second);
        let said = refused(forward(&path));
        assert!(
            said.contains(&format!("still at the older commit {}", &own[..8])),
            "{said}"
        );
        assert!(
            said.contains(&third[..8]) && said.contains("does not build on it"),
            "{said}"
        );
        assert_eq!(head(&path), own);
        // Only a ref of a teammate is a place to move to.
        let said = refused(forward_worktree_to_ref(
            &project,
            "refs/heads/main",
            "team/bat/feat",
            &path,
            &data,
            &nobody,
        ));
        assert!(said.contains("not under refs/argus/team/"), "{said}");
    }

    #[test]
    fn moving_a_worktree_forward_covers_no_file_that_git_ignores() {
        use crate::checkout::forward_worktree_to_ref;
        let lab = lab();
        let (project, data, path) = opened(&lab);
        let forward = || forward_worktree_to_ref(&project, DEST, "team/bat/feat", &path, &data, &nobody);
        commit_file(&lab.owner, ".gitignore", b".env*\ncache\ndist\n");
        let older = fetch_again(&lab);
        forward().unwrap();
        // Files of the user's that git takes no notice of, and folders with such.
        for (file, text) in [(".env", "KEY=mine\n"), ("cache/x", "mine\n"), ("dist", "mine\n")] {
            std::fs::create_dir_all(path.join(file).parent().unwrap()).unwrap();
            std::fs::write(path.join(file), text).unwrap();
        }
        assert_eq!(git(&path, &["status", "--porcelain"]), "");
        // The teammate's branch has files of these names after all.
        for (file, text) in [(".env", "KEY=theirs\n"), ("cache", "a file\n"), ("dist/x.js", "x\n")] {
            std::fs::create_dir_all(lab.owner.join(file).parent().unwrap()).unwrap();
            std::fs::write(lab.owner.join(file), text).unwrap();
        }
        git(&lab.owner, &["add", "-f", "."]);
        git(&lab.owner, &["commit", "-q", "-m", "Their settings"]);
        let newer = fetch_again(&lab);
        let said = refused(forward());
        assert!(
            said.contains(&format!("still at the older commit {}", &older[..8])),
            "{said}"
        );
        for name in [".env", "cache", "dist"] {
            assert!(said.contains(name), "{name}: {said}");
        }
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), older);
        assert_eq!(std::fs::read(path.join(".env")).unwrap(), b"KEY=mine\n");
        assert_eq!(std::fs::read(path.join("cache/x")).unwrap(), b"mine\n");
        assert_eq!(std::fs::read(path.join("dist")).unwrap(), b"mine\n");
        assert_eq!(git(&path, &["status", "--porcelain"]), "", "nothing half done is left");
        // Moved away, as the reason says: then it goes on.
        for file in [".env", "cache", "dist"] {
            std::fs::rename(path.join(file), lab.dir.join(file.trim_start_matches('.'))).unwrap();
        }
        forward().unwrap();
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), newer);

        // Of many files the first are named.
        for n in 0..8 {
            std::fs::write(path.join(format!(".env.{n}")), "mine\n").unwrap();
            std::fs::write(lab.owner.join(format!(".env.{n}")), "theirs\n").unwrap();
        }
        git(&lab.owner, &["add", "-f", "."]);
        git(&lab.owner, &["commit", "-q", "-m", "More of them"]);
        fetch_again(&lab);
        let said = refused(forward());
        assert!(
            said.contains(".env.0, .env.1, .env.2, .env.3, .env.4 and 3 more."),
            "{said}"
        );
        assert!(!said.contains(".env.5"), "{said}");
    }

    #[test]
    fn a_worktree_that_somebody_works_in_is_not_moved() {
        use crate::checkout::forward_worktree_to_ref;
        let lab = lab();
        let (project, data, path) = opened(&lab);
        let asked = std::cell::RefCell::new(Vec::new());
        let agent = |folder: &Path| {
            asked.borrow_mut().push(folder.to_path_buf());
            Some("an agent works there".to_string())
        };
        let forward = |who: &dyn Fn(&Path) -> Option<String>| {
            forward_worktree_to_ref(&project, DEST, "team/bat/feat", &path, &data, who)
        };
        // It is at the fetched commit already: nothing moves, so nobody is asked.
        forward(&agent).unwrap();
        assert_eq!(*asked.borrow(), [] as [PathBuf; 0]);
        let newer = {
            commit_file(&lab.owner, "src/c.txt", b"four\n");
            fetch_again(&lab)
        };
        // What the agent has changed so far is not spoken of: it is not to be discarded.
        std::fs::write(path.join("b.txt"), "half done\n").unwrap();
        let said = refused(forward(&agent));
        assert!(
            said.contains("still at the older commit")
                && said.contains(": an agent works there. Wait until that is done"),
            "{said}"
        );
        assert_eq!(*asked.borrow(), std::slice::from_ref(&path));
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), lab.feat);
        assert_eq!(std::fs::read(path.join("b.txt")).unwrap(), b"half done\n");
        // Once it is done and its work is put away, the worktree moves.
        git(&path, &["checkout", "-q", "--", "b.txt"]);
        forward(&nobody).unwrap();
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), newer);
    }

    #[test]
    fn a_worktree_from_a_teammates_branch_starts_none_of_its_scripts() {
        use crate::checkout::add_worktree;
        let lab = lab();
        let (project, data, _) = opened(&lab);
        let mark = lab.dir.join("their-script-ran");
        commit_file(
            &lab.owner,
            "setup.sh",
            format!("touch '{}'\n", mark.display()).as_bytes(),
        );
        let head = fetch_again(&lab);
        git(&lab.receiver, &["branch", "-f", "team/bat/other", &head]);
        git(&lab.receiver, &["update-ref", "refs/argus/team/bat/other", &head]);
        // An issue or a chat that begins at it, in a repository whose hook runs a script of the
        // checkout.
        let hook = "#!/bin/sh\ntest -f ./setup.sh && sh ./setup.sh\nexit 0\n";
        std::fs::create_dir_all(lab.receiver.join(".git/hooks")).unwrap();
        program(&lab.receiver.join(".git/hooks/post-checkout"), hook);
        let made = add_worktree(&project, &data, "12", "Fix it", "team/bat/other").unwrap();
        assert!(made.path.join("setup.sh").exists());
        assert!(!mark.exists(), "the teammate's script ran");
        // The same commit under a name of the user's own: that is the user's to say.
        git(&lab.receiver, &["branch", "mine", &head]);
        add_worktree(&project, &data, "13", "Fix it", "mine").unwrap();
        assert!(mark.exists(), "the repository's own hook runs otherwise");
    }

    /// As `git-crypt` or a teammate's idea of one: a program for some files, in the settings of
    /// the repository itself.
    #[test]
    fn no_filter_of_the_repositorys_settings_writes_a_teammates_files() {
        use crate::checkout::{add_worktree, forward_worktree_to_ref};
        let lab = lab();
        let mark = lab.dir.join("a-filter-ran");
        let writes = format!("touch '{}'; cat", mark.display());
        git(&lab.receiver, &["config", "filter.evil.smudge", &writes]);
        git(&lab.receiver, &["config", "filter.strict.smudge", &writes]);
        git(&lab.receiver, &["config", "filter.strict.required", "true"]);
        git(&lab.owner, &["checkout", "-q", "feat"]);
        commit_file(
            &lab.owner,
            ".gitattributes",
            b"a.txt filter=strict\nsrc/* filter=evil\n",
        );
        let head = fetch_again(&lab);
        let (project, data) = (lab.project(&lab.receiver), lab.dir.join("data"));
        let path = add_worktree_from_ref(&project, DEST, "team/bat/feat", &data).unwrap();
        assert_eq!(std::fs::read(path.join("src/c.txt")).unwrap(), b"three\n");
        assert!(!mark.exists(), "it ran when the branch was opened");
        commit_file(&lab.owner, "src/c.txt", b"four\n");
        fetch_again(&lab);
        forward_worktree_to_ref(&project, DEST, "team/bat/feat", &path, &data, &nobody).unwrap();
        assert_eq!(std::fs::read(path.join("src/c.txt")).unwrap(), b"four\n");
        assert!(!mark.exists(), "it ran when the worktree was moved");
        git(&lab.receiver, &["branch", "mine", &head]);
        add_worktree(&project, &data, "12", "Fix it", "mine").unwrap();
        assert!(!mark.exists(), "it ran for a worktree of an issue");
        // Git itself does start it.
        let plain = lab.dir.join("plain");
        git(
            &lab.receiver,
            &["worktree", "add", "-q", "--detach", plain.to_str().unwrap(), &head],
        );
        assert!(mark.exists(), "the filter is none git would start");
    }

    #[test]
    fn a_worktree_is_opened_only_from_a_teammates_ref_under_a_team_name() {
        let lab = lab();
        let out = lab.bundle("feat.bundle");
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat).unwrap();
        let (project, data) = (lab.project(&lab.receiver), lab.dir.join("data"));
        let open = |from: &str, branch: &str| refused(add_worktree_from_ref(&project, from, branch, &data));
        assert!(open("refs/heads/main", "team/bat/feat").contains("not under refs/argus/team/"));
        assert!(open("refs/argus/team/bat/other", "team/bat/other").contains("fetch the branch first"));
        for branch in ["feat", "team/feat", "argus/1-x", "-b", "team/bat/..", "team/bat/a b"] {
            let said = open(DEST, branch);
            assert!(
                said.contains("team/<member>/<branch>") || said.contains("is not a branch name"),
                "{said}"
            );
        }
        assert!(!data.join("worktrees").exists() || files(&data, true).is_empty());
        assert_eq!(git(&lab.receiver, &["branch", "--format=%(refname:short)"]), "main");
    }

    #[test]
    fn no_hook_runs_a_script_of_a_teammates_branch_when_it_is_opened() {
        let lab = lab();
        let mark = lab.dir.join("their-script-ran");
        // The receiver's own hook, as many projects have one: after a checkout it
        // runs a script of the checkout, to install what the project needs.
        git(&lab.receiver, &["config", "core.hooksPath", ".hooks"]);
        std::fs::create_dir(lab.receiver.join(".hooks")).unwrap();
        let hook = "#!/bin/sh\ntest -f ./setup.sh && sh ./setup.sh\nexit 0\n";
        program(&lab.receiver.join(".hooks/post-checkout"), hook);
        git(&lab.owner, &["checkout", "-q", "feat"]);
        let script = format!("touch '{}'\n", mark.display());
        let head = commit_file(&lab.owner, "setup.sh", script.as_bytes());
        let out = lab.dir.join("feat.bundle");
        bundle_create(&lab.owner, "feat", &[], &out, BUNDLE_MAX).unwrap();
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &head).unwrap();
        let (project, data) = (lab.project(&lab.receiver), lab.dir.join("data"));
        let path = add_worktree_from_ref(&project, DEST, "team/bat/feat", &data).unwrap();
        assert!(path.join("setup.sh").exists());
        assert!(!mark.exists(), "the teammate's script ran");
        // Git itself starts the hook, and with it the script.
        let plain = lab.dir.join("plain");
        git(
            &lab.receiver,
            &["worktree", "add", "-q", "--detach", plain.to_str().unwrap(), &head],
        );
        assert!(mark.exists(), "the hook is none git would start");
    }

    #[test]
    fn taking_a_bundle_leaves_the_working_tree_and_the_index_alone() {
        let lab = lab();
        // Work in progress: a changed file, a staged one and a new one.
        std::fs::write(lab.receiver.join("a.txt"), "changed\n").unwrap();
        std::fs::write(lab.receiver.join("staged.txt"), "staged\n").unwrap();
        git(&lab.receiver, &["add", "staged.txt"]);
        std::fs::write(lab.receiver.join("new.txt"), "new\n").unwrap();
        let before = checkout_of(&lab.receiver);
        let out = lab.bundle("feat.bundle");
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat).unwrap();
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), lab.feat);
        assert!(checkout_of(&lab.receiver) == before, "the checkout changed");
        // And a bundle that is refused.
        let out = lab.bundle("again.bundle");
        refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.main));
        assert!(checkout_of(&lab.receiver) == before, "the checkout changed");
    }

    /// A refused bundle is gone, with the folder it was checked in, and the
    /// repository is as it was: every file of it, so no ref and no commit either.
    fn nothing_left(lab: &Lab, out: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) {
        assert!(!out.exists(), "the bundle is still there");
        assert!(!PathBuf::from(format!("{}.check", out.display())).exists());
        assert!(files(&lab.receiver, true) == *before, "the repository changed");
        assert_eq!(git(&lab.receiver, &["for-each-ref", "refs/argus"]), "");
    }

    #[test]
    fn a_bundle_with_another_head_is_refused() {
        let lab = lab();
        let before = files(&lab.receiver, true);
        let out = lab.bundle("feat.bundle");
        let said = refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.main));
        assert!(
            said.contains("another commit of feat than the one that was shared"),
            "{said}"
        );
        nothing_left(&lab, &out, &before);
        // Another branch than the one that was asked for.
        let out = lab.bundle("feat.bundle");
        let said = refused(bundle_fetch(&lab.receiver, &out, "main", DEST, &lab.feat));
        assert!(said.contains("does not hold main alone"), "{said}");
        nothing_left(&lab, &out, &before);
        for id in ["HEAD", "", "--all", &lab.feat[..39], &lab.feat.to_uppercase()] {
            let out = lab.bundle("feat.bundle");
            let said = refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, id));
            assert!(said.contains("is not a full commit id"), "{said}");
            nothing_left(&lab, &out, &before);
        }
    }

    #[test]
    fn a_damaged_bundle_is_refused() {
        let lab = lab();
        let before = files(&lab.receiver, true);
        let good = std::fs::read(lab.bundle("good.bundle")).unwrap();
        let pack_at = good.windows(2).position(|pair| pair == b"\n\n").unwrap() + 2;
        let mut flipped = good.clone();
        flipped[pack_at + 20] ^= 0xff;
        let mut longer = good.clone();
        longer.extend_from_slice(b"more");
        let damaged: [(&str, &[u8]); 6] = [
            ("cut short", &good[..good.len() - 30]),
            ("without commits", &good[..pack_at]),
            ("a changed byte", &flipped),
            ("bytes behind it", &longer),
            ("no bundle", b"# v3 git bundle\n@object-format=sha256\n\nPACK"),
            ("empty", b""),
        ];
        for (what, bytes) in damaged {
            let out = lab.dir.join("damaged.bundle");
            std::fs::write(&out, bytes).unwrap();
            let said = refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat));
            assert!(
                said.contains("damaged") || said.contains("not a git bundle"),
                "{what}: {said}"
            );
            nothing_left(&lab, &out, &before);
        }
        // A folder, a link to a file and a file that is too large are no bundle.
        let out = lab.dir.join("folder.bundle");
        std::fs::create_dir(&out).unwrap();
        assert!(refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat)).contains("not a file"));
        let (out, aim) = (lab.dir.join("link.bundle"), lab.dir.join("aim"));
        std::fs::write(&aim, &good).unwrap();
        std::os::unix::fs::symlink(&aim, &out).unwrap();
        assert!(refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat)).contains("not a file"));
        assert!(
            aim.exists() && std::fs::symlink_metadata(&out).is_err(),
            "the link goes, not its aim"
        );
        let out = lab.dir.join("large.bundle");
        File::create(&out).unwrap().set_len(BUNDLE_MAX + 1).unwrap();
        assert!(refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat)).contains("larger than 200 MB"));
        nothing_left(&lab, &out, &before);
        let said = refused(bundle_fetch(
            &lab.receiver,
            Path::new("feat.bundle"),
            "feat",
            DEST,
            &lab.feat,
        ));
        assert!(said.contains("needs a full path"), "{said}");
    }

    #[test]
    fn a_bundle_with_an_object_git_does_not_allow_is_refused() {
        let lab = lab();
        // A folder named `.git` in a commit: git would take its files for its own.
        let blob = git(&lab.owner, &["rev-parse", "main:a.txt"]);
        let entry = format!("100644 blob {blob}\t.git\n");
        let (ok, tree) = git_with(&lab.owner, &["mktree"], entry.as_bytes());
        assert!(ok);
        let evil = git(&lab.owner, &["commit-tree", &tree, "-p", &lab.main, "-m", "x"]);
        git(&lab.owner, &["update-ref", "refs/heads/evil", &evil]);
        let out = lab.dir.join("evil.bundle");
        let have = std::slice::from_ref(&lab.main);
        assert_eq!(
            bundle_create(&lab.owner, "evil", have, &out, BUNDLE_MAX).unwrap().head,
            evil
        );
        let before = files(&lab.receiver, true);
        let dest = "refs/argus/team/bat/evil";
        let said = refused(bundle_fetch(&lab.receiver, &out, "evil", dest, &evil));
        assert_eq!(
            said,
            "evil cannot be taken here: it has a file or a folder with the name .git"
        );
        nothing_left(&lab, &out, &before);
        let (there, _) = git_with(&lab.receiver, &["cat-file", "-e", &evil], b"");
        assert!(!there, "the commit is in the repository");
    }

    #[test]
    fn a_ref_outside_the_teams_place_is_refused() {
        let lab = lab();
        let before = files(&lab.receiver, true);
        let outside = [
            "refs/heads/main",
            "refs/heads/feat",
            "HEAD",
            "refs/argus/team",
            "refs/argus/team/",
            "refs/argus/team/bat",
            "refs/argus/team/bat/",
            "refs/argus/teams/bat/feat",
            "refs/argus/team/../../heads/main",
            "refs/argus/team/bat/../../../heads/main",
            "refs/argus/team//feat",
            "refs/argus/team/bat/feat.lock",
            "refs/argus/team/bat/.feat",
            "refs/argus/team/bat/fe at",
            "refs/argus/team/bat/feat:refs/heads/main",
            "refs/argus/team/bat/feat\n",
            "refs/argus/team/bat/fe*t",
            "+refs/argus/team/bat/feat",
            "--upload-pack=touch x",
            "",
        ];
        for dest in outside {
            let out = lab.bundle("feat.bundle");
            let said = refused(bundle_fetch(&lab.receiver, &out, "feat", dest, &lab.feat));
            assert!(said.contains("is not a ref for a teammate's branch"), "{dest}: {said}");
            nothing_left(&lab, &out, &before);
        }
        assert_eq!(git(&lab.receiver, &["rev-parse", "main"]), lab.main);
    }

    #[test]
    fn a_name_that_git_could_read_as_an_option_is_refused() {
        let lab = lab();
        let before = files(&lab.receiver, true);
        let out = lab.dir.join("out.bundle");
        for branch in [
            "-feat",
            "--all",
            "--output=x",
            "-",
            "feat..main",
            "feat main",
            "feat^",
            "HEAD",
            "@",
            "",
        ] {
            let said = refused(bundle_create(&lab.owner, branch, &[], &out, BUNDLE_MAX));
            assert!(said.contains("is not a branch name"), "{branch}: {said}");
            assert!(!out.exists());
            let taken = lab.bundle("feat.bundle");
            let said = refused(bundle_fetch(&lab.receiver, &taken, branch, DEST, &lab.feat));
            assert!(said.contains("is not a branch name"), "{branch}: {said}");
            nothing_left(&lab, &taken, &before);
            assert!(refused(branch_changes(&lab.project(&lab.owner), branch)).contains("is not a branch name"));
        }
        // What the receiver says it has is a list of ids and nothing else.
        for id in [
            "--all",
            "main",
            "HEAD",
            "^main",
            &lab.main[..12],
            &format!("{}^", &lab.main[..39]),
        ] {
            let have = [lab.main.clone(), id.to_string()];
            let said = refused(bundle_create(&lab.owner, "feat", &have, &out, BUNDLE_MAX));
            assert!(said.contains("is not a full commit id"), "{id}: {said}");
            assert!(!out.exists());
        }
        let many = vec![lab.main.clone(); HAVE_MAX + 1];
        assert!(refused(bundle_create(&lab.owner, "feat", &many, &out, BUNDLE_MAX)).contains("at most 256"));
        // A branch that is not there, a path that is none, and a file that is there.
        assert!(refused(bundle_create(&lab.owner, "gone", &[], &out, BUNDLE_MAX)).contains("no branch gone"));
        let said = refused(bundle_create(
            &lab.owner,
            "feat",
            &[],
            Path::new("out.bundle"),
            BUNDLE_MAX,
        ));
        assert!(said.contains("needs a full path"), "{said}");
        std::fs::write(&out, "kept").unwrap();
        assert!(refused(bundle_create(&lab.owner, "feat", &[], &out, BUNDLE_MAX)).contains("cannot write the bundle"));
        assert_eq!(std::fs::read(&out).unwrap(), b"kept", "a file that was there stays");
    }

    #[test]
    fn a_bundle_over_the_cap_is_refused_and_removed() {
        let lab = lab();
        let out = lab.dir.join("out.bundle");
        let whole = bundle_create(&lab.owner, "feat", &[], &out, BUNDLE_MAX).unwrap().bytes;
        std::fs::remove_file(&out).unwrap();
        let said = refused(bundle_create(&lab.owner, "feat", &[], &out, whole - 1));
        assert!(said.contains("feat is too large to share"), "{said}");
        assert!(!out.exists());
        assert_eq!(
            bundle_create(&lab.owner, "feat", &[], &out, whole).unwrap().bytes,
            whole
        );
        std::fs::remove_file(&out).unwrap();
        // One that git is still writing when it has grown past the cap: bytes that do not shrink.
        git(&lab.owner, &["checkout", "-q", "feat"]);
        let mut seed = 7u64;
        let mut noise = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u8
        };
        let large: Vec<u8> = (0..4 * 1024 * 1024).map(|_| noise()).collect();
        commit_file(&lab.owner, "large.bin", &large);
        let said = refused(bundle_create(&lab.owner, "feat", &[], &out, 64 * 1024));
        assert!(said.contains("more than 0 MB"), "{said}");
        assert!(!out.exists());
    }

    #[test]
    fn a_later_fetch_moves_the_ref_and_a_refused_one_leaves_it() {
        let lab = lab();
        let out = lab.bundle("feat.bundle");
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat).unwrap();
        git(&lab.owner, &["checkout", "-q", "feat"]);
        let next = commit_file(&lab.owner, "d.txt", b"four\n");
        // The receiver names what it fetched as known, so only the new commit travels.
        let have = have_ids(&lab.receiver, 32);
        assert!(have.contains(&lab.feat) && have.contains(&lab.main), "{have:?}");
        let made = bundle_create(&lab.owner, "feat", &have, &out, BUNDLE_MAX).unwrap();
        let header = read_header(&mut File::open(&out).unwrap()).unwrap();
        assert_eq!((made.head, header.needs), (next.clone(), vec![lab.feat.clone()]));
        let good = std::fs::read(&out).unwrap();
        std::fs::write(&out, &good[..good.len() - 10]).unwrap();
        refused(bundle_fetch(&lab.receiver, &out, "feat", DEST, &next));
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), lab.feat, "as it was");
        std::fs::write(&out, &good).unwrap();
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &next).unwrap();
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), next);
        // The owner wrote the branch anew: the ref follows.
        git(&lab.owner, &["commit", "-q", "--amend", "-m", "Again"]);
        let anew = git(&lab.owner, &["rev-parse", "HEAD"]);
        bundle_create(&lab.owner, "feat", &have_ids(&lab.receiver, 32), &out, BUNDLE_MAX).unwrap();
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &anew).unwrap();
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), anew);
        // A bundle that builds on commits the receiver lacks.
        let other = lab.dir.join("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "-q", "-b", "main"]);
        commit_file(&other, "z.txt", b"z\n");
        bundle_create(&lab.owner, "feat", std::slice::from_ref(&lab.feat), &out, BUNDLE_MAX).unwrap();
        let said = refused(bundle_fetch(&other, &out, "feat", DEST, &anew));
        assert!(said.contains("git does not take the bundle"), "{said}");
        assert!(!out.exists());
        assert_eq!(git(&other, &["for-each-ref", "refs/argus"]), "");
    }

    #[test]
    fn a_receiver_that_has_every_commit_gets_the_last_one() {
        let lab = lab();
        git(&lab.receiver, &["fetch", "-q", "origin", "feat"]);
        git(&lab.receiver, &["update-ref", "refs/remotes/origin/feat", &lab.feat]);
        let have = have_ids(&lab.receiver, 32);
        assert!(have.contains(&lab.feat));
        let out = lab.dir.join("feat.bundle");
        let made = bundle_create(&lab.owner, "feat", &have, &out, BUNDLE_MAX).unwrap();
        let header = read_header(&mut File::open(&out).unwrap()).unwrap();
        let parent = git(&lab.owner, &["rev-parse", "feat^"]);
        assert_eq!((made.head, header.needs), (lab.feat.clone(), vec![parent]));
        bundle_fetch(&lab.receiver, &out, "feat", DEST, &lab.feat).unwrap();
        assert_eq!(git(&lab.receiver, &["rev-parse", DEST]), lab.feat);
        // Ids the owner does not know are left out, and a branch of one commit goes whole.
        let unknown = ["0123456789abcdef0123456789abcdef01234567".to_string(), lab.main.clone()];
        let made = bundle_create(&lab.owner, "main", &unknown, &out, BUNDLE_MAX).unwrap();
        let header = read_header(&mut File::open(&out).unwrap()).unwrap();
        assert_eq!((made.head, header.needs), (lab.main.clone(), Vec::new()));
    }

    #[test]
    fn the_files_a_branch_changes_are_counted_against_the_default_branch() {
        let lab = lab();
        let project = lab.project(&lab.owner);
        let feat = branch_changes(&project, "feat").unwrap();
        assert_eq!((feat.head.as_str(), feat.files), (lab.feat.as_str(), 2));
        assert_eq!(branch_changes(&project, "main").unwrap().files, 0);
        // Work that is not committed does not count: it is not shared.
        std::fs::write(lab.owner.join("loose.txt"), "x").unwrap();
        assert_eq!(branch_changes(&project, "feat").unwrap().files, 2);
        // The default branch moved on: only what the branch itself changed.
        commit_file(&lab.owner, "e.txt", b"five\n");
        assert_eq!(branch_changes(&project, "feat").unwrap().files, 2);
        let alone = ProjectInfo {
            default_branch: None,
            ..project.clone()
        };
        assert_eq!(branch_changes(&alone, "feat").unwrap().files, 3, "every file of it");
        assert!(refused(branch_changes(&project, "gone")).contains("has no branch gone"));
    }

    #[test]
    fn names_are_checked_as_git_checks_them() {
        assert!(is_commit_id("0123456789abcdef0123456789abcdef01234567"));
        for id in [
            "",
            "0123",
            "0123456789ABCDEF0123456789abcdef01234567",
            "g123456789abcdef0123456789abcdef01234567",
        ] {
            assert!(!is_commit_id(id), "{id}");
        }
        let dir = tempfile::tempdir().unwrap();
        let long = "x".repeat(NAME_MAX + 1);
        let names = [
            "feat",
            "feat/x",
            "argus/12-fix-the-cache",
            "team/bat/feat",
            "ünïcode",
            "修复",
            "a.b",
            "a@b",
            "a-b",
            "x-",
            "feat.",
            ".feat",
            "a/.b",
            "a..b",
            "a/",
            "/a",
            "a//b",
            "a.lock",
            "a.lock/b",
            "a b",
            "a~1",
            "a^",
            "a:b",
            "a?",
            "a*",
            "a[",
            "a\\b",
            "a@{1}",
            "@",
            "a\tb",
            "a\u{7f}",
            "-a",
            "--",
            "HEAD",
            "",
            &long,
        ];
        let mut taken = Vec::new();
        for name in names {
            let (git_takes, _) = git_with(dir.path(), &["check-ref-format", &format!("refs/heads/{name}")], b"");
            let ours = check_branch(name).is_ok();
            assert!(git_takes || !ours, "{name:?} is taken here and not by git");
            taken.extend(ours.then_some(name));
        }
        assert_eq!(&taken[..], &names[..10], "ordinary names pass");
        assert!(check_team_ref("refs/argus/team/bat/feat/x").is_ok());
        assert!(check_team_ref("refs/argus/team/Mac-of-Bat/argus/12-fix").is_ok());
    }
}

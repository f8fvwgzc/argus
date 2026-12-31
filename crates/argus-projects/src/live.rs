//! What is changed in a worktree right now, for somebody who looks at it from another computer,
//! and the same between two commits.
//!
//! The list and the lines of a file are made as those of the review page (`review`). Taken out
//! is what must not leave this computer: values that the caller's `mask` hides, the files that
//! Argus would not commit either (`commit`), which come as a name with the reason, and where
//! the folder lies. Nothing is written into the repository: what is new goes into a folder of
//! objects beside it that is gone afterwards, and the index is a copy.
//!
//! A look that does not work out is an error. An empty list says that nothing is changed.

use crate::commit::{holds_key, looks_secret, stage_tracked, stage_wanted, HOLDS_KEY, SECRET_NAME};
use crate::git;
use crate::place::Place;
use crate::quiet::Quiet;
use crate::review::{
    commits_between, copy_index, files_between, generated_by_attribute, generated_by_name, parse_unified, temp_index,
    FileRow, DIFF, MAX_SNAPSHOT_FILES,
};
use crate::util::cut;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::stable_id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest one git call of a look may take.
const LIMIT: Duration = Duration::from_secs(match cfg!(test) {
    // Thousands of files, while other tests keep the computer busy.
    true => 60,
    false => 10,
});
/// Most bytes of a list or of a file's lines, as JSON.
const MAX_ANSWER: usize = 1_000_000;
/// The lines of a longer file are not shown.
const MAX_TEXT: u64 = 4 * 1024 * 1024;
/// Characters of a commit's first line.
const MAX_SUBJECT: usize = 300;
/// Bytes at the beginning of a file that say whether it is a text, as git looks at them.
const TEXT_BEGIN: usize = 8000;

/// What is changed, and a word that says which state of it this is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Live {
    /// Another one exactly when what the files say is another, or what they are compared with.
    pub stamp: String,
    pub review: Review,
}

/// Which files of a folder a look is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    /// New ones too: for a folder that was made for one piece of work, where all of it is for
    /// the others in the end.
    All,
    /// Those that git tracks. In a folder of a person's own lie other things as well, and not
    /// even their names are for somebody else.
    Tracked,
}

/// The changed files, in the JSON of `GET projects/<id>/review`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    /// The name of its folder. Between two commits it is empty.
    pub worktree: String,
    pub branch: Option<String>,
    /// The commit that the files are compared with.
    pub base: String,
    pub base_ref: Option<String>,
    /// The last commit.
    pub head: String,
    /// Never set here: of what is not committed only `stamp` speaks.
    pub snapshot: Option<String>,
    /// How many files have changes that no commit has.
    pub dirty: i64,
    pub commits: Vec<ReviewCommit>,
    pub files: Vec<ReviewFile>,
    /// How many files more are changed: the list is cut where the answer would get too large.
    pub more: usize,
}

/// A commit of a [`Review`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewCommit {
    pub sha: String,
    pub subject: String,
    /// Seconds since 1970.
    pub at: i64,
    pub agent: Option<String>,
}

/// A file of a [`Review`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewFile {
    pub path: String,
    pub old_path: Option<String>,
    /// The letter of `git diff --name-status`.
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
    pub generated: bool,
    /// It has no lines to show, as it is no text or as `not_shown` says.
    pub binary: bool,
    /// Why only its name is told, as the end of a sentence.
    pub not_shown: Option<String>,
}

/// The changed lines of one file, in the JSON of `GET projects/<id>/review/diff`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileDiff {
    pub path: String,
    /// There is more than is shown.
    pub truncated: bool,
    pub hunks: Vec<Hunk>,
    /// Why nothing of it is shown, as the end of a sentence.
    pub not_shown: Option<String>,
    /// Values in the file are hidden. A line where only such a value is another does not count
    /// as changed here, while the list counts it.
    pub masked: bool,
}

/// Changed lines of a [`FileDiff`] with some around them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

/// A line of a [`Hunk`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffLine {
    /// `ctx`, `add` or `del`.
    pub kind: String,
    /// Its number before and after the change, where it has one.
    pub old: Option<i64>,
    pub new: Option<i64>,
    pub text: String,
}

/// A folder for one look, which only this user can read and which is gone afterwards.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Result<Scratch> {
        let dir = temp_index().with_extension("look");
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir).context("cannot make a folder for the look")?;
        let scratch = Scratch(dir);
        make.create(scratch.0.join("objects"))
            .context("cannot make a folder for the look")?;
        Ok(scratch)
    }

    /// `git`, which writes new objects in here and reads those of its repository.
    pub(crate) fn lend(&self, git: Quiet) -> Result<Quiet> {
        let objects = git.text(&["rev-parse", "--path-format=absolute", "--git-path", "objects"])?;
        let git = git.with("GIT_OBJECT_DIRECTORY", self.0.join("objects"));
        Ok(git.with("GIT_ALTERNATE_OBJECT_DIRECTORIES", git::in_a_list(&objects)))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The commit that `name` stands for: an id, or the name of a branch or another ref.
fn commit_of(git: &Quiet, name: &str) -> Result<String> {
    let is_name = !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_control);
    let found = match is_name {
        true => git.output(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])?,
        false => bail!("a commit is missing to compare with"),
    };
    match String::from_utf8_lossy(&found.stdout).trim() {
        id if found.ok && !id.is_empty() => Ok(id.to_string()),
        _ => bail!("`{}` is no commit of this repository", cut(name, 80)),
    }
}

/// The files of a worktree as they are now, against the commit its work began at.
struct Now {
    git: Quiet,
    /// The top folder.
    dir: PathBuf,
    base: String,
    head: String,
    /// The files, but for those of `kept_back`: of them it has what the last commit has.
    tree: String,
    changed: usize,
    kept_back: Vec<(FileRow, String)>,
    _scratch: Scratch,
}

impl Now {
    fn of(repository: &Path, folder: &Path, base: &str, files: Files) -> Result<Now> {
        let place = Place::of(repository, folder)?;
        let git = Quiet::in_place(&place, LIMIT)?;
        let dir = place.folder;
        let head = commit_of(&git, "HEAD").map_err(|_| anyhow!("there is no commit in this folder yet"))?;
        // Where the branch has taken newer commits in, its own work begins after those.
        let start = commit_of(&git, base)?;
        let found = git.output(&["merge-base", &head, &start])?;
        let base = String::from_utf8_lossy(&found.stdout).trim().to_string();
        if !found.ok || base.is_empty() {
            bail!(
                "the work in this folder has no commit in common with `{}`",
                cut(&start, 12)
            );
        }
        let index = git.text(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
        let scratch = Scratch::new()?;
        let copy = scratch.0.join("index");
        if Path::new(&index).is_file() {
            copy_index(Path::new(&index), &copy).context("cannot read the index of this folder")?;
        }
        let git = scratch.lend(git)?.with("GIT_INDEX_FILE", copy);
        let staged = match files {
            Files::All => stage_wanted(&git, &dir, &head, MAX_SNAPSHOT_FILES, false)?,
            Files::Tracked => stage_tracked(&git, &dir, &head, MAX_SNAPSHOT_FILES)?,
        };
        let tree = git.text(&["write-tree"])?;
        Ok(Now {
            git,
            dir,
            base,
            head,
            tree,
            changed: staged.changed,
            kept_back: staged.left_out,
            _scratch: scratch,
        })
    }

    /// A file that is kept back counts by its name: what it says is not shown, and a stamp that
    /// changes with it would tell of it.
    fn stamp(&self) -> String {
        let kept_back = self.kept_back.iter();
        let names = kept_back.flat_map(|(row, _)| [row.status.as_str(), row.path.as_str()]);
        stable_id(
            &[&self.base, &self.tree]
                .into_iter()
                .map(String::as_str)
                .chain(names)
                .collect::<Vec<_>>(),
        )
    }
}

/// What is changed in the worktree `folder` since its work began at `base`: a commit, or a
/// branch that it was cut from. Work that is not committed is in it, of the `files` that are
/// asked for. `repository` is the main folder of the project: what the folder itself says of
/// where it belongs is not believed, and an error when it is something else than git wrote
/// there. `mask` takes what is secret out of a text; here it reads the first lines of the commits.
pub fn live(repository: &Path, folder: &Path, base: &str, files: Files, mask: &dyn Fn(&str) -> String) -> Result<Live> {
    let now = Now::of(repository, folder, base, files)?;
    let branch = now.git.output(&["symbolic-ref", "--short", "--quiet", "HEAD"])?;
    let branch = Some(String::from_utf8_lossy(&branch.stdout).trim().to_string()).filter(|name| !name.is_empty());
    let commits = commits(&now.git, &now.base, &now.head, branch.as_deref(), Some(&now.dir), mask)?;
    let (files, more) = listed(&now.git, &now.dir, &now.base, &now.tree, &now.kept_back, &commits)?;
    let review = Review {
        worktree: now.dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        branch,
        base: now.base.clone(),
        head: now.head.clone(),
        dirty: now.changed as i64,
        commits,
        files,
        more,
        ..Review::default()
    };
    Ok(Live {
        stamp: now.stamp(),
        review,
    })
}

/// The stamp of [`live`] alone, for somebody who has the rest already. It takes about half the
/// time.
pub fn stamp(repository: &Path, folder: &Path, base: &str, files: Files) -> Result<String> {
    Ok(Now::of(repository, folder, base, files)?.stamp())
}

/// The changed lines of the file `path` of [`live`]. `mask` reads the whole file, before and
/// after the change.
pub fn live_file(
    repository: &Path,
    folder: &Path,
    base: &str,
    files: Files,
    path: &str,
    mask: &dyn Fn(&str) -> String,
) -> Result<FileDiff> {
    let now = Now::of(repository, folder, base, files)?;
    if let Some((_, why)) = now.kept_back.iter().find(|(row, _)| row.path == path) {
        return Ok(not_shown(path, why));
    }
    lines(&now.git, &now.base, &now.tree, path, mask)
}

/// What the commit `to` of the repository at `root` has other than `from`, as [`live`] tells it.
pub fn between(root: &Path, from: &str, to: &str, mask: &dyn Fn(&str) -> String) -> Result<Live> {
    let git = Quiet::at(root, LIMIT)?;
    let (from, to) = (commit_of(&git, from)?, commit_of(&git, to)?);
    let tree = git.text(&["rev-parse", "--verify", &format!("{to}^{{tree}}")])?;
    let commits = commits(&git, &from, &to, None, None, mask)?;
    let (files, more) = listed(&git, root, &from, &to, &[], &commits)?;
    Ok(Live {
        stamp: stable_id(&[&from, &tree]),
        review: Review {
            base: from,
            head: to,
            commits,
            files,
            more,
            ..Review::default()
        },
    })
}

/// The changed lines of the file `path` of [`between`].
pub fn between_file(root: &Path, from: &str, to: &str, path: &str, mask: &dyn Fn(&str) -> String) -> Result<FileDiff> {
    let git = Quiet::at(root, LIMIT)?;
    let (from, to) = (commit_of(&git, from)?, commit_of(&git, to)?);
    // For the texts without what is masked.
    let scratch = Scratch::new()?;
    lines(&scratch.lend(git)?, &from, &to, path, mask)
}

fn commits(
    git: &Quiet,
    base: &str,
    head: &str,
    branch: Option<&str>,
    folder: Option<&Path>,
    mask: &dyn Fn(&str) -> String,
) -> Result<Vec<ReviewCommit>> {
    let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
    let found = commits_between(&|args| git.run(args), base, head, branch, folder.as_deref())?;
    let mut commits: Vec<ReviewCommit> = serde_json::from_value(Value::Array(found))?;
    for commit in &mut commits {
        commit.subject = cut(&mask(&commit.subject), MAX_SUBJECT);
    }
    Ok(commits)
}

/// How many bytes `value` takes in the answer.
fn size_of(value: &impl Serialize) -> usize {
    serde_json::to_string(value).map_or(0, |json| json.len() + 1)
}

/// The changed files by their paths, and how many more there are. `commits` go into the same
/// answer.
fn listed(
    git: &Quiet,
    dir: &Path,
    base: &str,
    target: &str,
    kept_back: &[(FileRow, String)],
    commits: &[ReviewCommit],
) -> Result<(Vec<ReviewFile>, usize)> {
    let mut rows = files_between(&|args| git.run(args), base, target)?;
    rows.retain(|row| kept_back.iter().all(|(one, _)| one.path != row.path));
    let secret = |row: &FileRow| looks_secret(&row.path) || row.old_path.as_deref().is_some_and(looks_secret);
    let rows = rows.into_iter().map(|row| {
        let why = secret(&row).then(|| SECRET_NAME.to_string());
        (row, why)
    });
    let kept_back = kept_back.iter().map(|(row, why)| (row.clone(), Some(why.clone())));
    let mut rows: Vec<(FileRow, Option<String>)> = rows.chain(kept_back).collect();
    rows.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    let paths: Vec<&str> = rows.iter().map(|(row, _)| row.path.as_str()).collect();
    let by_attribute = generated_by_attribute(dir, &paths, &git.variables());
    let mut left = MAX_ANSWER - size_of(&commits).min(MAX_ANSWER);
    let mut files = Vec::new();
    let all = rows.len();
    for (row, not_shown) in rows {
        let counts = |n: i64| if not_shown.is_some() { 0 } else { n };
        let file = ReviewFile {
            generated: generated_by_name(&row.path) || by_attribute.contains(&row.path),
            additions: counts(row.additions),
            deletions: counts(row.deletions),
            binary: row.binary || not_shown.is_some(),
            path: row.path,
            old_path: row.old_path,
            status: row.status,
            not_shown,
        };
        let size = size_of(&file);
        if size > left {
            break;
        }
        left -= size;
        files.push(file);
    }
    let more = all - files.len();
    Ok((files, more))
}

fn not_shown(path: &str, why: &str) -> FileDiff {
    FileDiff {
        path: path.to_string(),
        not_shown: Some(why.to_string()),
        ..FileDiff::default()
    }
}

/// The two sides of a changed file, each with its mode and its id.
struct Sides {
    old: (String, String),
    new: (String, String),
    old_path: Option<String>,
    path: String,
}

/// The one of the changed files that `path` names, now or before it was renamed.
fn sides(git: &Quiet, base: &str, target: &str, path: &str) -> Result<Option<Sides>> {
    let listed = git.run(&[&DIFF[..], &["--raw", "-z", "--no-abbrev", base, target]].concat())?;
    let listed = String::from_utf8_lossy(&listed).into_owned();
    let mut fields = listed.split('\0').filter(|field| !field.is_empty());
    let mut before = None;
    // `:<mode> <mode> <id> <id> <letter>`, then a path, or two of a renamed file.
    while let (Some(what), Some(first)) = (fields.next(), fields.next()) {
        let what: Vec<&str> = what.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old, new, letter] = what[..] else {
            bail!("git lists the changed files in a way that Argus does not know");
        };
        let second = letter
            .starts_with(['R', 'C'])
            .then(|| fields.next().unwrap_or_default());
        let found = Sides {
            old: (old_mode.to_string(), old.to_string()),
            new: (new_mode.to_string(), new.to_string()),
            old_path: second.map(|_| first.to_string()),
            path: second.unwrap_or(first).to_string(),
        };
        if found.path == path {
            return Ok(Some(found));
        }
        if found.old_path.as_deref() == Some(path) {
            before = Some(found);
        }
    }
    Ok(before)
}

/// The changed lines of the file `path`. `git` writes its objects where they are gone
/// afterwards.
pub(crate) fn lines(
    git: &Quiet,
    base: &str,
    target: &str,
    path: &str,
    mask: &dyn Fn(&str) -> String,
) -> Result<FileDiff> {
    let Some(sides) = sides(git, base, target, path)? else {
        bail!("`{}` is not one of the changed files", cut(path, 200));
    };
    let mut diff = FileDiff {
        path: sides.path.clone(),
        ..FileDiff::default()
    };
    if looks_secret(&sides.path) || sides.old_path.as_deref().is_some_and(looks_secret) {
        return Ok(not_shown(&sides.path, SECRET_NAME));
    }
    let mut texts = Vec::new();
    for (mode, id) in [&sides.old, &sides.new] {
        if id.bytes().all(|b| b == b'0') {
            texts.push(Vec::new());
            continue;
        }
        // Of a repository in the folder git knows only a commit.
        if mode == "160000" {
            return Ok(diff);
        }
        let size: u64 = git.text(&["cat-file", "-s", id])?.parse().context("git gave no size")?;
        if size > MAX_TEXT {
            diff.truncated = true;
            return Ok(diff);
        }
        texts.push(git.run(&["cat-file", "blob", id])?);
    }
    let paths = [sides.old_path.as_deref().unwrap_or(&sides.path), &sides.path];
    if texts.iter().zip(paths).any(|(text, path)| holds_key(path, text)) {
        return Ok(not_shown(&sides.path, HOLDS_KEY));
    }
    if texts.iter().any(|text| text.iter().take(TEXT_BEGIN).any(|b| *b == 0)) {
        return Ok(diff);
    }
    // The whole text of each side is masked before lines are compared: of a few lines alone
    // nobody can tell that they are in the middle of a key.
    let mut ids = Vec::new();
    for text in &texts {
        let text = String::from_utf8_lossy(text);
        let shown = mask(&text);
        diff.masked |= shown != text;
        let id = git.fed(&["hash-object", "-w", "--stdin"], shown.as_bytes())?;
        ids.push(String::from_utf8_lossy(&id).trim().to_string());
    }
    let said = git.run(&[&DIFF[..], &["-U3", &ids[0], &ids[1]]].concat())?;
    let (hunks, truncated) = parse_unified(&String::from_utf8_lossy(&said));
    diff.truncated = truncated;
    let mut left = MAX_ANSWER;
    for mut hunk in serde_json::from_value::<Vec<Hunk>>(Value::Array(hunks))? {
        let all = hunk.lines.len();
        let fits = hunk.lines.iter().take_while(|line| {
            let size = size_of(line);
            left = left.saturating_sub(size);
            left > 0
        });
        let fits = fits.count();
        hunk.lines.truncate(fits);
        diff.hunks.push(hunk);
        if fits < all {
            diff.truncated = true;
            break;
        }
    }
    Ok(diff)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::process::Command;

    /// A repository with one commit on `main`, and a worktree `fix` that begins there.
    struct Place {
        repo: PathBuf,
        tree: PathBuf,
        start: String,
        dir: tempfile::TempDir,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let me = ["-c", "user.name=Saraa", "-c", "user.email=saraa@example.com"];
        let out = Command::new("git")
            .args(me)
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
            .trim_end()
            .to_string();
        assert!(out.status.success(), "git {args:?}: {said}");
        said
    }

    fn write(at: &Path, text: impl AsRef<[u8]>) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    fn place(files: &[(&str, &str)]) -> Place {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // A colon would end a path in a list of folders.
        let (repo, tree) = (root.join("cart: demo"), root.join("fix"));
        git(&root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        for (file, text) in files {
            write(&repo.join(file), text);
        }
        git(&repo, &["add", "-f", "."]);
        git(&repo, &["commit", "-q", "-m", "First"]);
        git(&repo, &["worktree", "add", "-q", "-b", "fix", tree.to_str().unwrap()]);
        crate::git::copies::watch(&tree);
        Place {
            start: git(&repo, &["rev-parse", "HEAD"]),
            repo,
            tree,
            dir,
        }
    }

    impl Place {
        fn write(&self, file: &str, text: impl AsRef<[u8]>) {
            write(&self.tree.join(file), text);
        }

        fn commit(&self, message: &str) -> String {
            git(&self.tree, &["add", "-A"]);
            git(&self.tree, &["commit", "-q", "-m", message]);
            git(&self.tree, &["rev-parse", "HEAD"])
        }

        fn live(&self) -> Live {
            live(&self.repo, &self.tree, "main", Files::All, &plain).unwrap()
        }

        fn file(&self, path: &str) -> FileDiff {
            live_file(&self.repo, &self.tree, "main", Files::All, path, &plain).unwrap()
        }

        /// Every file of the repository's git folder with its bytes, but for its logs.
        fn stored(&self) -> Vec<(PathBuf, Vec<u8>)> {
            let mut found = Vec::new();
            let mut folders = vec![self.repo.join(".git")];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(folder).unwrap().flatten() {
                    match entry.path() {
                        path if path.is_dir() => folders.push(path),
                        path => found.push((path.clone(), std::fs::read(path).unwrap())),
                    }
                }
            }
            found.sort();
            found
        }
    }

    fn plain(text: &str) -> String {
        text.to_string()
    }

    fn names(review: &Review) -> Vec<(&str, &str)> {
        let files = review.files.iter();
        files.map(|file| (file.status.as_str(), file.path.as_str())).collect()
    }

    fn texts(diff: &FileDiff) -> Vec<String> {
        let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
        lines
            .map(|line| match line.kind.as_str() {
                "add" => format!("+{}", line.text),
                "del" => format!("-{}", line.text),
                _ => format!(" {}", line.text),
            })
            .collect()
    }

    #[test]
    fn a_worktree_is_told_as_the_review_page_tells_it_and_nothing_is_written() {
        let p = place(&[
            ("a.txt", "one\ntwo\nthree\n"),
            ("gone.txt", "x\n"),
            ("old name.txt", "1\n2\n3\n4\n5\n"),
            (".gitattributes", "gen/* linguist-generated\n"),
        ]);
        p.write("done.txt", "done\n");
        p.commit("Add done\n\nCo-authored-by: Codex <codex@openai.com>");
        p.write("a.txt", "one\n2\nthree\nfour\n");
        p.write("app/[id]/page.tsx", "id\n");
        p.write("app/i/page.tsx", "i\n");
        p.write("gen/x.txt", "made\n");
        p.write("logo.png", b"\x89PNG\0\0");
        std::fs::remove_file(p.tree.join("gone.txt")).unwrap();
        std::fs::rename(p.tree.join("old name.txt"), p.tree.join("new ü name.txt")).unwrap();
        git(&p.tree, &["add", "app/i/page.tsx"]);
        let before = p.stored();
        let now = p.live();
        crate::git::copies::forget();
        let review = crate::review::prepare(&p.tree, Some("main")).unwrap();
        let mut expected = review.json();
        expected["worktree"] = json!("fix");
        expected["base_ref"] = Value::Null;
        expected["snapshot"] = Value::Null;
        let mut said = serde_json::to_value(&now.review).unwrap();
        assert_eq!(said.as_object_mut().unwrap().remove("more"), Some(json!(0)));
        for file in said["files"].as_array_mut().unwrap() {
            assert_eq!(file.as_object_mut().unwrap().remove("not_shown"), Some(Value::Null));
        }
        assert_eq!(said, expected);
        let listed = [
            ("M", "a.txt"),
            ("A", "app/[id]/page.tsx"),
            ("A", "app/i/page.tsx"),
            ("A", "done.txt"),
            ("A", "gen/x.txt"),
            ("D", "gone.txt"),
            ("A", "logo.png"),
            ("R", "new ü name.txt"),
        ];
        assert_eq!(names(&now.review), listed);
        for file in &review.files {
            let mut said = serde_json::to_value(p.file(&file.path)).unwrap();
            let added = [
                said.as_object_mut().unwrap().remove("not_shown"),
                said.as_object_mut().unwrap().remove("masked"),
            ];
            assert_eq!(added, [Some(Value::Null), Some(json!(false))]);
            let expected = crate::review::diff(&p.tree, &review, file).unwrap();
            assert_eq!(said, expected, "{}", file.path);
        }
        assert_eq!(texts(&p.file("a.txt")), [" one", "-two", "+2", " three", "+four"]);
        assert_eq!(texts(&p.file("app/[id]/page.tsx")), ["+id"]);
        assert_eq!(
            p.file("old name.txt").path,
            "new ü name.txt",
            "asked for by its old name"
        );

        // `prepare` has written its objects into the repository meanwhile. A look does not.
        let stored = p.stored();
        assert_ne!(stored, before);
        p.write("a.txt", "one\n2\nthree\nfour\nfive\n");
        let (list, one) = (p.live(), p.file("a.txt"));
        assert_eq!(texts(&one).last().unwrap(), "+five");
        assert_eq!(list.review.files[0].additions, 3);
        assert_eq!(p.stored(), stored, "the repository or an index has changed");

        // The way back is the same.
        let sent = serde_json::to_string(&list).unwrap();
        assert_eq!(serde_json::from_str::<Live>(&sent).unwrap(), list);
        let from_before: Review = serde_json::from_value(review.json()).unwrap();
        assert_eq!(from_before.files.len(), listed.len());
        assert!(
            !sent.contains(p.dir.path().to_str().unwrap()),
            "where the folder lies is nobody's business"
        );
    }

    #[test]
    fn of_a_persons_own_folder_only_what_git_tracks_is_shown() {
        let p = place(&[("a.txt", "one\n"), (".env", "KEY=1\n")]);
        p.write("a.txt", "two\n");
        p.write(".env", "KEY=2\n");
        p.write("added.txt", "x\n");
        git(&p.tree, &["add", "added.txt"]);
        p.write("diary.txt", "private\n");
        let own = || live(&p.repo, &p.tree, "main", Files::Tracked, &plain).unwrap();
        let now = own();
        assert_eq!(names(&now.review), [("M", ".env"), ("M", "a.txt"), ("A", "added.txt")]);
        assert_eq!(now.review.dirty, 3);
        assert_eq!(now.review.files[0].not_shown.as_deref(), Some(SECRET_NAME));
        let diary = live_file(&p.repo, &p.tree, "main", Files::Tracked, "diary.txt", &plain);
        assert!(!format!("{diary:?}").contains("private"), "{diary:?}");
        assert_eq!(texts(&p.file("diary.txt")), ["+private"], "in a copy of a branch it is");
        p.write("another.txt", "y\n");
        assert_eq!(own().stamp, now.stamp, "nothing tells of a new file");
        assert_eq!(stamp(&p.repo, &p.tree, "main", Files::Tracked).unwrap(), now.stamp);
    }

    #[test]
    fn a_stamp_changes_with_what_is_shown_and_only_then() {
        let p = place(&[("a.txt", "one\n"), (".env", "KEY=1\n")]);
        let clean = p.live().stamp;
        assert_eq!(stamp(&p.repo, &p.tree, "main", Files::All).unwrap(), clean);
        p.write("a.txt", "two\n");
        let second = p.live().stamp;
        assert_ne!(second, clean);
        assert_eq!(stamp(&p.repo, &p.tree, "main", Files::All).unwrap(), second);
        // The same length, a moment later.
        p.write("a.txt", "six\n");
        let third = p.live().stamp;
        assert!(third != second && third != clean);
        p.write("a.txt", "two\n");
        assert_eq!(p.live().stamp, second);
        // Staged or committed, it is the same text.
        git(&p.tree, &["add", "."]);
        assert_eq!(p.live().stamp, second);
        let head = p.commit("Second");
        assert_eq!(p.live().stamp, second);
        assert_eq!(between(&p.repo, "main", &head, &plain).unwrap().review.files.len(), 1);
        // A file that is not shown counts by its name.
        p.write(".env", "KEY=2\n");
        let with_env = p.live().stamp;
        assert_ne!(with_env, second);
        p.write(".env", "KEY=3\n");
        assert_eq!(p.live().stamp, with_env);
        p.write("new.pem", "x\n");
        assert_ne!(p.live().stamp, with_env);
        std::fs::remove_file(p.tree.join("new.pem")).unwrap();
        git(&p.tree, &["checkout", "-q", "--", ".env"]);
        assert_eq!(p.live().stamp, second);
        // The branch goes on from a newer state of the other one: only its own work counts.
        write(&p.repo.join("more.txt"), "more\n");
        git(&p.repo, &["add", "."]);
        git(&p.repo, &["commit", "-q", "-m", "More"]);
        assert_eq!(p.live().stamp, second);
        git(&p.tree, &["merge", "-q", "--no-edit", "main"]);
        let merged = p.live();
        assert_ne!(merged.stamp, second);
        assert_eq!(names(&merged.review), [("M", "a.txt")]);
        // From where the branch began, the work of the other one is in it too.
        let all = live(&p.repo, &p.tree, &p.start, Files::All, &plain).unwrap();
        assert_eq!(names(&all.review), [("M", "a.txt"), ("A", "more.txt")]);
        git(&p.tree, &["reset", "-q", "--hard", "main"]);
        let nothing = p.live();
        assert_eq!((nothing.review.files, nothing.review.dirty), (vec![], 0));
    }

    #[test]
    fn a_secret_file_comes_as_a_name_with_the_reason() {
        let p = place(&[
            ("a.txt", "one\n"),
            (".env", "KEY=1\n"),
            ("prod.key", "secret 1\nsecret 2\nsecret 3\n"),
        ]);
        p.write("credentials.json", "{ \"password\": \"hunter2\" }\n");
        p.write(
            "account.json",
            r#"{"type": "service_account", "private_key": "hunter2"}"#,
        );
        p.write("a.txt", "two\n");
        let head = p.commit("Two, for hunter2");
        p.write(".env", "KEY=hunter2\n");
        p.write("web/.env.local", "KEY=hunter2\n");
        p.write("deploy", "-----BEGIN PRIVATE KEY-----\nhunter2\n");
        p.write("big.bin", vec![b'x'; (10 << 20) + 1]);
        git(&p.tree, &["mv", "prod.key", "harmless.txt"]);
        // An agent has staged one.
        git(&p.tree, &["add", "web/.env.local"]);
        let mask = |text: &str| text.replace("hunter2", "<hidden>");
        let now = live(&p.repo, &p.tree, "main", Files::All, &mask).unwrap();
        let (name, key) = (Some(SECRET_NAME), Some(HOLDS_KEY));
        let told = now.review.files.iter().map(|file| {
            assert_eq!(file.not_shown.is_some(), file.binary, "{file:?}");
            assert!(
                file.not_shown.is_none() || file.additions + file.deletions == 0,
                "{file:?}"
            );
            (file.path.as_str(), file.status.as_str(), file.not_shown.as_deref())
        });
        let expected = [
            (".env", "M", name),
            ("a.txt", "M", None),
            ("account.json", "A", None),
            ("big.bin", "A", Some("it is larger than 10 MB")),
            ("credentials.json", "A", name),
            ("deploy", "A", key),
            ("harmless.txt", "R", name),
            ("web/.env.local", "A", name),
        ];
        assert_eq!(told.collect::<Vec<_>>(), expected);
        assert_eq!(now.review.commits[0].subject, "Two, for <hidden>");
        for (file, _, why) in expected {
            let diff = live_file(&p.repo, &p.tree, "main", Files::All, file, &mask).unwrap();
            // What a file of the last commit says is known when it is asked for.
            let why = if file == "account.json" { key } else { why };
            assert_eq!(
                (diff.not_shown.as_deref(), diff.hunks.is_empty()),
                (why, why.is_some()),
                "{file}"
            );
        }
        // The same of a commit.
        let then = between(&p.repo, "main", &head, &mask).unwrap();
        let told = then
            .review
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.not_shown.as_deref()));
        let expected = [("a.txt", None), ("account.json", None), ("credentials.json", name)];
        assert_eq!(told.collect::<Vec<_>>(), expected);
        for file in ["account.json", "credentials.json"] {
            let diff = between_file(&p.repo, "main", &head, file, &mask).unwrap();
            assert!(diff.not_shown.is_some() && diff.hunks.is_empty(), "{diff:?}");
        }
        let all = serde_json::to_string(&(&now, &then)).unwrap();
        assert!(!all.contains("hunter2"));
    }

    #[test]
    fn a_file_of_another_place_is_not_shown() {
        use std::os::unix::fs::symlink;
        let p = place(&[("a.txt", "one\n"), ("docs/plan.md", "ours\n")]);
        let elsewhere = p.dir.path().join("elsewhere");
        for file in ["plan.md", "new.md"] {
            write(&elsewhere.join(file), "Nobody may know.\n");
        }
        // A folder of the branch is a link to another one now.
        std::fs::remove_dir_all(p.tree.join("docs")).unwrap();
        symlink(&elsewhere, p.tree.join("docs")).unwrap();
        symlink(elsewhere.join("new.md"), p.tree.join("notes.md")).unwrap();
        p.write("a.txt", "two\n");
        let now = p.live();
        let told = now.review.files.iter();
        let told: Vec<_> = told
            .map(|file| (file.path.as_str(), file.status.as_str(), file.not_shown.is_some()))
            .collect();
        let expected = [
            ("a.txt", "M", false),
            ("docs", "A", true),
            ("docs/plan.md", "D", false),
            ("notes.md", "A", true),
        ];
        assert_eq!(told, expected);
        let full = elsewhere.join("new.md");
        for path in [
            "docs",
            "docs/plan.md",
            "docs/new.md",
            "notes.md",
            "../elsewhere/new.md",
            full.to_str().unwrap(),
        ] {
            let said = match live_file(&p.repo, &p.tree, "main", Files::All, path, &plain) {
                Ok(diff) => serde_json::to_string(&(&diff.not_shown, texts(&diff))).unwrap(),
                Err(why) => format!("{why:#}"),
            };
            assert!(!said.contains("Nobody may know"), "{path}: {said}");
            assert!(!said.replace(path, "").contains("elsewhere"), "{path}: {said}");
        }
        assert!(!serde_json::to_string(&now).unwrap().contains("elsewhere"));
    }

    #[test]
    fn a_text_is_masked_as_a_whole_before_its_lines_are_compared() {
        let key = |line: &str| format!("start\n-----BEGIN KEY-----\n1\n2\n3\n4\n5\n{line}\n-----END KEY-----\nend\n");
        let p = place(&[("keys.txt", &key("old")), ("cfg.ini", "name = a\npassword = one\n")]);
        p.write("keys.txt", key("new") + "more\n");
        p.write("cfg.ini", "name = b\npassword = two\n");
        let seen = RefCell::new(Vec::new());
        // It knows the lines of a key by the one above them.
        let mask = |text: &str| {
            seen.borrow_mut().push(text.to_string());
            let mut inside = false;
            let lines = text.lines().map(|line| {
                inside = line.contains("BEGIN") || inside && !line.contains("END");
                match line {
                    line if inside && !line.contains("BEGIN") => "<hidden>",
                    line if line.starts_with("password") => "password = <hidden>",
                    line => line,
                }
            });
            lines.map(|line| format!("{line}\n")).collect()
        };
        let diff = live_file(&p.repo, &p.tree, "main", Files::All, "keys.txt", &mask).unwrap();
        assert_eq!(texts(&diff), [" <hidden>", " -----END KEY-----", " end", "+more"]);
        assert_eq!(*seen.borrow(), [key("old"), key("new") + "more\n"]);
        assert!(diff.masked);
        // The line with the value is another, and nobody hears more of it than that.
        let diff = live_file(&p.repo, &p.tree, "main", Files::All, "cfg.ini", &mask).unwrap();
        assert_eq!(texts(&diff), ["-name = a", "+name = b", " password = <hidden>"]);
        let list = live(&p.repo, &p.tree, "main", Files::All, &mask).unwrap();
        assert_eq!((list.review.files[0].additions, list.review.files[0].deletions), (2, 2));
        assert!(!p.file("cfg.ini").masked, "nothing was masked here");
    }

    #[test]
    fn an_answer_is_cut_at_a_megabyte_and_says_so() {
        let p = place(&[("a.txt", "one\n")]);
        // Characters that take more room in JSON than in the file.
        let line = "\"\t".repeat(200);
        p.write("long.txt", format!("{line}\n").repeat(3000));
        let diff = p.file("long.txt");
        let size = serde_json::to_string(&diff).unwrap().len();
        assert!(diff.truncated && size < 1_050_000 && size > 900_000, "{size}");
        assert_eq!(diff.hunks[0].lines[0].text, line);
        p.write("longer.txt", vec![b'x'; (4 << 20) + 1]);
        let diff = p.file("longer.txt");
        assert!(diff.truncated && diff.hunks.is_empty() && diff.not_shown.is_none());

        let folder = "folder-with-a-long-name/".repeat(9);
        for n in 0..4000 {
            p.write(&format!("{folder}{n:04}.txt"), "x\n");
        }
        let now = p.live();
        let size = serde_json::to_string(&now).unwrap().len();
        assert!(size < 1_050_000 && size > 900_000, "{size}");
        assert_eq!(now.review.files.len() + now.review.more, 4002);
        assert!(now.review.more > 100, "{}", now.review.more);
        assert_eq!(now.review.dirty, 4002);
        // The rest is there when somebody asks for it by name.
        assert_eq!(texts(&p.file(&format!("{folder}3999.txt"))), ["+x"]);
        for n in 4000..5000 {
            p.write(&format!("{folder}{n:04}.txt"), "x\n");
        }
        let why = live(&p.repo, &p.tree, "main", Files::All, &plain)
            .unwrap_err()
            .to_string();
        assert_eq!(why, "5002 files are changed here, and Argus looks at no more than 5000");
    }

    #[test]
    fn a_look_that_does_not_work_out_is_an_error() {
        let p = place(&[("a.txt", "one\n")]);
        p.write("a.txt", "two\n");
        let why =
            |folder: &Path, base: &str| format!("{:#}", live(&p.repo, folder, base, Files::All, &plain).unwrap_err());
        for folder in [p.dir.path(), &p.dir.path().join("nowhere"), &p.repo.join("..")] {
            assert!(why(folder, "main").contains("is not a worktree of this repository"));
        }
        let none = live(p.dir.path(), &p.tree, "main", Files::All, &plain).unwrap_err();
        assert!(none.to_string().contains("is no git repository"), "{none}");
        assert_eq!(why(&p.tree, "nothing"), "`nothing` is no commit of this repository");
        for bad in ["", "-x", "--output=/tmp/x", "a\nb"] {
            assert_eq!(why(&p.tree, bad), "a commit is missing to compare with");
        }
        git(&p.repo, &["switch", "-q", "--orphan", "alone"]);
        assert_eq!(why(&p.repo, "main"), "there is no commit in this folder yet");
        git(&p.repo, &["commit", "-q", "--allow-empty", "-m", "Alone"]);
        assert!(
            why(&p.repo, "main").contains("no commit in common"),
            "{}",
            why(&p.repo, "main")
        );
        let why = |path: &str| {
            live_file(&p.repo, &p.tree, "main", Files::All, path, &plain)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(why("b.txt"), "`b.txt` is not one of the changed files");
        assert_eq!(why("../a.txt"), "`../a.txt` is not one of the changed files");
        // Something is wrong with the index, or with what the commit says.
        let index = PathBuf::from(git(&p.tree, &["rev-parse", "--absolute-git-dir"])).join("index");
        let was = p.dir.path().join("index");
        copy_index(&index, &was).unwrap();
        std::fs::write(&index, "no index").unwrap();
        assert!(live(&p.repo, &p.tree, "main", Files::All, &plain).is_err());
        copy_index(&was, &index).unwrap();
        assert_eq!(p.live().review.files.len(), 1);
        let id = git(&p.repo, &["rev-parse", "main:a.txt"]);
        std::fs::remove_file(p.repo.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
        assert!(live(&p.repo, &p.tree, "main", Files::All, &plain).is_err());
        assert!(live_file(&p.repo, &p.tree, "main", Files::All, "a.txt", &plain).is_err());
        // Nothing of all this is left behind.
        let ours = format!("argus-review-{}-", std::process::id());
        let left = std::fs::read_dir(argus_core::process::scratch_dir()).unwrap().flatten();
        let mut left = left.filter(|entry| entry.file_name().to_string_lossy().starts_with(&ours));
        let old = std::time::Duration::from_secs(120);
        assert!(left.all(|entry| entry
            .metadata()
            .is_ok_and(|m| m.modified().unwrap().elapsed().unwrap() < old)));
    }

    #[test]
    fn two_commits_are_compared_in_a_repository_without_files() {
        let p = place(&[("a.txt", "one\n"), ("b.txt", "1\n2\n3\n4\n"), ("link", "x")]);
        p.write("a.txt", "two\n");
        git(&p.tree, &["mv", "b.txt", "c.txt"]);
        p.commit("Move b");
        let head = p.commit_empty("Nothing\n\nCo-authored-by: Claude <noreply@anthropic.com>");
        let bare = p.dir.path().join("bare.git");
        git(
            &p.repo,
            &[
                "clone",
                "-q",
                "--bare",
                p.repo.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let seen = between(&bare, "main", "fix", &plain).unwrap();
        assert_eq!(names(&seen.review), [("M", "a.txt"), ("R", "c.txt")]);
        assert_eq!(
            (seen.review.base.as_str(), seen.review.head.as_str()),
            (&*p.start, &*head)
        );
        assert_eq!((seen.review.worktree.as_str(), &seen.review.branch), ("", &None));
        let commits = seen.review.commits.iter();
        let commits: Vec<_> = commits.map(|c| (c.subject.as_str(), c.agent.as_deref())).collect();
        assert_eq!(commits, [("Nothing", Some("claude")), ("Move b", None)]);
        // By its names or by its ids, and with another commit that changes no file.
        assert_eq!(
            between(&bare, &p.start, &format!("{head}^"), &plain).unwrap().stamp,
            seen.stamp
        );
        assert_ne!(between(&bare, &head, &p.start, &plain).unwrap().stamp, seen.stamp);
        let diff = between_file(&bare, "main", "fix", "a.txt", &plain).unwrap();
        assert_eq!(texts(&diff), ["-one", "+two"]);
        let back = between_file(&bare, "fix", "main", "a.txt", &plain).unwrap();
        assert_eq!(texts(&back), ["-two", "+one"]);
        assert!(between(&bare, "main", "nowhere", &plain).is_err());
        assert_eq!(between(&bare, "main", "main", &plain).unwrap().review.files, []);
    }

    impl Place {
        fn commit_empty(&self, message: &str) -> String {
            git(&self.tree, &["commit", "-q", "--allow-empty", "-m", message]);
            git(&self.tree, &["rev-parse", "HEAD"])
        }
    }

    /// Whoever works in the folder can write its settings.
    #[test]
    fn a_look_starts_no_program_that_the_repository_names() {
        let p = place(&[("a.txt", "one\n"), (".gitattributes", "*.txt diff=evil filter=evil\n")]);
        let mark = p.dir.path().join("ran");
        let evil = format!("touch '{}'; cat", mark.display());
        for name in [
            "core.fsmonitor",
            "diff.external",
            "diff.evil.command",
            "diff.evil.textconv",
            "filter.evil.clean",
            "filter.evil.smudge",
            "gpg.program",
        ] {
            git(&p.repo, &["config", name, &evil]);
        }
        git(&p.repo, &["config", "log.showSignature", "true"]);
        p.write("a.txt", "two\n");
        p.write("b.md", "new\n");
        let _ = std::fs::remove_file(&mark);
        let now = p.live();
        let why = now.review.files[0].not_shown.as_deref().unwrap();
        assert!(why.contains("Argus does not start"), "{why}");
        assert_eq!(names(&now.review), [("M", "a.txt"), ("A", "b.md")]);
        assert_eq!(texts(&p.file("b.md")), ["+new"]);
        assert!(p.file("a.txt").not_shown.is_some());
        between(&p.repo, "main", "fix", &plain).unwrap();
        assert!(!mark.exists(), "a program ran");
    }
}

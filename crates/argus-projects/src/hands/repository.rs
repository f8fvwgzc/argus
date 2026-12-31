//! What git says about the folder: which files it tracks, what it ignores, what is changed.
//!
//! No git here starts a program: not a hook, and not a filter either, also none that the user
//! of this computer has for the account. Where a git could look at a file through one, all of
//! them are switched off.

use super::disk::{No, PART};
use super::paths::folded;
use super::Hands;
use crate::git;
use crate::lane::names_in;
use crate::live::Scratch;
use crate::quiet::{file_with, Quiet};
use crate::review::{copy_index, files_between, FileRow};
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::Collected;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

/// Longest one git call may take.
pub(super) const LIMIT: Duration = Duration::from_secs(20);
/// Most bytes of what one says. A folder with more names than that was refused before.
const MOST: usize = 400 << 20;
/// A changed file that is larger is not compared.
const MAX_COMPARED: u64 = 10 << 20;

/// What git tracks under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Link,
    Repository,
}

/// Which file it is, its size, and when it was written and changed.
type State = [i64; 7];

/// The files that git tracks, for one state of its index.
#[derive(Debug)]
pub(super) struct Tracked {
    state: State,
    /// By their paths, in their order.
    pub files: BTreeMap<String, Kind>,
    /// Every file and every folder by its [`folded`] path, as it is written.
    pub written: HashMap<String, String>,
}

/// What a git said, and with which number it ended.
struct Said {
    code: i32,
    out: Vec<u8>,
}

/// The paths of the folders above `path`, the nearest first.
pub(super) fn above(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(path.rsplit_once('/'), |(folder, _)| folder.rsplit_once('/')).map(|(folder, _)| folder)
}

/// What is changed, as two states of the files that git has among its objects.
pub(super) struct Compared {
    pub git: Quiet,
    pub base: String,
    pub tree: String,
    pub rows: Vec<FileRow>,
    _scratch: Scratch,
}

impl Hands {
    /// Git in the folder `at`, which reads `input`.
    fn git(&self, at: &Path, args: &[&str], env: &[(&str, &OsStr)], input: &[u8]) -> Result<Said> {
        let settings = self.git.settings.iter().map(String::as_str);
        let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
        let own = self.git.variables();
        let own = own
            .iter()
            .filter(|(name, _)| env.iter().all(|(other, _)| other != name));
        let env: Vec<(&str, &OsStr)> = own.chain(env).copied().collect();
        let mut command = git::command(at, &args, &env);
        command
            .stdin(Stdio::from(file_with(input)?))
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = argus_core::process::spawn(&mut command).context("cannot run git")?;
        let out = Collected::of(child.stdout.take(), MOST);
        let until = Instant::now() + LIMIT;
        let mut pause = Duration::from_millis(1);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= until {
                git::end(&mut child);
                bail!("git took too long");
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(20));
        };
        let out = out.bytes();
        if out.len() >= MOST {
            bail!("git said too much");
        }
        Ok(Said {
            code: status.code().unwrap_or(-1),
            out,
        })
    }

    /// The same of one that must succeed.
    fn told(&self, at: &Path, args: &[&str], env: &[(&str, &OsStr)], input: &[u8]) -> Result<Vec<u8>> {
        match self.git(at, args, env, input)? {
            Said { code: 0, out } => Ok(out),
            Said { code, .. } => bail!("git ended with {code}"),
        }
    }

    fn state(&self) -> Result<State> {
        let meta = self.place.entry.join("index").metadata()?;
        Ok([
            meta.dev() as i64,
            meta.ino() as i64,
            meta.size() as i64,
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ])
    }

    /// The files that git tracks here. Git is asked again when it wrote another list.
    pub(super) fn tracked(&self) -> Result<Arc<Tracked>> {
        let state = self.state()?;
        let mut known = self.tracked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = known.as_ref().filter(|known| known.state == state) {
            return Ok(known.clone());
        }
        let listed = self.told(&self.place.folder, &["ls-files", "--stage", "-z"], &[], b"")?;
        let mut files = BTreeMap::new();
        for entry in listed.split(|b| *b == 0) {
            // `<mode> <id> <stage>`, a tab and the path. In a conflict it is there up to three
            // times. One whose name is no text cannot be asked for.
            let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
                continue;
            };
            let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) else {
                continue;
            };
            let kind = match &entry[..tab.min(6)] {
                b"120000" => Kind::Link,
                b"160000" => Kind::Repository,
                _ => Kind::File,
            };
            files.insert(path.to_string(), kind);
        }
        let mut written = HashMap::with_capacity(files.len());
        let mut last = "";
        for path in files.keys() {
            written.entry(folded(path)).or_insert_with(|| path.clone());
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            if folder != last {
                last = folder;
                for folder in std::iter::once(folder).chain(above(folder)) {
                    written.entry(folded(folder)).or_insert_with(|| folder.to_string());
                }
            }
        }
        let tracked = Arc::new(Tracked { state, files, written });
        *known = Some(tracked.clone());
        Ok(tracked)
    }

    /// The tracked files that are not on the disk.
    pub(super) fn gone(&self) -> Result<BTreeSet<String>> {
        let listed = self.told(&self.place.folder, &["ls-files", "--deleted", "-z"], &[], b"")?;
        Ok(names_in(&listed).into_iter().collect())
    }

    /// The files that git neither tracks nor ignores.
    pub(super) fn untracked(&self) -> Result<Vec<String>> {
        let args = ["ls-files", "--others", "--exclude-standard", "-z"];
        Ok(names_in(&self.told(&self.place.folder, &args, &[], b"")?))
    }

    /// Which of `paths` git ignores. One that it tracks is none of them.
    pub(super) fn ignored(&self, paths: &[&str]) -> Result<BTreeSet<String>> {
        // This one cannot be told to take names as they are. Behind `./` it does.
        let input: String = paths.iter().map(|path| format!("./{path}\0")).collect();
        let args = ["check-ignore", "-z", "--stdin"];
        let plain = |path: String| path.trim_start_matches("./").to_string();
        match self.git(&self.place.folder, &args, &[], input.as_bytes())? {
            // It ends with 1 when it ignores none.
            Said { code: 0 | 1, out } => Ok(names_in(&out).into_iter().map(plain).collect()),
            Said { code, .. } => bail!("git ended with {code}"),
        }
    }

    /// Take away what a turn left that ended while it wrote a file.
    pub(super) fn clear_parts(&self) -> Result<()> {
        let like = format!(":(glob)**/{}*{}", PART[0], PART[1]);
        let listed = self.told(
            &self.place.folder,
            &["ls-files", "--others", "-z", "--", &like],
            &[],
            b"",
        )?;
        for path in names_in(&listed) {
            let name = path.rsplit('/').next().unwrap_or_default();
            let id = name.strip_prefix(PART[0]).and_then(|rest| rest.strip_suffix(PART[1]));
            if id.is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
                let _ = self.root.remove(&path);
            }
        }
        Ok(())
    }

    /// The commit where the work of the branch began: that of the start which `HEAD` has.
    pub(super) fn base_of(&self, start: &str) -> Result<String> {
        let found = self.told(&self.place.folder, &["merge-base", "HEAD", start], &[], b"")?;
        Ok(String::from_utf8_lossy(&found).trim().to_string())
    }

    /// Settings with which git starts no filter at all.
    fn no_filters(&self) -> Result<Vec<String>> {
        let args = [
            "config",
            "--name-only",
            "-z",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process|required)$",
        ];
        let named = self.git(&self.place.folder, &args, &[], b"")?;
        let mut names: Vec<String> = names_in(&named.out);
        names.sort();
        names.dedup();
        // `-c` ends a name at the first `=`.
        if names.iter().any(|name| name.contains('=')) {
            bail!("a filter with `=` in its name cannot be switched off");
        }
        let off = |name: &String| match name.ends_with(".required") {
            true => format!("{name}=false"),
            false => format!("{name}="),
        };
        Ok(names.iter().flat_map(|name| ["-c".to_string(), off(name)]).collect())
    }

    /// The files as they are now against the commit `base`: those that git tracks, and `made`.
    pub(super) fn compared(&self, base: &str, made: &BTreeSet<String>) -> Result<Compared> {
        let folder = &self.place.folder;
        // By their size and time, and not through a filter: what is the same after all has no
        // line that is another one.
        let mut args = self.no_filters()?;
        args.extend(
            [
                "diff-files",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=all",
            ]
            .map(String::from),
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let changed = names_in(&self.told(folder, &args, &[], b"")?);
        let tracked = self.tracked()?;
        let is_file = |path: &&String| tracked.files.get(*path) == Some(&Kind::File);
        let changed: BTreeSet<&String> = changed.iter().filter(is_file).chain(made).collect();

        let scratch = Scratch::new()?;
        let files = scratch.0.join("files");
        std::fs::create_dir(&files)?;
        let (mut out, mut now, mut list) = (Vec::new(), Vec::new(), String::new());
        for path in changed {
            let text = match self.root.read(path, MAX_COMPARED) {
                Ok((text, mode)) => text.map(|text| (text, mode)),
                Err(No::Failed) => bail!("a file cannot be read"),
                // It is not there any more, or it is nothing that a commit would take.
                Err(_) => {
                    out.push(path);
                    continue;
                }
            };
            let Some((text, mode)) = text else { continue };
            let copy = now.len().to_string();
            std::fs::write(files.join(&copy), text)?;
            list += &format!("{copy}\n");
            out.push(path);
            now.push((path, if mode & 0o100 != 0 { "100755" } else { "100644" }));
        }

        let git = scratch.lend(self.git.clone())?;
        let index = scratch.0.join("index");
        copy_index(&self.place.entry.join("index"), &index)?;
        // Git reads files again that changed a moment ago when it writes an index. In this empty
        // folder it finds none of them.
        let empty = scratch.0.join("empty");
        std::fs::create_dir(&empty)?;
        let lent: Vec<(&str, &OsStr)> = [
            ("GIT_WORK_TREE", empty.as_os_str()),
            ("GIT_INDEX_FILE", index.as_os_str()),
        ]
        .to_vec();
        let own = git.variables();
        let objects = own.iter().filter(|(name, _)| name.contains("OBJECT_DIRECTOR"));
        let env: Vec<(&str, &OsStr)> = objects.copied().chain(lent).collect();
        let hash = ["hash-object", "-w", "--no-filters", "--stdin-paths"];
        let ids = self.told(&files, &hash, &env, list.as_bytes())?;
        let ids = String::from_utf8(ids)?;
        let ids: Vec<&str> = ids.lines().collect();
        if ids.len() != now.len() {
            bail!("git did not take every file");
        }
        // First all of them out: a file can be where a folder was.
        let none = "0".repeat(40);
        let mut entries = String::new();
        out.iter().for_each(|path| entries += &format!("0 {none}\t{path}\0"));
        for ((path, mode), id) in now.iter().zip(ids) {
            entries += &format!("{mode} {id}\t{path}\0");
        }
        let update = ["update-index", "-z", "--index-info"];
        self.told(&empty, &update, &env, entries.as_bytes())?;
        let tree = self.told(&empty, &["write-tree"], &env, b"")?;
        let tree = String::from_utf8_lossy(&tree).trim().to_string();
        let rows = files_between(&|args| self.told(&empty, args, &env, b""), base, &tree)?;
        Ok(Compared {
            git,
            base: base.to_string(),
            tree,
            rows,
            _scratch: scratch,
        })
    }

    /// An error when another folder is where this one was.
    pub(super) fn still_there(&self) -> Result<()> {
        match self.root.is_at(&self.place.folder) {
            true => Ok(()),
            false => Err(anyhow!("the folder is not there any more")),
        }
    }
}

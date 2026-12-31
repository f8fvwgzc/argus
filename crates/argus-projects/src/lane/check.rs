//! What a commit from another computer brings is measured before a ref or a folder gets it.
//!
//! Git keeps equal folders and files once, and packs them. A bundle of some hundred bytes can hold a
//! hundred million files that way, and one of a megabyte a file of many gigabytes. Whoever lists,
//! compares or checks out such a commit has no memory or no disk left. So the list of its files is
//! read as git writes it, and git is ended as soon as there is too much.

use super::{blobs, default_commit};
use crate::commit::MAX_LINKS;
use crate::git;
use crate::util::cut_middle;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process::{signal_group, Collected, Signal};
use icu_normalizer::ComposingNormalizerBorrowed;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_NAMES: usize = 300_000;
const MAX_BYTES: u64 = 2 << 30;
/// Bytes of one path.
const MAX_PATH: usize = 1_000;
const LIMIT: Duration = Duration::from_secs(20);
/// Bytes of one entry of the list: a path, and what stands before it.
const MAX_ENTRY: u64 = MAX_PATH as u64 + 200;
/// How many answers are kept.
const KEPT: usize = 1_000;

/// The answers that hold for good, by the repository and the id of the files.
type Answers = HashMap<(PathBuf, String), Option<String>>;
static KNOWN: LazyLock<Mutex<Answers>> = LazyLock::new(Mutex::default);

/// Why the files of `commit` cannot be taken here, as the end of a sentence; `None` when they can.
/// They are counted and measured without being unpacked: at most 300,000 names, 2 GB, 1,000 bytes
/// for one path and 20 seconds. Refused as well are names that are one file on a Mac (`README`,
/// `Readme`) and links that lead out of the repository, unless its default branch has the same.
///
/// The answer for one state of the files is kept, so to ask again costs one short git.
pub fn check_tree(repository: &Path, commit: &str) -> Result<Option<String>> {
    super::check_id(commit)?;
    check_with(repository, &[], commit)
}

/// The same for the id of a commit or of files, with variables that say where objects are.
pub(crate) fn check_with(repository: &Path, env: &[(&str, &OsStr)], id: &str) -> Result<Option<String>> {
    let args = ["rev-parse", "--verify", "--quiet", &format!("{id}^{{tree}}")];
    let out = git::output_from(repository, &args, env, Stdio::null(), super::LOOK)?;
    if !out.ok {
        bail!("the commit {} is not here", id.get(..8).unwrap_or(id));
    }
    let tree = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (repository.to_path_buf(), tree);
    if let Some(answer) = known().get(&key) {
        return Ok(answer.clone());
    }
    let keep = |answer: Option<String>| {
        let mut known = known();
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(key.clone(), answer.clone());
        answer
    };
    let too_late = || {
        Some(format!(
            "it took longer than {} seconds to look at its files",
            LIMIT.as_secs()
        ))
    };
    let mut files = Files::default();
    if let Some(stopped) = files.read(repository, env, &key.1, LIMIT)? {
        return Ok(match stopped {
            Stopped::Late => too_late(),
            Stopped::Large(why) => keep(Some(why)),
        });
    }
    // Long paths and links that lead to links are work as well, here and not for git.
    let until = Instant::now() + LIMIT;
    let (Some(names), Some(links)) = (files.same_names(until), files.links_out(repository, env, until)?) else {
        return Ok(too_late());
    };
    // Nobody knows how large a file is that is not here: once it is, this is asked again.
    let fine = || match files.lacks_some {
        true => None,
        false => keep(None),
    };
    if names.is_empty() && links.is_empty() {
        return Ok(fine());
    }
    // What the project has already is not for this commit to answer for.
    let mut before = Files::default();
    if let Some(default) = default_commit(repository)? {
        if before.read(repository, &[], &default, LIMIT)?.is_some() {
            before = Files::default();
        }
    }
    let had = before.same_names(until).unwrap_or_default().into_iter();
    let had: HashSet<String> = had.map(|(name, _, _)| name).collect();
    let had_links: HashSet<&(String, String)> = before.links.iter().collect();
    if let Some((_, one, other)) = names.iter().find(|(name, _, _)| !had.contains(name)) {
        return Ok(Some(format!(
            "it has two names that are one file on a Mac: {} and {}",
            shown(one),
            shown(other)
        )));
    }
    if let Some((path, _)) = links.iter().find(|link| !had_links.contains(link)) {
        return Ok(Some(format!(
            "it has a link that leads out of the repository: {}",
            shown(path)
        )));
    }
    Ok(fine())
}

fn shown(path: &str) -> String {
    let path: String = path.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
    cut_middle(&path, 120)
}

/// The name under which a Mac finds the file: capitals and the way an accent is written make no
/// difference.
fn folded(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    nfc.normalize(&nfc.normalize(name).to_lowercase()).into_owned()
}

/// Why a list was not read to its end.
enum Stopped {
    Late,
    Large(String),
}

/// The files of a commit.
#[derive(Default)]
struct Files {
    names: Vec<String>,
    bytes: u64,
    /// Some of the files are not here.
    lacks_some: bool,
    /// The links among them: the path and the id of what each says.
    links: Vec<(String, String)>,
}

impl Files {
    /// One entry of the list: `<mode> <kind> <id> <size>`, a tab and the path.
    fn take(&mut self, entry: &[u8]) -> Option<String> {
        let tab = entry.iter().position(|b| *b == b'\t')?;
        let (front, path) = (String::from_utf8_lossy(&entry[..tab]), &entry[tab + 1..]);
        if path.len() > MAX_PATH {
            return Some(TOO_LONG.to_string());
        }
        let mut front = front.split_whitespace();
        let (mode, _, id, size) = (front.next()?, front.next()?, front.next()?, front.next()?);
        // Of a submodule there is none, and none of what a partial clone left at the remote.
        let size: Option<u64> = size.parse().ok();
        self.lacks_some |= size.is_none() && mode != "160000";
        self.bytes = self.bytes.saturating_add(size.unwrap_or(0));
        // What a link says is a path too.
        if mode == "120000" && size.is_some_and(|size| size > MAX_PATH as u64) {
            return Some(TOO_LONG.to_string());
        }
        if self.bytes > MAX_BYTES {
            return Some(format!("its files have more than {} GB together", MAX_BYTES >> 30));
        }
        if self.names.len() == MAX_NAMES {
            return Some("it has more than 300,000 files".to_string());
        }
        // Two that are no text are not taken for the same.
        let path = match std::str::from_utf8(path) {
            Ok(path) => path.to_string(),
            Err(_) => path.escape_ascii().to_string(),
        };
        if mode == "120000" {
            self.links.push((path.clone(), id.to_string()));
        }
        self.names.push(path);
        None
    }

    /// Read the files of `id`, and end git where that has no end.
    fn read(
        &mut self,
        repository: &Path,
        env: &[(&str, &OsStr)],
        id: &str,
        limit: Duration,
    ) -> Result<Option<Stopped>> {
        let args = ["ls-tree", "-r", "-l", "-z", "--full-tree", id];
        let mut command = git::command(repository, &args, env);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = argus_core::process::spawn(&mut command).context("cannot run git")?;
        let said = Collected::of(child.stderr.take(), 64 * 1024);
        let out = child.stdout.take().ok_or_else(|| anyhow!("git says nothing"))?;
        let group = i32::try_from(child.id()).unwrap_or(0);
        let (read, is_read) = channel::<()>();
        let (stopped, late) = std::thread::scope(|scope| {
            // Nothing else ends a read that waits for git.
            let watch = scope.spawn(move || {
                let late = is_read.recv_timeout(limit) == Err(RecvTimeoutError::Timeout);
                if late {
                    signal_group(group, Signal::Kill);
                }
                late
            });
            let mut out = BufReader::with_capacity(1 << 16, out);
            let mut entry = Vec::new();
            let stopped = loop {
                entry.clear();
                match (&mut out).take(MAX_ENTRY).read_until(0, &mut entry) {
                    Ok(n) if n > 0 => {}
                    _ => break None,
                }
                let why = match entry.strip_suffix(&[0]) {
                    Some(entry) => self.take(entry),
                    None if entry.len() as u64 == MAX_ENTRY => Some(TOO_LONG.to_string()),
                    None => break None,
                };
                if why.is_some() {
                    break why;
                }
            };
            drop(read);
            (stopped, watch.join().unwrap_or(true))
        });
        if late || stopped.is_some() {
            git::end(&mut child);
            return Ok(Some(stopped.map_or(Stopped::Late, Stopped::Large)));
        }
        if !child.wait()?.success() {
            let said = String::from_utf8_lossy(&said.bytes()).trim().to_string();
            bail!("git could not list the files of a commit: {}", cut_middle(&said, 400));
        }
        Ok(None)
    }

    /// The names that are one file on a Mac: how it finds them, and two ways they are written.
    /// `a` and `A/b` are such as well, as one cannot be a file and a folder. `None` when it is
    /// `until` before they are found.
    fn same_names(&self, until: Instant) -> Option<Vec<(String, &str, &str)>> {
        let mut known: HashMap<String, &str> = HashMap::with_capacity(self.names.len());
        let mut same = Vec::new();
        for name in &self.names {
            let found = folded(name);
            match known.get(&found) {
                Some(other) => same.push((found, *other, name.as_str())),
                None => _ = known.insert(found, name),
            }
        }
        let mut last = "";
        let mut folders = HashSet::new();
        for name in &self.names {
            let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
            if folder == last {
                continue;
            }
            if Instant::now() >= until {
                return None;
            }
            last = folder;
            let ends = folder.match_indices('/').map(|(at, _)| at).chain([folder.len()]);
            for folder in ends.map(|end| &folder[..end]).filter(|folder| !folder.is_empty()) {
                let found = folded(folder);
                if let Some(file) = known.get(&found).filter(|_| folders.insert(found.clone())) {
                    same.push((found, *file, folder));
                }
            }
        }
        Some(same)
    }

    /// The links that lead out of the files, by themselves or by another link on their way, or that
    /// lead nowhere as they go round in a circle. `None` when it is `until` before they are found.
    fn links_out(
        &self,
        repository: &Path,
        env: &[(&str, &OsStr)],
        until: Instant,
    ) -> Result<Option<Vec<(String, String)>>> {
        if self.links.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let ids: String = self.links.iter().map(|(_, id)| format!("{id}\n")).collect();
        let args = ["cat-file", "--batch"];
        let input = crate::quiet::file_with(ids.as_bytes())?;
        let said = git::output_from(repository, &args, env, input.into(), LIMIT)?.good(&args)?;
        let found = self.links.iter().zip(blobs(&said));
        let leads_to: HashMap<String, String> = found
            .filter_map(|((path, _), to)| Some((folded(path), String::from_utf8_lossy(to?).into_owned())))
            .collect();
        let mut out = Vec::new();
        for link in &self.links {
            if Instant::now() >= until {
                return Ok(None);
            }
            if leads_out(&link.0, &leads_to) {
                out.push(link.clone());
            }
        }
        Ok(Some(out))
    }
}

const TOO_LONG: &str = "it has a file whose path is longer than 1,000 characters";

/// Whether the link at `path` leads out of the files, when `links` says where each of them leads,
/// by its [`folded`] path.
fn leads_out(path: &str, links: &HashMap<String, String>) -> bool {
    let mut to_go: Vec<&str> = path.split('/').rev().collect();
    let mut at: Vec<&str> = Vec::new();
    let mut followed = 0;
    while let Some(part) = to_go.pop() {
        match part {
            "" | "." => continue,
            ".." if at.pop().is_none() => return true,
            ".." => continue,
            part => at.push(part),
        }
        if let Some(target) = links.get(&folded(&at.join("/"))) {
            followed += 1;
            if followed > MAX_LINKS || target.starts_with('/') {
                return true;
            }
            at.pop();
            to_go.extend(target.split('/').rev());
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_followed_among_the_files_of_the_commit() {
        let links = [
            ("a/up", "../a/file"),
            ("a/b/top", "../.."),
            ("a/b/out", "../../../elsewhere"),
            ("full", "/etc/hosts"),
            ("there", "a/b/top/a/file"),
            ("by_way", "a/b/top/../x"),
            ("circle", "circle"),
            ("Here", "."),
            // On a Mac `here` is the link `Here`, and what is above it is out.
            ("trick", "here/../x"),
            ("missing", "a/not/there"),
        ];
        let links: HashMap<String, String> = links.iter().map(|(at, to)| (folded(at), to.to_string())).collect();
        for inside in ["a/up", "a/b/top", "there", "missing", "a/file", "Here"] {
            assert!(!leads_out(inside, &links), "{inside}");
        }
        for outside in ["a/b/out", "full", "by_way", "circle", "trick"] {
            assert!(leads_out(outside, &links), "{outside}");
        }
    }

    #[test]
    fn a_list_that_takes_too_long_is_not_read_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        git::run(dir.path(), &["init", "-q"]).unwrap();
        let git = crate::quiet::Quiet::at(dir.path(), LIMIT).unwrap();
        let fed = |args: &[&str], input: &str| {
            let id = git.fed(args, input.as_bytes()).unwrap();
            String::from_utf8(id).unwrap().trim().to_string()
        };
        let mut id = fed(&["hash-object", "-w", "--stdin"], "x");
        // A hundred thousand names, which would be few enough.
        for kind in [
            "100644 blob",
            "040000 tree",
            "040000 tree",
            "040000 tree",
            "040000 tree",
        ] {
            let list: String = (0..10).map(|n| format!("{kind} {id}\tn{n}\n")).collect();
            id = fed(&["mktree"], &list);
        }
        let read = |limit: Duration| Files::default().read(dir.path(), &[], &id, limit).unwrap();
        assert!(matches!(read(Duration::from_millis(1)), Some(Stopped::Late)));
        assert!(read(LIMIT).is_none());

        // The same for what is done here with the names and the links.
        let link = fed(&["hash-object", "-w", "--stdin"], "../x");
        let files = Files {
            names: vec!["a/b/x".to_string()],
            links: vec![("a/b/link".to_string(), link)],
            ..Files::default()
        };
        let (now, later) = (Instant::now(), Instant::now() + LIMIT);
        assert!(files.same_names(now).is_none() && files.same_names(later).unwrap().is_empty());
        let links = |until: Instant| files.links_out(dir.path(), &[], until).unwrap();
        assert!(links(now).is_none() && links(later).unwrap().is_empty());
    }

    #[test]
    fn names_that_are_one_file_on_a_mac_are_found() {
        let of = |names: &[&str]| {
            let files = Files {
                names: names.iter().map(|name| name.to_string()).collect(),
                ..Files::default()
            };
            files
                .same_names(Instant::now() + LIMIT)
                .unwrap()
                .into_iter()
                .map(|(_, a, b)| format!("{a}={b}"))
                .collect::<Vec<_>>()
        };
        let none: [&str; 0] = [];
        assert_eq!(of(&["README", "a/README", "a/b", "ab"]), none);
        // Files of two folders that are one there do not touch each other.
        assert_eq!(of(&["Src/a", "src/b"]), none);
        assert_eq!(of(&["README", "Readme"]), ["README=Readme"]);
        assert_eq!(of(&["Src/a", "src/A"]), ["Src/a=src/A"]);
        assert_eq!(
            of(&["caf\u{e9}.txt", "cafe\u{301}.txt"]),
            ["caf\u{e9}.txt=cafe\u{301}.txt"]
        );
        assert_eq!(of(&["\u{c4}pfel", "\u{e4}pfel"]), ["\u{c4}pfel=\u{e4}pfel"]);
        assert_eq!(of(&["A/x/y", "A/x/z", "a"]), ["a=A"]);
        assert_eq!(of(&["b/C", "b/c/d"]), ["b/C=b/c"]);
    }
}

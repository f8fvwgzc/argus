//! The file that keeps the whole output of a shortened one, for `argus wrap`
//! and for the proxy's rule `long_output`.
//!
//! It is in a folder only its user can open: `/tmp/argus-<uid>`, whose name is
//! short in the closing line, or `argus-<uid>` in `$TMPDIR` when a sandbox does
//! not let `/tmp` be written. A file is named after its content, so the same
//! output is always the same text for Codex. Files go after two days.

use regex::Regex;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

/// Files older than this are removed.
const KEEP_FOR: Duration = Duration::from_secs(48 * 60 * 60);
/// Together the files take at most this many bytes; the oldest go first. One
/// alone never takes that many: `argus wrap` keeps less of a command's output,
/// and Codex sends the proxy far less.
const KEEP_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(unix)]
mod own {
    use std::fs::{DirBuilder, Metadata, OpenOptions};
    use std::io;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::Path;

    pub fn uid() -> u32 {
        // SAFETY: `geteuid` takes nothing, touches no memory and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// Only this user can look into it or change it.
    pub fn private(meta: &Metadata) -> bool {
        meta.uid() == uid() && meta.mode() & 0o077 == 0
    }

    pub fn create_dir(path: &Path) -> io::Result<()> {
        DirBuilder::new().mode(0o700).create(path)
    }

    pub fn private_file(options: &mut OpenOptions) -> &mut OpenOptions {
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW)
    }
}

#[cfg(not(unix))]
mod own {
    use std::fs::{Metadata, OpenOptions};
    use std::io;
    use std::path::Path;

    pub fn uid() -> u32 {
        0
    }

    pub fn private(_: &Metadata) -> bool {
        true
    }

    pub fn create_dir(path: &Path) -> io::Result<()> {
        std::fs::create_dir(path)
    }

    pub fn private_file(options: &mut OpenOptions) -> &mut OpenOptions {
        options
    }
}

/// The folder in `parent`, made when it is missing. `None` when it cannot be
/// made, is a link, or is open to anyone else: someone could have put it there.
fn folder_in(parent: &Path) -> Option<PathBuf> {
    let dir = parent.join(format!("argus-{}", own::uid()));
    if fs::symlink_metadata(&dir).is_err() {
        // Two commands may do this at the same time: what counts is what is there after.
        let _ = own::create_dir(&dir);
    }
    let meta = fs::symlink_metadata(&dir).ok()?;
    (meta.is_dir() && own::private(&meta)).then_some(dir)
}

/// In front of the names of the proxy's files: `argus wrap` counts how often its
/// own are read.
const PROXY: &str = "long-";

/// Where outputs are kept, the first place that can be written.
#[derive(Debug, Clone)]
pub struct Keep {
    parents: Vec<PathBuf>,
    /// In front of the names of the files.
    prefix: &'static str,
}

impl Default for Keep {
    fn default() -> Keep {
        Keep::in_folders(
            std::iter::once(PathBuf::from("/tmp"))
                // Empty or a relative path, it would be a folder of the repository.
                .chain(Some(std::env::temp_dir()).filter(|dir| dir.is_absolute()))
                .collect(),
        )
    }
}

impl Keep {
    /// In folders of these, in this order.
    pub fn in_folders(parents: Vec<PathBuf>) -> Keep {
        Keep { parents, prefix: "" }
    }

    /// Where the proxy keeps the outputs it cuts: in one place, so that the path in
    /// a line is the same when the line is sent again after a restart. `None` in a
    /// container: Codex runs outside of it and could not read the file.
    pub fn for_proxy() -> Option<Keep> {
        static INSIDE: LazyLock<bool> = LazyLock::new(|| {
            ["/.dockerenv", "/run/.containerenv"]
                .iter()
                .any(|file| Path::new(file).exists())
        });
        (!*INSIDE).then(|| Keep::for_proxy_in(PathBuf::from("/tmp")))
    }

    /// [`Keep::for_proxy`] with its folder in `parent`.
    pub fn for_proxy_in(parent: PathBuf) -> Keep {
        Keep {
            parents: vec![parent],
            prefix: PROXY,
        }
    }

    /// The path an output would be kept at, for working out the closing line
    /// before anything is written.
    pub fn name(&self, content: &[u8]) -> PathBuf {
        let parent = self.parents.first().cloned().unwrap_or_default();
        parent
            .join(format!("argus-{}", own::uid()))
            .join(self.file_name(content))
    }

    /// `3f2a9c1b04.txt`: ten digits of the content's hash.
    fn file_name(&self, content: &[u8]) -> String {
        format!("{}{}.txt", self.prefix, &blake3::hash(content).to_hex()[..10])
    }

    /// Keep `content` whole. `None` when no place can be written: a sandbox
    /// that only reads.
    pub fn save(&self, content: &[u8]) -> Option<PathBuf> {
        let name = self.file_name(content);
        self.parents.iter().find_map(|parent| {
            let dir = folder_in(parent)?;
            let path = dir.join(&name);
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if meta.is_file() && meta.len() == content.len() as u64 {
                    // The same output again: the file starts its two days anew.
                    let now = SystemTime::now();
                    let _ = File::options()
                        .append(true)
                        .open(&path)
                        .and_then(|f| f.set_modified(now));
                    return Some(path);
                }
                return None;
            }
            // Written under another name first, so no reader finds half a file. The
            // proxy may write the same output of two conversations at the same time.
            static PARTS: AtomicU32 = AtomicU32::new(0);
            let part = PARTS.fetch_add(1, Ordering::Relaxed);
            let part = dir.join(format!(".{}-{part}-{name}", std::process::id()));
            let written = create_private(&part)
                .and_then(|mut f| f.write_all(content))
                .and_then(|()| fs::rename(&part, &path));
            if written.is_err() {
                let _ = fs::remove_file(&part);
                return None;
            }
            Some(path)
        })
    }

    /// A file for the output of a command that is still running.
    pub fn open(&self) -> Option<(File, PathBuf)> {
        self.parents.iter().find_map(|parent| {
            let dir = folder_in(parent)?;
            let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()?;
            let path = dir.join(format!(
                "run-{}-{}.txt",
                std::process::id(),
                since.as_secs() % 1_000_000
            ));
            Some((create_private(&path).ok()?, path))
        })
    }

    /// Remove the files of two days ago, and the oldest when all together are
    /// too large. Only files this module named, in its own folders.
    pub fn tidy(&self) {
        for parent in &self.parents {
            let dir = parent.join(format!("argus-{}", own::uid()));
            let private = fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && own::private(&m));
            if private {
                tidy(&dir, KEEP_FOR, KEEP_BYTES);
            }
        }
    }
}

/// A new file that only this user can read.
pub fn create_private(path: &Path) -> std::io::Result<File> {
    own::private_file(OpenOptions::new().write(true).create_new(true)).open(path)
}

/// A folder that only this user can open, with those above it, when it is not there yet.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match own::create_dir(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        made => made,
    }
}

/// A name [`Keep::save`], also an interrupted one, or [`Keep::open`] gave.
fn is_ours(name: &str) -> bool {
    static OURS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:\.[0-9-]+-)?(?:long-)?[0-9a-f]{10}|run-[0-9-]+)\.txt$")
            .expect("the pattern is a valid regex")
    });
    OURS.is_match(name)
}

fn tidy(dir: &Path, keep_for: Duration, keep_bytes: u64) {
    let now = SystemTime::now();
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().is_some_and(is_ours) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if !meta.is_file() {
            continue;
        }
        if now.duration_since(modified).is_ok_and(|age| age > keep_for) {
            let _ = fs::remove_file(entry.path());
        } else {
            files.push((modified, meta.len(), entry.path()));
        }
    }
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= keep_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn keep(dir: &Path) -> Keep {
        Keep::in_folders(vec![dir.to_path_buf()])
    }

    #[test]
    fn the_same_output_is_the_same_file_and_only_its_user_reads_it() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = keep(tmp.path());
        let path = keep.save(b"some output\n").unwrap();
        assert_eq!(path, keep.name(b"some output\n"));
        assert_eq!(fs::read(&path).unwrap(), b"some output\n");
        assert_eq!(keep.save(b"some output\n"), Some(path.clone()));
        assert_ne!(keep.save(b"other output\n"), Some(path.clone()));
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
        // The proxy knows both kinds of file by their names, to count how often Codex reads one.
        let read = |path: &Path| format!("sed -n 1,80p {}", path.display());
        for path in [path, keep.open().unwrap().1] {
            assert!(crate::wrapped::opens_kept(&read(&path)), "{}", path.display());
            assert!(!crate::wrapped::opens_long(&read(&path)), "{}", path.display());
        }
        // Its own are another kind.
        let keep = Keep::for_proxy_in(tmp.path().to_path_buf());
        let path = keep.save(b"some output\n").unwrap();
        assert_eq!(path, keep.name(b"some output\n"));
        assert!(crate::wrapped::opens_long(&read(&path)) && !crate::wrapped::opens_kept(&read(&path)));
    }

    #[test]
    fn many_at_once_find_the_same_file() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = Keep::for_proxy_in(tmp.path().to_path_buf());
        let content = "a line of the output\n".repeat(5_000);
        let paths: Vec<Option<PathBuf>> = std::thread::scope(|scope| {
            let one = || scope.spawn(|| keep.save(content.as_bytes()));
            let all: Vec<_> = (0..8).map(|_| one()).collect();
            all.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        let path = keep.name(content.as_bytes());
        assert!(paths.iter().all(|p| p.as_ref() == Some(&path)), "{paths:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_someone_else_could_use_is_not_used() {
        let tmp = tempfile::tempdir().unwrap();
        let name = format!("argus-{}", own::uid());
        // Open to others.
        let open = tmp.path().join("open");
        fs::create_dir_all(open.join(&name)).unwrap();
        fs::set_permissions(open.join(&name), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(keep(&open).save(b"x"), None);
        // A link to somewhere else.
        let linked = tmp.path().join("linked");
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir_all(&linked).unwrap();
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&elsewhere, linked.join(&name)).unwrap();
        assert_eq!(keep(&linked).save(b"x"), None);
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        // The next place is tried.
        let both = Keep::in_folders(vec![open, tmp.path().join("missing"), tmp.path().to_path_buf()]);
        assert!(both.save(b"x").unwrap().starts_with(tmp.path().join(&name)));
        assert!(both.open().unwrap().1.starts_with(tmp.path().join(&name)));
    }

    #[test]
    fn a_link_in_place_of_the_file_is_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = keep(tmp.path());
        let dir = folder_in(tmp.path()).unwrap();
        let target = tmp.path().join("target");
        fs::write(&target, "mine").unwrap();
        symlink(&target, dir.join(keep.file_name(b"some output\n"))).unwrap();
        assert_eq!(keep.save(b"some output\n"), None);
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    }

    #[test]
    fn old_files_go_and_others_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let keep = keep(tmp.path());
        let old = keep.save(b"old").unwrap();
        let new = keep.save(b"new").unwrap();
        let dir = old.parent().unwrap().to_path_buf();
        let own_note = dir.join("notes.txt");
        fs::write(&own_note, "not ours").unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
        for path in [&old, &own_note] {
            File::options()
                .append(true)
                .open(path)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        keep.tidy();
        assert!(!old.exists());
        assert!(new.exists() && own_note.exists());
        // Too much together: the oldest first.
        let big = keep.save(&[b'x'; 1000]).unwrap();
        File::options()
            .append(true)
            .open(&new)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        tidy(&dir, KEEP_FOR, 1000);
        assert!(!new.exists() && big.exists());
    }

    #[test]
    fn names_that_are_ours() {
        for name in [
            "3f2a9c1b04.txt",
            "long-3f2a9c1b04.txt",
            "run-4242-123456.txt",
            ".77-3f2a9c1b04.txt",
            ".77-12-long-3f2a9c1b04.txt",
        ] {
            assert!(is_ours(name), "{name}");
        }
        for name in [
            "notes.txt",
            "3f2a9c1b04",
            "run-x.txt",
            ".x-3f2a9c1b04.txt",
            "3f2a9c1b04zz.txt",
            "my-long-3f2a9c1b04.txt",
            ".txt",
        ] {
            assert!(!is_ours(name), "{name}");
        }
    }
}

//! What lies inside a folder once every link is followed.
//!
//! A file of a repository can be a link that leads anywhere, to a key in the home folder
//! say, and whoever gives a repository its files makes that link. Argus reads files for
//! programs that are shut out of the rest of the disk. So the name of a file is not enough:
//! what it leads to has to lie in the folder as well, and what was opened is asked, not only
//! what stood there a moment before.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};

/// Where `path`, as it is written from `root`, leads to when that lies in `root`. `None` when
/// nothing is there, or when a link on the way leads out of it.
pub fn inside(root: &Path, path: impl AsRef<Path>) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let real = root.join(path).canonicalize().ok()?;
    real.starts_with(&root).then_some(real)
}

/// Whether `path` is a file that lies in `root`.
pub fn is_file_inside(root: &Path, path: impl AsRef<Path>) -> bool {
    inside(root, path).is_some_and(|real| real.is_file())
}

/// Opens a file that lies in `root`. A link that leads out of it is an error, also one that
/// takes the place of the file while it is opened, and so is what is no file.
pub fn open_inside(root: &Path, path: impl AsRef<Path>) -> Result<File> {
    let root = root.canonicalize()?;
    let path = root.join(path);
    let file = open(&path)?;
    let about = file.metadata()?;
    if !about.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "this is not a file"));
    }
    let is_inside = leads_to(&file, &path).is_ok_and(|real| real.starts_with(&root));
    if is_inside || is_one_of_its_names(&root, &path, &about) {
        return Ok(file);
    }
    Err(Error::new(
        ErrorKind::PermissionDenied,
        "a link leads out of the folder",
    ))
}

/// The bytes of a file that lies in `root`, see [`open_inside`].
pub fn read_inside(root: &Path, path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_inside(root, path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Not held up by a pipe that nobody writes to.
#[cfg(unix)]
fn open(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open(path: &Path) -> Result<File> {
    File::open(path)
}

/// Where the opened file lies: asked of the file, so that nothing can be put in its place.
#[cfg(target_os = "macos")]
fn leads_to(file: &File, _path: &Path) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::io::AsRawFd;
    let mut path = vec![0u8; libc::PATH_MAX as usize + 1];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes, a zero at the end included, and there
    // is room for them.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } == -1 {
        return Err(Error::last_os_error());
    }
    path.truncate(path.iter().position(|byte| *byte == 0).unwrap_or(0));
    Ok(PathBuf::from(std::ffi::OsString::from_vec(path)))
}

#[cfg(target_os = "linux")]
fn leads_to(file: &File, _path: &Path) -> Result<PathBuf> {
    use std::os::unix::io::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn leads_to(_file: &File, path: &Path) -> Result<PathBuf> {
    path.canonicalize()
}

/// A file with several names (hard links) is named by the one that was used last, by anyone.
/// Then the path is asked, and it has to be the very file that was opened.
#[cfg(unix)]
fn is_one_of_its_names(root: &Path, path: &Path, opened: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let same = |there: std::fs::Metadata| (there.dev(), there.ino()) == (opened.dev(), opened.ino());
    opened.nlink() > 1
        && inside(root, path)
            .and_then(|real| real.symlink_metadata().ok())
            .is_some_and(same)
}

#[cfg(not(unix))]
fn is_one_of_its_names(_root: &Path, _path: &Path, _opened: &std::fs::Metadata) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A home folder with a key, and a repository in it that is reached through a link.
    fn home() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("shop/src")).unwrap();
        fs::write(dir.path().join("key"), "private").unwrap();
        fs::write(dir.path().join("shop/src/cart.ts"), "export const a = 1;\n").unwrap();
        symlink(dir.path().join("shop"), dir.path().join("also-shop")).unwrap();
        let root = dir.path().join("also-shop");
        (dir, root)
    }

    #[test]
    fn a_file_of_the_folder_is_read_by_every_name_that_stays_inside() {
        let (dir, root) = home();
        symlink("src/cart.ts", dir.path().join("shop/near.ts")).unwrap();
        symlink("src", dir.path().join("shop/lib")).unwrap();
        let real = dir.path().canonicalize().unwrap().join("shop/src/cart.ts");
        for path in ["src/cart.ts", "near.ts", "lib/cart.ts", "src/../src/cart.ts"] {
            assert_eq!(inside(&root, path).as_ref(), Some(&real), "{path}");
            assert!(is_file_inside(&root, path), "{path}");
            assert_eq!(read_inside(&root, path).unwrap(), b"export const a = 1;\n", "{path}");
        }
        assert_eq!(inside(&root, &real), Some(real.clone()));
        assert!(!is_file_inside(&root, "src") && read_inside(&root, "src").is_err());
        assert!(inside(&root, "gone.ts").is_none() && read_inside(&root, "gone.ts").is_err());
    }

    #[test]
    fn what_lies_outside_is_not_read_by_any_name() {
        let (dir, root) = home();
        symlink(dir.path().join("key"), dir.path().join("shop/config.ts")).unwrap();
        symlink(dir.path(), dir.path().join("shop/up")).unwrap();
        symlink("config.ts", dir.path().join("shop/twice.ts")).unwrap();
        let key = dir.path().join("key").to_string_lossy().into_owned();
        for path in ["config.ts", "twice.ts", "up/key", "../key", "src/../../key", &key] {
            assert_eq!(inside(&root, path), None, "{path}");
            assert!(!is_file_inside(&root, path), "{path}");
            let refused = read_inside(&root, path).unwrap_err();
            assert_eq!(refused.kind(), ErrorKind::PermissionDenied, "{path}");
        }
        // A folder whose name begins like that of the repository is another folder.
        fs::create_dir(dir.path().join("shop-2")).unwrap();
        fs::write(dir.path().join("shop-2/a.ts"), "other").unwrap();
        assert!(inside(&root, "../shop-2/a.ts").is_none() && read_inside(&root, "../shop-2/a.ts").is_err());
    }

    #[test]
    fn a_file_with_two_names_is_read_by_the_one_inside() {
        let (dir, root) = home();
        fs::hard_link(dir.path().join("shop/src/cart.ts"), dir.path().join("kept.ts")).unwrap();
        // The name outside is the one that was used last.
        let _other = File::open(dir.path().join("kept.ts")).unwrap();
        assert_eq!(read_inside(&root, "src/cart.ts").unwrap(), b"export const a = 1;\n");
        assert!(read_inside(&root, "../kept.ts").is_err());
    }

    #[test]
    fn a_link_that_takes_the_place_of_the_file_meanwhile_gives_nothing_away() {
        let (dir, root) = home();
        let place = dir.path().join("shop/src/swapped.ts");
        fs::write(&place, "mine").unwrap();
        let (link, file) = (dir.path().join("shop/link"), dir.path().join("shop/file"));
        let key = dir.path().join("key");
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = symlink(&key, &link).and_then(|()| fs::rename(&link, &place));
                    let _ = fs::write(&file, "mine").and_then(|()| fs::rename(&file, &place));
                }
            });
            let read = || read_inside(&root, "src/swapped.ts");
            let all: Vec<_> = (0..3000).map(|_| read()).collect();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(all.iter().flatten().all(|read| read != b"private"));
            assert!(all.iter().any(Result::is_ok) && all.iter().any(Result::is_err));
        });
    }
}

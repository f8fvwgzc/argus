//! The files of one folder, reached from the open folder down, one name at a time.
//!
//! A branch can bring a link in the place of a file or of a folder, and it can lead to anything
//! on this computer. A path that is looked at first and opened afterwards can be another one by
//! then. So no path is given to the system here: each folder on the way is opened in the one
//! before it, a link is refused by the system itself, and what is opened is asked what it is.

use argus_core::stable_id;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// What a file is called until it is written: the front, 16 hex digits and the end.
pub(super) const PART: [&str; 2] = [".argus-", ".part"];

/// Why a file is not opened.
#[derive(Debug)]
pub(super) enum No {
    Missing,
    /// It is a link, or a folder on the way to it is one.
    Link,
    /// A folder on the way is a file.
    Below,
    /// It is a folder.
    Folder,
    /// It is a pipe, a device or the like.
    Strange,
    /// A folder on the way is a repository of its own.
    Repository,
    /// Something is there already.
    Taken,
    Failed,
}

impl From<io::Error> for No {
    fn from(e: io::Error) -> No {
        match e.kind() {
            ErrorKind::NotFound => No::Missing,
            _ => No::Failed,
        }
    }
}

/// What stands under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    File,
    Folder,
    Link,
    Strange,
}

fn c_name(name: &str) -> io::Result<CString> {
    CString::new(name).map_err(|_| ErrorKind::InvalidInput.into())
}

fn done(result: libc::c_int) -> io::Result<libc::c_int> {
    match result {
        -1 => Err(io::Error::last_os_error()),
        result => Ok(result),
    }
}

/// What `name` in the open folder `dir` is; a link is not followed.
#[allow(clippy::unnecessary_cast)]
fn kind_of(dir: RawFd, name: &str) -> io::Result<Is> {
    let name = c_name(name)?;
    let mut about = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the name ends with NUL, and `about` is read only after the call has filled it.
    let about = unsafe {
        done(libc::fstatat(
            dir,
            name.as_ptr(),
            about.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ))?;
        about.assume_init()
    };
    Ok(match about.st_mode as u32 & libc::S_IFMT as u32 {
        mode if mode == libc::S_IFREG as u32 => Is::File,
        mode if mode == libc::S_IFDIR as u32 => Is::Folder,
        mode if mode == libc::S_IFLNK as u32 => Is::Link,
        _ => Is::Strange,
    })
}

fn open_at(dir: RawFd, name: &str, flags: libc::c_int, mode: libc::c_uint) -> io::Result<OwnedFd> {
    let name = c_name(name)?;
    let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: the name ends with NUL, and nobody else has the new descriptor.
    unsafe {
        let fd = done(libc::openat(dir, name.as_ptr(), flags, mode))?;
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// An open folder, below which everything here happens.
#[derive(Debug)]
pub(super) struct Root {
    dir: File,
}

impl Root {
    pub(super) fn open(folder: &Path) -> io::Result<Root> {
        let dir = File::open(folder)?;
        match dir.metadata()?.is_dir() {
            true => Ok(Root { dir }),
            false => Err(ErrorKind::NotADirectory.into()),
        }
    }

    /// Whether `folder` is still the one that was opened.
    pub(super) fn is_at(&self, folder: &Path) -> bool {
        let id = |meta: std::fs::Metadata| (meta.dev(), meta.ino());
        let there = folder.symlink_metadata().map(id).ok();
        there.is_some() && there == self.dir.metadata().map(id).ok()
    }

    /// The folder `path`, `""` for the top one. `make`: with those on the way that are missing.
    fn folder(&self, path: &str, make: bool) -> Result<OwnedFd, No> {
        let mut at = OwnedFd::from(self.dir.try_clone()?);
        for name in path.split('/').filter(|name| !name.is_empty()) {
            let dir = at.as_raw_fd();
            match kind_of(dir, name) {
                Ok(Is::Folder) => {}
                Ok(Is::Link) => return Err(No::Link),
                Ok(Is::File | Is::Strange) => return Err(No::Below),
                Err(e) if make && e.kind() == ErrorKind::NotFound => {
                    let name = c_name(name)?;
                    // SAFETY: the name ends with NUL.
                    let made = done(unsafe { libc::mkdirat(dir, name.as_ptr(), 0o777) });
                    made.map(|_| ()).or_else(|e| match e.kind() {
                        ErrorKind::AlreadyExists => Ok(()),
                        _ => Err(e),
                    })?;
                }
                Err(e) => return Err(e.into()),
            }
            at = open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
            // The top folder has one, which belongs to it. Every other is of another repository.
            if kind_of(at.as_raw_fd(), ".git").is_ok() {
                return Err(No::Repository);
            }
        }
        Ok(at)
    }

    /// The file `path`, open for reading, and its size.
    pub(super) fn file(&self, path: &str) -> Result<(File, u64), No> {
        let (folder, name) = split(path);
        let dir = self.folder(folder, false)?;
        // To open a device can already do something.
        match kind_of(dir.as_raw_fd(), name)? {
            Is::File => {}
            Is::Folder => return Err(No::Folder),
            Is::Link => return Err(No::Link),
            Is::Strange => return Err(No::Strange),
        }
        // Without the last one a pipe would wait for somebody who writes.
        let file = File::from(open_at(dir.as_raw_fd(), name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?);
        let meta = file.metadata()?;
        match meta.is_file() {
            true => Ok((file, meta.len())),
            false => Err(No::Strange),
        }
    }

    /// What the file `path` says, and its mode; `None` when it is larger than `most`.
    pub(super) fn read(&self, path: &str, most: u64) -> Result<(Option<Vec<u8>>, u32), No> {
        let (file, size) = self.file(path)?;
        let mode = file.metadata()?.mode() & 0o777;
        if size > most {
            return Ok((None, mode));
        }
        let mut text = Vec::with_capacity(size as usize);
        // It can grow meanwhile.
        file.take(most + 1).read_to_end(&mut text)?;
        Ok(((text.len() as u64 <= most).then_some(text), mode))
    }

    /// `Ok` when nothing is at `path`.
    pub(super) fn is_free(&self, path: &str) -> Result<(), No> {
        let (folder, name) = split(path);
        let dir = match self.folder(folder, false) {
            Err(No::Missing) => return Ok(()),
            dir => dir?,
        };
        match kind_of(dir.as_raw_fd(), name) {
            Ok(Is::Folder) => Err(No::Folder),
            Ok(Is::Link) => Err(No::Link),
            Ok(_) => Err(No::Taken),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Write the file `path`: beside its place, and then over it, so that nobody ever reads a
    /// half of it. `mode`: the one the file had, `None` for a new one.
    pub(super) fn write(&self, path: &str, text: &[u8], mode: Option<u32>) -> Result<(), No> {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let (folder, name) = split(path);
        let dir = self.folder(folder, true)?;
        let dir = dir.as_raw_fd();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let id = stable_id(&[&std::process::id().to_string(), &nanos.to_string(), &made.to_string()]);
        let part = format!("{}{id}{}", PART[0], PART[1]);
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
        let mut file = File::from(open_at(dir, &part, flags, 0o666)?);
        let written = (|| {
            file.write_all(text)?;
            if let Some(mode) = mode {
                // SAFETY: the file is open.
                done(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) })?;
            }
            rename_at(dir, &part, dir, name)
        })();
        if written.is_err() {
            let _ = unlink_at(dir, &part, 0);
        }
        Ok(written?)
    }

    /// Take the file `path` away, and the folders that are empty then: git has none of those.
    pub(super) fn remove(&self, path: &str) -> Result<(), No> {
        self.file(path)?;
        let (folder, name) = split(path);
        unlink_at(self.folder(folder, false)?.as_raw_fd(), name, 0)?;
        self.tidy(folder);
        Ok(())
    }

    fn tidy(&self, folder: &str) {
        let mut folder = folder;
        while !folder.is_empty() {
            let (above, name) = split(folder);
            let Ok(dir) = self.folder(above, false) else { return };
            // The system refuses that for one with something in it.
            if unlink_at(dir.as_raw_fd(), name, libc::AT_REMOVEDIR).is_err() {
                return;
            }
            folder = above;
        }
    }

    /// Give the file `from` the name `to`, where nothing is.
    pub(super) fn rename(&self, from: &str, to: &str) -> Result<(), No> {
        self.file(from)?;
        let ((old, old_name), (new, new_name)) = (split(from), split(to));
        let old_dir = self.folder(old, false)?;
        let new_dir = self.folder(new, true)?;
        rename_at(old_dir.as_raw_fd(), old_name, new_dir.as_raw_fd(), new_name)?;
        self.tidy(old);
        Ok(())
    }

    /// Where the link `path` leads, as it says.
    pub(super) fn link(&self, path: &str) -> Option<String> {
        let (folder, name) = split(path);
        let dir = self.folder(folder, false).ok()?;
        let name = c_name(name).ok()?;
        let mut to = vec![0u8; 1024];
        // SAFETY: the name ends with NUL, and no more is written than there is room for.
        let size = unsafe { libc::readlinkat(dir.as_raw_fd(), name.as_ptr(), to.as_mut_ptr().cast(), to.len()) };
        to.truncate(usize::try_from(size).ok()?);
        String::from_utf8(to).ok()
    }
}

fn unlink_at(dir: RawFd, name: &str, flags: libc::c_int) -> io::Result<()> {
    let name = c_name(name)?;
    // SAFETY: the name ends with NUL.
    done(unsafe { libc::unlinkat(dir, name.as_ptr(), flags) }).map(|_| ())
}

fn rename_at(from: RawFd, old: &str, to: RawFd, new: &str) -> io::Result<()> {
    let (old, new) = (c_name(old)?, c_name(new)?);
    // SAFETY: both names end with NUL.
    done(unsafe { libc::renameat(from, old.as_ptr(), to, new.as_ptr()) }).map(|_| ())
}

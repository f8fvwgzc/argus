//! A graph that starts from the one of another checkout. A new worktree has
//! nearly the files of the checkout it was made from, and the graph of those
//! need not be made again.

use crate::values::{rows, run, st};
use crate::{log, meta, GraphStore, LadybugStore};
use anyhow::{bail, Context, Result};
use lbug::Connection;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Write the code of the graph at `from` to a new database at `to`. Nobody else
/// may use the first one meanwhile, and its log must be written back.
///
/// The copy is finished beside its place and then moved there: a process that is
/// stopped leaves no database with the records of another checkout behind.
pub(crate) fn copy_file(from: &Path, to: &Path) -> Result<Draft> {
    if to.exists() {
        bail!("there is a database at {} already", to.display());
    }
    if log::is_left(from) {
        bail!("{} has rows that are not written back yet", from.display());
    }
    let mut folder = to.as_os_str().to_owned();
    folder.push(".copying");
    let draft = Draft(PathBuf::from(folder));
    // What a copy that was stopped has left.
    let _ = std::fs::remove_dir_all(&draft.0);
    std::fs::create_dir_all(&draft.0).with_context(|| format!("cannot create {}", draft.0.display()))?;
    // Not read by this process: LadybugDB holds its file with a lock the system
    // gives up as soon as the process closes any other handle of that file, and
    // a second process could then write to the graph of the first.
    let mut copy = Command::new("/bin/cp");
    if cfg!(target_os = "macos") {
        // Without copying a byte, where the disk can do that.
        copy.arg("-c");
    }
    copy.args([from, &draft.file()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let done = argus_core::process::spawn(&mut copy)
        .and_then(|copy| copy.wait_with_output())
        .context("cannot start /bin/cp")?;
    if !done.status.success() {
        bail!(
            "cannot copy {}: {}",
            from.display(),
            String::from_utf8_lossy(&done.stderr).trim()
        );
    }
    Ok(draft)
}

/// The folder of a copy that is not finished, removed when dropped.
pub(crate) struct Draft(PathBuf);

impl Draft {
    fn file(&self) -> PathBuf {
        self.0.join("graph.lbug")
    }

    /// Take out what is not said of the code, and put the copy in its place.
    pub(crate) fn finish(self, to: &Path, kept_records: &str, now: i64) -> Result<()> {
        let store = LadybugStore::open(&self.file())?;
        store.write_txn(|conn| forget_the_other_checkout(conn, kept_records, now))?;
        if !store.checkpoint()? {
            bail!("the copy is still in use");
        }
        drop(store);
        if log::is_left(&self.file()) {
            bail!("the copy has rows that are not written back");
        }
        std::fs::rename(self.file(), to).with_context(|| format!("cannot write {}", to.display()))
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Leave the files, the symbols and what was read out of them. The facts, pages,
/// counts and records are of the other checkout, and so are its path and runs.
///
/// The copy then has one run that was begun and did not end: the next index makes
/// all edges again, and until then nobody calls the graph current.
fn forget_the_other_checkout(conn: &Connection, kept_records: &str, now: i64) -> Result<()> {
    for table in ["UsageRecord", "HandoffNote", "Memory", "Page", "Repository", "IndexRun"] {
        run(conn, &format!("MATCH (n:{table}) DETACH DELETE n;"))?;
    }
    rows(
        conn,
        "MATCH (r:AppRecord) WHERE r.kind <> $kept DELETE r;",
        vec![("kept", st(kept_records))],
    )?;
    meta::begin_run(conn, now)?;
    Ok(())
}

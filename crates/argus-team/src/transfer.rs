//! A shared branch on its way: a git bundle over a byte stream of the link.
//!
//! The receiver asks, by the user's click on Fetch. The owner gives only a branch that is
//! in its own list of shared branches, at the commit it was shared at, and only to a
//! participant or the admin of that workspace. A computer fetches one branch at a time and
//! gives three at a time; one that asks when no place is free asks again by itself a few
//! times. A transfer has at most 200 MB and 10 minutes, with the free room of the disk
//! looked at first. The receiver writes the bytes into a file of its own, lets
//! `argus-projects` check and fetch it into a ref the receiver names itself
//! (`refs/argus/team/<member>/<branch>`), and the file is gone afterwards. Nothing here
//! touches a working tree.

use crate::host::Host;
use crate::proto::{Fetch, FetchAnswer};
use crate::records::{shared_record, Fetched, Rows, SharedRec};
use crate::team::{Inner, Transfer, ADMIN, PARTICIPANT};
use crate::text::random_hex;
use crate::{repo, ByteReader, Fingerprint, Stream};
use anyhow::{anyhow, bail, Context, Result};
use argus_projects::bundle::{
    bundle_create, bundle_fetch, check_branch, check_team_ref, have_ids, is_commit_id, BUNDLE_MAX, HAVE_MAX, TEAM_REFS,
};
use argus_projects::ProjectInfo;
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::Instant;

/// Room that must stay free on a disk beside what a transfer needs.
const SPARE: u64 = 64 * 1024 * 1024;
/// Branches the others may fetch from here at a time.
const SERVED: usize = 3;
/// How many times an owner that had no place is asked once more.
const RETRIES: u32 = 3;

/// A place for a transfer. Dropped, it gives the place back and takes the bundle file away.
struct Slot {
    inner: Arc<Inner>,
    /// For a branch that leaves this computer. The others are for one that comes.
    out: bool,
    file: Option<PathBuf>,
}

impl Slot {
    /// The one place for a branch this computer fetches.
    fn incoming(inner: &Arc<Inner>) -> Option<Slot> {
        let free = !inner.busy.swap(true, SeqCst);
        free.then(|| Slot::of(inner, false))
    }

    /// A place for a branch somebody fetches from here.
    fn outgoing(inner: &Arc<Inner>) -> Option<Slot> {
        let mut now = inner.serving.load(SeqCst);
        while now < SERVED {
            match inner.serving.compare_exchange(now, now + 1, SeqCst, SeqCst) {
                Ok(_) => return Some(Slot::of(inner, true)),
                Err(other) => now = other,
            }
        }
        None
    }

    fn of(inner: &Arc<Inner>, out: bool) -> Slot {
        Slot {
            inner: inner.clone(),
            out,
            file: None,
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
        match self.out {
            true => drop(self.inner.serving.fetch_sub(1, SeqCst)),
            false => self.inner.busy.store(false, SeqCst),
        }
    }
}

/// The folder for bundles on their way, private to the user.
pub(crate) fn tmp_dir(data_dir: &Path) -> Result<PathBuf> {
    let dir = data_dir.join(crate::identity::FOLDER).join("tmp");
    std::fs::create_dir_all(&dir).context("cannot make the folder for a transfer")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// A name no file has yet in that folder.
pub(crate) fn new_path(data_dir: &Path, front: &str) -> Result<PathBuf> {
    Ok(tmp_dir(data_dir)?.join(format!("{front}-{}.bundle", random_hex::<8>())))
}

/// A new private file at `path`.
pub(crate) fn new_file(path: &Path) -> Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path).context("cannot write the file of a transfer")
}

pub(crate) fn enough_room(dir: &Path, needed: u64) -> bool {
    // A disk that does not say how much room it has is not trusted with a transfer.
    repo::free_bytes(dir).is_some_and(|free| free >= needed.saturating_add(SPARE))
}

/// Why the owner's computer did not send, in words for the person. The owner sends a
/// word of a fixed list, never a text.
fn refusal(why: Option<&str>, branch: &str) -> String {
    match why {
        Some("busy") => "The other computer is busy with other branches. Try again in a moment.".to_string(),
        Some("not_shared") => format!("{branch} is no longer shared with you."),
        Some("moved") => {
            format!("{branch} has other commits now than when it was shared. Ask its owner to share it again.")
        }
        Some("too_large") => format!("{branch} is larger than 200 MB and cannot be fetched."),
        _ => "The other computer could not send the branch.".to_string(),
    }
}

fn too_long(branch: &str) -> String {
    format!("{branch} took too long to arrive and was given up. Try again.")
}

/// Copy `from` into `to`, and give up when that takes longer than `limit`: a receiver
/// that reads a little now and then does not hold its place for ever.
pub(crate) fn send_within(
    from: &mut impl Read,
    to: &mut impl Write,
    limit: std::time::Duration,
) -> std::io::Result<()> {
    let started = Instant::now();
    let mut part = vec![0u8; 64 * 1024];
    loop {
        let n = from.read(&mut part)?;
        if n == 0 {
            return Ok(());
        }
        if started.elapsed() > limit {
            return Err(std::io::Error::other("the transfer took too long"));
        }
        to.write_all(&part[..n])?;
    }
}

impl Inner {
    /// `POST team/workspaces/<id>/shared/<sid>/fetch`: start to fetch a teammate's branch.
    /// How it goes is in the workspace's answer under `transfer`.
    pub(crate) fn fetch(self: &Arc<Inner>, host: &Arc<dyn Host>, workspace: &str, shared: &str) -> Result<()> {
        let (owner, found, slug, project_id) = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            if !space.takes_part() {
                bail!("A viewer cannot fetch a branch. Ask the admin for the participant role.");
            }
            let found = space.shared.iter().find(|s| s.id() == shared).cloned();
            let found = found.ok_or_else(|| anyhow!("This branch is no longer shared."))?;
            let owner = Fingerprint::parse(&found.member).filter(|id| *id != space.me);
            let owner = owner.ok_or_else(|| anyhow!("This is your own branch."))?;
            if !space.live.get(&owner).is_some_and(|live| live.connected) {
                bail!(
                    "{} is not connected right now. The branch can be fetched while both computers are on the link.",
                    space.name_of(&owner)
                );
            }
            (owner, found, space.slug_of(&owner), space.first_project()?)
        };
        let project = Inner::project(&**host, &project_id)?;
        let Some(slot) = Slot::incoming(self) else {
            bail!("Another branch is on its way. Wait until it is done.");
        };
        self.progress(workspace, shared, Some(("fetching", 0, None)));
        let (inner, host) = (self.clone(), host.clone());
        let (w, s) = (workspace.to_string(), shared.to_string());
        let spawned = std::thread::Builder::new()
            .name("argus-team-fetch".to_string())
            .spawn(move || {
                let mut slot = slot;
                let outcome = inner.receive(&*host, &project, &w, owner, &found, &slug, &s, &mut slot);
                drop(slot);
                inner.fetched(&*host, &w, &s, outcome);
            });
        if spawned.is_err() {
            self.progress(workspace, shared, None);
            bail!("The fetch could not start.");
        }
        Ok(())
    }

    /// Say how the fetch of `shared` goes; `None` when it is over and went well.
    fn progress(&self, workspace: &str, shared: &str, now: Option<(&'static str, u64, Option<String>)>) {
        let mut st = self.state();
        let Some(space) = st.spaces.get_mut(workspace) else {
            return;
        };
        match now {
            Some((state, bytes, why)) => {
                space
                    .transfers
                    .insert(shared.to_string(), Transfer { state, bytes, why });
            }
            None => {
                space.transfers.remove(shared);
            }
        }
    }

    fn fetched(&self, host: &dyn Host, workspace: &str, shared: &str, outcome: Result<Fetched>) {
        match outcome {
            Err(why) => self.progress(workspace, shared, Some(("failed", 0, Some(format!("{why:#}"))))),
            Ok(fetched) => {
                self.progress(workspace, shared, None);
                let mut st = self.state();
                let Some(space) = st.spaces.get_mut(workspace) else {
                    return;
                };
                if let Some(kept) = space.shared.iter_mut().find(|s| s.id() == shared) {
                    kept.fetched = Some(fetched);
                    let record = shared_record(workspace, kept, host.now());
                    let _ = record.and_then(|record| Rows(host.store()).put(&[record]));
                }
            }
        }
    }

    /// Ask `owner` for a branch: its answer, and the stream the bytes come on. An owner that
    /// has no place for one more transfer is asked again after a while, a few times.
    fn ask_owner(&self, owner: &Fingerprint, ask: &Fetch, branch: &str) -> Result<(ByteReader, FetchAnswer)> {
        let lost = || anyhow!("The connection was lost while the branch was on its way.");
        let mut left = RETRIES;
        loop {
            let stream = self.link.open_stream(owner, ask).map_err(|error| anyhow!("{error}"))?;
            let Stream { mut reader, writer } = stream;
            // Nothing more is asked.
            let _ = writer.finish();
            let answer = reader
                .read_answer(self.pace.transfer)
                .map_err(|error| match error.kind() {
                    std::io::ErrorKind::TimedOut => anyhow!("{}", too_long(branch)),
                    _ => lost(),
                })?;
            let answer: FetchAnswer = serde_json::from_value(answer.ok_or_else(lost)?).map_err(|_| lost())?;
            let busy = !answer.ok && answer.why.as_deref() == Some("busy");
            if !busy || left == 0 || !self.pause(self.pace.retry) {
                return Ok((reader, answer));
            }
            left -= 1;
        }
    }

    /// Ask the owner, take the bundle into a file and let git fetch it into this
    /// computer's own ref for it.
    #[allow(clippy::too_many_arguments)]
    fn receive(
        &self,
        host: &dyn Host,
        project: &ProjectInfo,
        workspace: &str,
        owner: Fingerprint,
        shared: &SharedRec,
        slug: &str,
        id: &str,
        slot: &mut Slot,
    ) -> Result<Fetched> {
        // The names come from the owner: checked before anything is done with them.
        check_branch(&shared.branch)?;
        let dest = format!("{TEAM_REFS}{slug}/{}", shared.branch);
        check_team_ref(&dest)?;
        if !is_commit_id(&shared.head) {
            bail!("The shared branch names no commit.");
        }
        let ask = Fetch {
            t: "fetch".to_string(),
            w: workspace.to_string(),
            sid: shared.sid.clone(),
            have: have_ids(&project.root, 64),
            wait: true,
        };
        let (mut reader, answer) = self.ask_owner(&owner, &ask, &shared.branch)?;
        let lost = || anyhow!("The connection was lost while the branch was on its way.");
        if !answer.ok {
            bail!("{}", refusal(answer.why.as_deref(), &shared.branch));
        }
        if answer.head != shared.head {
            bail!("{}", refusal(Some("moved"), &shared.branch));
        }
        if answer.bytes == 0 || answer.bytes > BUNDLE_MAX {
            bail!("{}", refusal(Some("too_large"), &shared.branch));
        }
        // The file, a copy of its commits while they are checked, and the commits themselves.
        let needed = answer.bytes.saturating_mul(3);
        let path = new_path(&self.data_dir, "in")?;
        if !enough_room(&tmp_dir(&self.data_dir)?, needed) || !enough_room(&project.root, needed) {
            bail!("There is not enough free room on the disk to fetch {}.", shared.branch);
        }
        let mut file = new_file(&path)?;
        slot.file = Some(path.clone());
        let mut part = vec![0u8; 64 * 1024];
        let (mut got, mut told) = (0u64, 0u64);
        // An owner that sends a little now and then does not hold the one place for ever.
        let started = Instant::now();
        loop {
            let n = reader.read(&mut part).map_err(|_| lost())?;
            if n == 0 {
                break;
            }
            if started.elapsed() > self.pace.transfer {
                bail!("{}", too_long(&shared.branch));
            }
            got += n as u64;
            // Not one byte more than was announced, whatever the other side sends.
            if got > answer.bytes {
                bail!("The other computer sent more than it said. The branch was not fetched.");
            }
            file.write_all(&part[..n])
                .context("cannot write the file of a transfer")?;
            if got - told >= 1024 * 1024 {
                told = got;
                self.progress(workspace, id, Some(("fetching", got, None)));
            }
        }
        if got != answer.bytes {
            return Err(lost());
        }
        file.sync_all().ok();
        drop(file);
        self.progress(workspace, id, Some(("fetching", got, None)));
        // It verifies the bundle, checks every object, fetches without hooks, tags or
        // submodules, and deletes the file.
        bundle_fetch(&project.root, &path, &shared.branch, &dest, &shared.head)?;
        Ok(Fetched {
            name: dest,
            head: shared.head.clone(),
            at: host.now(),
        })
    }

    /// A member opened a stream: the one thing it can ask for is a branch this computer shares.
    pub(crate) fn serve_fetch(
        self: &Arc<Inner>,
        host: &Arc<dyn Host>,
        from: Fingerprint,
        header: Value,
        stream: Stream,
    ) {
        let (inner, host) = (self.clone(), host.clone());
        // Without a thread the stream is dropped, which refuses it.
        let _ = std::thread::Builder::new()
            .name("argus-team-send".to_string())
            .spawn(move || {
                let Stream { reader, mut writer } = stream;
                // Git can write for minutes. An asker that knows the word is told meanwhile
                // that the answer comes; any other gets the answer alone.
                let knows = header.get("wait").and_then(Value::as_bool) == Some(true);
                let tell = knows.then_some(inner.pace.wait);
                let bundled = writer.while_working(tell, || inner.bundle_for(&*host, from, header));
                let sent = match bundled {
                    Err(why) => writer.write_frame(&FetchAnswer {
                        ok: false,
                        why: Some(why.to_string()),
                        ..FetchAnswer::default()
                    }),
                    Ok((slot, head, bytes)) => {
                        let answer = FetchAnswer {
                            ok: true,
                            head,
                            bytes,
                            why: None,
                        };
                        let file = slot.file.as_deref().map(File::open);
                        let limit = inner.pace.transfer;
                        let copied = writer.write_frame(&answer).and_then(|()| match file {
                            Some(Ok(file)) => send_within(&mut file.take(bytes), &mut writer, limit),
                            _ => Err(std::io::Error::other("the bundle is gone")),
                        });
                        drop(slot);
                        copied
                    }
                };
                // A stream that is not ended well is an error at the receiver: half a bundle
                // never looks whole.
                if sent.is_ok() {
                    let _ = writer.finish();
                }
                drop(reader);
            });
    }

    /// The bundle of the branch a member asks for, or the word that says why not.
    fn bundle_for(
        self: &Arc<Inner>,
        host: &dyn Host,
        from: Fingerprint,
        header: Value,
    ) -> Result<(Slot, String, u64), &'static str> {
        let ask: Fetch = serde_json::from_value(header).map_err(|_| "failed")?;
        if ask.t != "fetch" || ask.have.len() > HAVE_MAX || !ask.have.iter().all(|id| is_commit_id(id)) {
            return Err("failed");
        }
        let (shared, project_id) = self.offered(&from, &ask)?;
        let mut slot = Slot::outgoing(self).ok_or("busy")?;
        let project = Inner::project(host, &project_id).map_err(|_| "failed")?;
        // `bundle_create` writes the file itself, and only one that is not there yet.
        let path = new_path(&self.data_dir, "out").map_err(|_| "failed")?;
        // The bundles that are written at the same moment do not fill the disk yet.
        let together = self.serving.load(SeqCst).max(1) as u64;
        if !enough_room(&self.data_dir, BUNDLE_MAX.saturating_mul(together)) {
            return Err("failed");
        }
        slot.file = Some(path.clone());
        #[cfg(test)]
        std::thread::sleep(self.pace.slow_bundle);
        let bundled = bundle_create(&project.root, &shared.branch, &ask.have, &path, BUNDLE_MAX);
        let bundled = bundled.map_err(|error| match format!("{error}").contains("too large") {
            true => "too_large",
            false => "failed",
        })?;
        // Git took its time: is it still on offer, and to this member?
        let (shared, _) = self.offered(&from, &ask)?;
        // Only the commit the owner looked at when sharing leaves this computer.
        if bundled.head != shared.head {
            return Err("moved");
        }
        Ok((slot, bundled.head, bundled.bytes))
    }

    /// The offer `ask` names and its project, when `from` may have it: only a participant or
    /// the admin of this workspace gets code, and only from a member that may share.
    fn offered(&self, from: &Fingerprint, ask: &Fetch) -> Result<(SharedRec, String), &'static str> {
        let st = self.state();
        let space = st.spaces.get(&ask.w).ok_or("not_shared")?;
        let member = space.members.get(from).filter(|member| !member.left);
        let role = member.map(|member| member.role.as_str());
        if !matches!(role, Some(PARTICIPANT | ADMIN)) || !space.takes_part() || *from == space.me {
            return Err("not_shared");
        }
        let me = space.me.hex();
        let shared = space.shared.iter().find(|s| s.member == me && s.sid == ask.sid);
        Ok((shared.cloned().ok_or("not_shared")?, space.rec.project_id.clone()))
    }
}

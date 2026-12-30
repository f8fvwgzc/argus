//! The commits of a branch of the workspace on their way: git bundles over byte streams.
//!
//! Only a participant or the admin gets some, only of a branch and a repository both are in,
//! and only commits that hang on the refs of that branch here. Which ones are asked for is
//! decided in [`crate::rule`]; here they are fetched and given, each in a thread of its own,
//! so nobody waits for a slow computer. The branches people share by hand
//! ([`crate::transfer`]) have places of their own, so neither waits for the other.

use crate::host::Host;
use crate::lanes::mover::{kind_of, lock, Mover};
use crate::lanes::world::Brought;
use crate::lanes::{is_lane_id, Movers};
use crate::proto::{FetchAnswer, LaneFetch};
use crate::repos::is_repo_id;
use crate::team::{complain_of, Inner};
use crate::transfer::{enough_room, new_file, new_path, send_within, tmp_dir};
use crate::{Fingerprint, Stream};
use anyhow::{anyhow, bail, Context, Result};
use argus_projects::bundle::{is_commit_id, lane_bundle, Bundled, BUNDLE_MAX, HAVE_MAX};
use argus_projects::lane::{self, Lane};
use argus_projects::ProjectInfo;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Commits that come from one member at a time.
const FROM_ONE: usize = 2;
/// Bundles this computer makes for one member at a time, and for all together.
const FOR_ONE: usize = 2;
const FOR_ALL: usize = 6;
/// After this long without a pass that takes it, a bundle that came is thrown away.
const KEPT: Duration = Duration::from_secs(300);
/// One that failed is asked for again after this long.
const REST: Duration = Duration::from_secs(5);

/// A commit of a branch in one repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct What {
    workspace: String,
    rid: String,
    lid: String,
    commit: String,
}

enum Way {
    Running(Fingerprint),
    /// The file with it and the commit it is of.
    Here(PathBuf, String, Instant),
    Failed(Instant),
}

/// The commits that are on their way to this computer, and those it gives away.
#[derive(Default)]
pub(crate) struct Coming {
    all: Mutex<HashMap<What, Way>>,
    /// How many streams each member has open here.
    given: Mutex<HashMap<Fingerprint, usize>>,
}

impl Coming {
    /// Throw away what nobody took.
    pub(crate) fn tidy(&self, all: bool) {
        lock(&self.all).retain(|_, way| match way {
            Way::Here(file, _, at) if all || at.elapsed() > KEPT => {
                let _ = std::fs::remove_file(file);
                false
            }
            Way::Failed(at) => at.elapsed() < KEPT,
            _ => true,
        });
    }
}

/// A place for one stream to a member. Dropped, it is free again and the file is gone.
struct Given<'a> {
    movers: &'a Movers,
    to: Fingerprint,
    file: Option<PathBuf>,
}

impl<'a> Given<'a> {
    fn new(movers: &'a Movers, to: Fingerprint) -> Option<Given<'a>> {
        let mut given = lock(&movers.coming.given);
        let mine = given.get(&to).copied().unwrap_or(0);
        if mine >= FOR_ONE || given.values().sum::<usize>() >= FOR_ALL {
            return None;
        }
        *given.entry(to).or_default() += 1;
        Some(Given { movers, to, file: None })
    }
}

impl Drop for Given<'_> {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
        let mut given = lock(&self.movers.coming.given);
        if let Some(n) = given.get_mut(&self.to) {
            *n -= 1;
            if *n == 0 {
                given.remove(&self.to);
            }
        }
    }
}

impl Inner {
    /// The bundle with `commit` from the computer `owner`, asked for by the pass of a
    /// repository. The first call begins it, and when it is there the thread is woken.
    pub(crate) fn bring(
        self: &Arc<Inner>,
        mover: &Arc<Mover>,
        lid: &str,
        owner: Fingerprint,
        commit: &str,
        have: &[String],
        project: &ProjectInfo,
    ) -> Brought {
        let what = What {
            workspace: mover.workspace.clone(),
            rid: mover.rid.clone(),
            lid: lid.to_string(),
            commit: commit.to_string(),
        };
        let mut all = lock(&self.movers.coming.all);
        match all.get(&what) {
            Some(Way::Running(_)) => return Brought::Coming,
            Some(Way::Here(file, head, _)) => {
                let brought = Brought::Bundle {
                    file: file.clone(),
                    head: head.clone(),
                };
                all.remove(&what);
                return brought;
            }
            Some(Way::Failed(at)) if at.elapsed() < REST.min(self.pace.check) => return Brought::No,
            Some(Way::Failed(_)) | None => {}
        }
        let running = all
            .values()
            .filter(|way| matches!(way, Way::Running(from) if *from == owner));
        if running.count() >= FROM_ONE {
            // The end of one of them wakes every repository.
            return Brought::Coming;
        }
        let (inner, project, have, asked) = (self.clone(), project.clone(), have.to_vec(), what.clone());
        let spawned = std::thread::Builder::new()
            .name("argus-team-commits".to_string())
            .spawn(move || {
                let got = inner.take_commits(&asked, &owner, &project, have);
                let way = match got {
                    Ok((file, head)) => Way::Here(file, head, Instant::now()),
                    Err(error) => {
                        complain_of("commits did not come", &asked.lid, kind_of(&format!("{error:#}")));
                        Way::Failed(Instant::now())
                    }
                };
                lock(&inner.movers.coming.all).insert(asked, way);
                inner.movers.poke_all();
            });
        match spawned {
            Ok(_) => {
                all.insert(what, Way::Running(owner));
                Brought::Coming
            }
            Err(_) => Brought::No,
        }
    }

    /// Ask `owner` and take the bundle into a file.
    fn take_commits(
        &self,
        what: &What,
        owner: &Fingerprint,
        project: &ProjectInfo,
        mut have: Vec<String>,
    ) -> Result<(PathBuf, String)> {
        // What everybody has, so that only the commits of the branch are sent.
        have.extend(lane::start_point(project, None));
        have.sort();
        have.dedup();
        have.truncate(HAVE_MAX);
        let ask = LaneFetch {
            t: "lane".to_string(),
            w: what.workspace.clone(),
            rid: what.rid.clone(),
            lid: what.lid.clone(),
            commit: what.commit.clone(),
            have,
            wait: true,
        };
        let mut left = 3;
        let (mut reader, answer) = loop {
            let stream = self.link.open_stream(owner, &ask).map_err(|error| anyhow!("{error}"))?;
            let Stream { mut reader, writer } = stream;
            let _ = writer.finish();
            let answer = reader
                .read_answer(self.pace.transfer)
                .context("the connection was lost")?;
            let answer = answer.ok_or_else(|| anyhow!("the other computer did not answer"))?;
            let answer: FetchAnswer = serde_json::from_value(answer).context("an answer that says nothing")?;
            let busy = !answer.ok && answer.why.as_deref() == Some("busy");
            if !busy || left == 0 || !self.pause(self.pace.retry) {
                break (reader, answer);
            }
            left -= 1;
        };
        if !answer.ok {
            // One word of a fixed list.
            let why = answer.why.unwrap_or_default();
            let why: String = why
                .chars()
                .filter(|c| c.is_ascii_lowercase() || *c == '_')
                .take(20)
                .collect();
            bail!("the other computer said no: {why}");
        }
        if !is_commit_id(&answer.head) || answer.bytes == 0 || answer.bytes > BUNDLE_MAX {
            bail!("the other computer gave an answer that cannot be");
        }
        // The file, a copy of its commits while they are checked, and the commits themselves.
        let needed = answer.bytes.saturating_mul(3);
        if !enough_room(&tmp_dir(&self.data_dir)?, needed) || !enough_room(&project.root, needed) {
            bail!("there is not enough free room on the disk");
        }
        let path = new_path(&self.data_dir, "commits")?;
        let taken = self.take_file(&mut reader, &path, answer.bytes);
        if let Err(error) = taken {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok((path, answer.head))
    }

    /// Exactly `bytes` bytes into the new file `path`.
    fn take_file(&self, reader: &mut impl Read, path: &std::path::Path, bytes: u64) -> Result<()> {
        let mut file = new_file(path)?;
        let started = Instant::now();
        let (mut part, mut got) = (vec![0u8; 64 * 1024], 0u64);
        loop {
            let n = reader.read(&mut part).context("the connection was lost")?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > bytes || started.elapsed() > self.pace.transfer {
                bail!("the other computer sent more than it said, or for too long");
            }
            file.write_all(&part[..n])
                .context("cannot write the file of a transfer")?;
        }
        if got != bytes {
            bail!("the connection was lost");
        }
        file.sync_all().ok();
        Ok(())
    }

    /// A member opened a stream and asks for commits of a branch. Called by the worker: it
    /// starts a thread and returns.
    pub(crate) fn serve_lane(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        from: Fingerprint,
        ask: LaneFetch,
        stream: Stream,
    ) {
        let (inner, host) = (self.clone(), host.clone());
        // Without a thread that answers the stream is dropped, which refuses it.
        let _ = std::thread::Builder::new()
            .name("argus-team-give".to_string())
            .spawn(move || {
                let Stream { reader, mut writer } = stream;
                let tell = ask.wait.then_some(inner.pace.wait);
                let bundled = writer.while_working(tell, || inner.give_commits(&*host, &from, &ask));
                let sent = match bundled {
                    Err(why) => writer.write_frame(&FetchAnswer {
                        why: Some(why.to_string()),
                        ..FetchAnswer::default()
                    }),
                    Ok((given, Bundled { head, bytes })) => {
                        let answer = FetchAnswer {
                            ok: true,
                            head,
                            bytes,
                            why: None,
                        };
                        let file = given.file.as_deref().map(File::open);
                        writer.write_frame(&answer).and_then(|()| match file {
                            Some(Ok(file)) => send_within(&mut file.take(bytes), &mut writer, inner.pace.transfer),
                            _ => Err(std::io::Error::other("the bundle is gone")),
                        })
                    }
                };
                // One that is not ended well is an error at the receiver.
                if sent.is_ok() {
                    let _ = writer.finish();
                }
                drop(reader);
            });
    }

    /// The bundle a member asks for, or the word that says why not.
    fn give_commits(
        &self,
        host: &dyn Host,
        from: &Fingerprint,
        ask: &LaneFetch,
    ) -> Result<(Given<'_>, Bundled), &'static str> {
        let known = ask.have.len() <= HAVE_MAX && ask.have.iter().all(|id| is_commit_id(id));
        if !known || !is_commit_id(&ask.commit) || !is_repo_id(&ask.rid) || !is_lane_id(&ask.lid) {
            return Err("failed");
        }
        let project_id = self.may_have(from, ask)?;
        let mut given = Given::new(&self.movers, *from).ok_or("busy")?;
        let project = self.project_here(host, &project_id).map_err(|_| "failed")?;
        let lane = Lane::new(&ask.w, &ask.lid).ok_or("failed")?;
        if !enough_room(&self.data_dir, BUNDLE_MAX) {
            return Err("failed");
        }
        let path = new_path(&self.data_dir, "out").map_err(|_| "failed")?;
        given.file = Some(path.clone());
        #[cfg(test)]
        std::thread::sleep(self.pace.slow_bundle);
        // It gives only a commit that hangs on the refs of this branch.
        let bundled = lane_bundle(&project.root, &lane, &ask.commit, &ask.have, &path, BUNDLE_MAX);
        let bundled = bundled.map_err(|_| "failed")?;
        // Git took its time: may the member still have it?
        self.may_have(from, ask)?;
        Ok((given, bundled))
    }

    /// The project here with the branch, when `from` may have its commits.
    fn may_have(&self, from: &Fingerprint, ask: &LaneFetch) -> Result<String, &'static str> {
        let st = self.state();
        let space = st.spaces.get(&ask.w).ok_or("no")?;
        if *from == space.me || !space.takes_part() || !space.has_a_part(from) {
            return Err("no");
        }
        space.lane_repo(&ask.rid, &ask.lid).ok_or("no")?;
        space.project_of(&ask.rid).map(str::to_string).ok_or("no")
    }
}

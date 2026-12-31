//! What members change right now: asked of the computer the changes are on, and answered here.
//!
//! A participant sees what is in the copies of a branch before anybody sends it: the files, and
//! the lines of one. Nothing of it is stored. The computer with the copy looks into its own
//! folder, leaves out what looks like a secret, and hides the values the daemon knows as
//! secret, before anything goes out. A viewer is told names and numbers, never code.
//!
//! Another folder of a member is its owner's alone. Who switched on that the others may look
//! into those shows them the lines of the files that git tracks there, and nothing else.
//!
//! The answer to a call of the local API comes from memory: a look runs on a thread of its
//! own, and the app asks again in a moment. One look serves everybody who asks within
//! [`FRESH`].

use crate::host::Host;
use crate::lanes::{copies, is_lane_id};
use crate::proto::{ChangesAnswer, ChangesAsk};
use crate::repo;
use crate::repos::is_repo_id;
use crate::rule::{Guest, Whose};
use crate::team::{Inner, Space};
use crate::text::{clean_line, clean_path, rfc3339};
use crate::{Fingerprint, Stream};
use anyhow::{anyhow, bail, Context, Result};
use argus_projects::live::{self, FileDiff, Files, Review};
use argus_projects::{lane, Call};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// So long one look is the answer for everybody who asks.
const FRESH: Duration = Duration::from_secs(2);
/// Older than this it is not what is there now: the app is told to ask again.
const OLD: Duration = Duration::from_secs(10);
/// Looks that are kept, and that run at a time for this computer's own user.
const KEPT: usize = 48;
const AT_ONCE: usize = 4;
/// Members that are answered at a time.
const SERVED: usize = 4;
/// Bytes of an answer.
const MOST: u64 = 8 * 1024 * 1024;

/// Whose files are asked for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Whom {
    Line,
    Copy(Fingerprint, Whose),
    /// Another folder of a member, by the name the others know it by.
    Tree(Fingerprint, String),
}

impl Whom {
    /// Whose computer has the folder.
    fn owner(&self) -> Option<Fingerprint> {
        match self {
            Whom::Line => None,
            Whom::Copy(owner, _) | Whom::Tree(owner, _) => Some(*owner),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Want {
    workspace: String,
    rid: String,
    /// Empty for a [`Whom::Tree`]: it belongs to no branch of the workspace.
    lid: String,
    whom: Whom,
    path: Option<String>,
}

/// What one look found.
#[derive(Debug, Clone, Default)]
struct Found {
    stamp: String,
    review: Option<Value>,
    diff: Option<Value>,
}

struct Look {
    /// A thread is at it.
    asking: bool,
    /// When the last one was over.
    at: Option<Instant>,
    clock: i64,
    used: Instant,
    found: Option<Found>,
    why: Option<String>,
}

/// The last looks, for the local API and for members who ask. Held for a moment only.
#[derive(Default)]
pub(crate) struct Changes {
    looks: BTreeMap<Want, Look>,
    /// Members that are answered now.
    serving: Vec<Fingerprint>,
}

impl Changes {
    /// Whether somebody looks at the changes in this copy of `me` now, here or on another
    /// computer.
    pub(crate) fn are_read(&self, me: &Fingerprint, copy: &copies::Key) -> bool {
        let is_it = |want: &Want| {
            let of_it = matches!(&want.whom, Whom::Copy(owner, whose) if owner == me && *whose == copy.whose);
            of_it && (&want.workspace, &want.rid, &want.lid) == (&copy.workspace, &copy.rid, &copy.lid)
        };
        let mut looks = self.looks.iter();
        looks.any(|(want, look)| look.used.elapsed() < OLD && is_it(want))
    }

    fn fresh(&self, want: &Want) -> Option<Result<Found, String>> {
        let look = self.looks.get(want)?;
        look.at.filter(|at| at.elapsed() < FRESH)?;
        Some(match (&look.found, &look.why) {
            (_, Some(why)) => Err(why.clone()),
            (found, None) => Ok(found.clone().unwrap_or_default()),
        })
    }

    fn keep(&mut self, want: &Want, found: Result<Found, String>, clock: i64) {
        let now = Instant::now();
        let old = self.looks.remove(want);
        let used = old.as_ref().map_or(now, |old| old.used);
        let (found, why) = match found {
            Ok(found) => (Some(found), None),
            // What its owner does not show any more is gone here too.
            Err(why) if matches!(want.whom, Whom::Tree(..)) => (None, Some(why)),
            // What was there before still stands there.
            Err(why) => (old.and_then(|old| old.found), Some(why)),
        };
        let look = Look {
            asking: false,
            at: Some(now),
            clock,
            used,
            found,
            why,
        };
        self.looks.insert(want.clone(), look);
        while self.looks.len() > KEPT {
            let oldest = self.looks.iter().filter(|(_, look)| !look.asking);
            let Some(oldest) = oldest.min_by_key(|(_, look)| look.used).map(|(want, _)| want.clone()) else {
                break;
            };
            self.looks.remove(&oldest);
        }
    }
}

/// A place for one answer to a member.
struct Serving<'a>(&'a Inner, Fingerprint);

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        let mut known = self.0.known();
        let serving = &mut known.lanes.changes.serving;
        if let Some(at) = serving.iter().position(|id| *id == self.1) {
            serving.remove(at);
        }
    }
}

/// Where a look goes on this computer.
struct Place {
    project_id: String,
    line: Option<String>,
    start: Option<String>,
    /// The folder of the copy, and its branch.
    folder: Option<(PathBuf, String)>,
}

impl Inner {
    /// `GET team/workspaces/<w>/diff`. `None`: there is no such call.
    pub(crate) fn diff_call(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        workspace: &str,
        call: &Call,
    ) -> Option<Result<Value>> {
        Some(self.diff_json(host, workspace, call))
    }

    fn diff_json(self: &Arc<Self>, host: &Arc<dyn Host>, workspace: &str, call: &Call) -> Result<Value> {
        let need = |key: &str| call.param(key).filter(|value| !value.is_empty());
        let rid = need("repo").ok_or_else(|| anyhow!("`repo` is missing."))?;
        let (branch, tree) = (need("branch"), need("worktree"));
        let of = need("of").unwrap_or_else(|| "line".to_string());
        let path = need("path");
        let have = need("have");
        let want = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, workspace)?;
            space.may_act()?;
            let member = |id: &str| {
                let id = Fingerprint::parse(id).filter(|id| space.has_a_part(id));
                id.ok_or_else(|| anyhow!("`of` names nobody who takes part here."))
            };
            let whom = match (of.as_str(), tree) {
                ("mine", Some(name)) => Whom::Tree(space.me, name),
                (id, Some(name)) => Whom::Tree(member(id)?, name),
                ("line", None) => Whom::Line,
                ("mine", None) => Whom::Copy(space.me, Whose::Own),
                ("agent", None) => Whom::Copy(space.me, Whose::Agent),
                (other, None) => match (other.strip_suffix(":agent"), other.strip_suffix(":guest")) {
                    (Some(id), _) => Whom::Copy(member(id)?, Whose::Agent),
                    (None, None) => Whom::Copy(member(other)?, Whose::Own),
                    (None, Some(id)) => {
                        let guest = Guest::of(id).ok_or_else(|| anyhow!("`of` names nobody who takes part here."))?;
                        let lid = branch.as_deref().unwrap_or_default();
                        let on = need("on").map(|on| member(&on)).transpose()?;
                        let on = on.or_else(|| space.host_of(&rid, lid, guest));
                        let on = on.ok_or_else(|| anyhow!("There is no copy of this branch."))?;
                        Whom::Copy(on, Whose::Guest(guest))
                    }
                },
            };
            let lid = match whom {
                Whom::Tree(..) => String::new(),
                _ => branch.ok_or_else(|| anyhow!("`branch` is missing."))?,
            };
            if !lid.is_empty() && space.lane_repo(&rid, &lid).is_none() {
                bail!("The branch is not in this repository.");
            }
            let is_here = || space.repos_now().iter().any(|repo| repo.told.rid == rid);
            if matches!(whom, Whom::Tree(..)) && !is_here() {
                bail!("The repository is not in this workspace.");
            }
            Want {
                workspace: workspace.to_string(),
                rid,
                lid,
                whom,
                path,
            }
        };
        let mut known = self.known();
        let changes = &mut known.lanes.changes;
        let running = changes.looks.values().filter(|look| look.asking).count();
        let now = Instant::now();
        let look = changes.looks.entry(want.clone()).or_insert_with(|| Look {
            asking: false,
            at: None,
            clock: 0,
            used: now,
            found: None,
            why: None,
        });
        look.used = now;
        let age = look.at.map(|at| at.elapsed());
        if age.is_none_or(|age| age >= FRESH) && !look.asking && running < AT_ONCE {
            let (inner, host, want) = (self.clone(), host.clone(), want.clone());
            let had = look.found.as_ref().map(|found| found.stamp.clone());
            let spawned = std::thread::Builder::new()
                .name("argus-team-changes".to_string())
                .spawn(move || {
                    let found = inner.find(&host, &want, had);
                    let clock = host.now();
                    inner.known().lanes.changes.keep(&want, found, clock);
                });
            look.asking = spawned.is_ok();
        }
        let state = match (&look.found, &look.why) {
            _ if age.is_none_or(|age| age >= OLD) => "asking",
            (_, Some(_)) => "failed",
            _ => "ready",
        };
        let found = look.found.clone().unwrap_or_default();
        let same = have.is_some_and(|have| !have.is_empty() && have == found.stamp);
        Ok(json!({
            "state": state,
            "why": look.why.as_ref().filter(|_| state == "failed"),
            "at": look.at.map(|_| rfc3339(look.clock)),
            "stamp": Some(&found.stamp).filter(|stamp| !stamp.is_empty()),
            "same": same,
            "review": found.review.filter(|_| !same),
            "diff": found.diff.filter(|_| !same),
        }))
    }

    /// Look here, or ask the computer that has it. On a thread of its own.
    fn find(self: &Arc<Self>, host: &Arc<dyn Host>, want: &Want, had: Option<String>) -> Result<Found, String> {
        let said = |error: anyhow::Error| format!("{error:#}");
        let me = self.me();
        let here = match want.whom.owner() {
            Some(owner) => owner == me,
            None => self.place_of(want).is_ok_and(|place| place.line.is_some()),
        };
        if here {
            return self.look_here(&**host, want).map_err(said);
        }
        let owner = match want.whom.owner() {
            Some(owner) => owner,
            None => {
                let st = self.state();
                let space = st.spaces.get(&want.workspace);
                let has_it = |space: &Space| {
                    let keeper = space
                        .keeper_now(&want.rid, &want.lid)
                        .map(|(id, _)| id)
                        .filter(|id| *id != me);
                    keeper.or_else(|| {
                        let mut others = space.others().map(|(id, _)| *id);
                        others.find(|id| {
                            let head = space.head_of(id, &want.rid, &want.lid);
                            head.is_some_and(|head| head.line.is_some())
                        })
                    })
                };
                let owner = space.and_then(has_it);
                owner.ok_or_else(|| "Nobody who has this branch is online now.".to_string())?
            }
        };
        self.ask_for_changes(&owner, want, had).map_err(said)
    }

    fn ask_for_changes(&self, owner: &Fingerprint, want: &Want, had: Option<String>) -> Result<Found> {
        let name = {
            let st = self.state();
            let space = st.spaces.get(&want.workspace);
            // An earlier Argus has no copies of guests.
            let need = match want.whom {
                Whom::Copy(_, Whose::Guest(_)) => crate::proto::KNOWS,
                _ => crate::proto::LANES,
            };
            let live = space
                .and_then(|space| space.live.get(owner))
                .filter(|live| live.connected);
            let name = space.map(|space| space.name_of(owner)).unwrap_or_default();
            if live.is_none_or(|live| live.told.v < need) {
                bail!("{name} is not online now.");
            }
            name
        };
        let (of, tree) = match &want.whom {
            Whom::Line => ("line", None),
            Whom::Copy(_, Whose::Own) => ("own", None),
            Whom::Copy(_, Whose::Agent) => ("agent", None),
            Whom::Copy(_, Whose::Guest(_)) => ("guest", None),
            Whom::Tree(_, name) => ("worktree", Some(name.clone())),
        };
        let guest = match &want.whom {
            Whom::Copy(_, Whose::Guest(guest)) => Some(guest.id().to_string()),
            _ => None,
        };
        let ask = ChangesAsk {
            guest,
            t: "changes".to_string(),
            w: want.workspace.clone(),
            rid: want.rid.clone(),
            of: of.to_string(),
            lid: Some(want.lid.clone()).filter(|lid| !lid.is_empty()),
            worktree: tree,
            path: want.path.clone(),
            have: had.clone(),
            wait: true,
        };
        let lost = || anyhow!("The connection to {name} was lost.");
        let mut left = 3;
        let (mut reader, answer) = loop {
            let stream = self.link.open_stream(owner, &ask).map_err(|_| lost())?;
            let Stream { mut reader, writer } = stream;
            let _ = writer.finish();
            let answer = reader
                .read_answer(self.pace.transfer)
                .map_err(|_| lost())?
                .ok_or_else(lost)?;
            let answer: ChangesAnswer = serde_json::from_value(answer).map_err(|_| lost())?;
            let busy = !answer.ok && answer.why.as_deref() == Some("busy");
            if !busy || left == 0 || !self.pause(self.pace.retry) {
                break (reader, answer);
            }
            left -= 1;
        };
        if !answer.ok {
            bail!("{}", refusal(answer.why.as_deref(), &name));
        }
        if answer.same && had.is_some() {
            let known = self.known();
            let known = known.lanes.changes.looks.get(want).and_then(|look| look.found.clone());
            return known.ok_or_else(lost);
        }
        let mut text = Vec::new();
        (&mut reader)
            .take(MOST + 1)
            .read_to_end(&mut text)
            .map_err(|_| lost())?;
        if text.len() as u64 > MOST {
            bail!("{name}'s computer sent more than fits.");
        }
        let answer: ChangesAnswer = serde_json::from_slice(&text).map_err(|_| lost())?;
        Ok(Found {
            stamp: clean_line(&answer.stamp, 100),
            // Read into what it has to be, and nothing else of it is taken.
            review: answer.review.map(clean_review).transpose()?,
            diff: answer.diff.map(|diff| clean_diff(diff, want)).transpose()?,
        })
    }

    /// The branch or the copy `want` names in this computer's records.
    fn place_of(&self, want: &Want) -> Result<Place> {
        let mut st = self.state();
        let space = crate::act::space_mut(&mut st, &want.workspace)?;
        let gone = || anyhow!("The branch is not here any more.");
        let repo = space.lane_repo(&want.rid, &want.lid).ok_or_else(gone)?;
        let start = Some(repo.k.start.clone()).filter(|start| !start.is_empty());
        let project_id = space.project_of(&want.rid).map(str::to_string);
        let now = space.lanes.now.get(&(want.rid.clone(), want.lid.clone()));
        let folder = match want.whom {
            Whom::Copy(_, whose) => copies::folder_of(space, &want.rid, &want.lid, whose),
            Whom::Line | Whom::Tree(..) => None,
        };
        Ok(Place {
            project_id: project_id.ok_or_else(|| anyhow!("The repository is not connected here."))?,
            line: now.and_then(|now| now.row.line.clone()),
            start,
            folder,
        })
    }

    /// One look for everybody who asks now.
    fn look_here(&self, host: &dyn Host, want: &Want) -> Result<Found> {
        if let Some(found) = self.known().lanes.changes.fresh(want) {
            return found.map_err(|why| anyhow!("{why}"));
        }
        if let Whom::Tree(_, name) = &want.whom {
            return self.look_in_tree(host, want, name);
        }
        let place = self.place_of(want)?;
        let project = self.project_here(host, &place.project_id)?;
        let root = &project.root;
        let mask_in = |path: &str, text: &str| host.mask(path, text);
        let path = want.path.as_deref();
        let mask = |text: &str| mask_in(path.unwrap_or("commit.md"), text);
        let line = place.line;
        if let Whom::Line = want.whom {
            let line = line.ok_or_else(|| anyhow!("Nobody has begun this branch here yet."))?;
            let base = lane::base_of(&project, &line)?.or(place.start);
            let base = base.ok_or_else(|| anyhow!("The branch has nothing in common with this repository."))?;
            return Ok(match path {
                None => {
                    let live = live::between(root, &base, &line, &mask)?;
                    Found {
                        stamp: live.stamp,
                        review: Some(serde_json::to_value(live.review)?),
                        diff: None,
                    }
                }
                Some(path) => Found {
                    stamp: format!("{}{}", &base[..12], &line[..12]),
                    review: None,
                    diff: Some(serde_json::to_value(live::between_file(
                        root, &base, &line, path, &mask,
                    )?)?),
                },
            });
        }
        let (folder, branch) = place
            .folder
            .ok_or_else(|| anyhow!("There is no copy of this branch."))?;
        let copy = lane::Copy {
            path: folder.clone(),
            branch: branch.clone(),
        };
        if let Some(other) = lane::look(&project, &copy)?.other_branch {
            bail!("Another branch is checked out in this copy: {other}.");
        }
        // What the copy has and the branch does not: files nobody sent, and commits that wait.
        let head = lane::heads_of(root, std::slice::from_ref(&branch))?.remove(&branch);
        let head = head.ok_or_else(|| anyhow!("The branch of this copy is gone."))?;
        let base = match &line {
            Some(line) => lane::meets(root, line, &head)?,
            None => place.start,
        };
        let base = base.unwrap_or(head);
        Ok(match path {
            None => {
                let live = live::live(root, &folder, &base, Files::All, &mask)?;
                Found {
                    stamp: live.stamp,
                    review: Some(serde_json::to_value(live.review)?),
                    diff: None,
                }
            }
            Some(path) => Found {
                stamp: live::stamp(root, &folder, &base, Files::All)?,
                review: None,
                diff: Some(serde_json::to_value(live::live_file(
                    root,
                    &folder,
                    &base,
                    Files::All,
                    path,
                    &mask,
                )?)?),
            },
        })
    }

    /// The same in the folder `name` of this computer's user, which is no copy of a branch: the
    /// lines that are changed there since its work began, whether they are committed or not.
    fn look_in_tree(&self, host: &dyn Host, want: &Want, name: &str) -> Result<Found> {
        let project_id = {
            let mut st = self.state();
            let space = crate::act::space_mut(&mut st, &want.workspace)?;
            space.project_of(&want.rid).map(str::to_string)
        };
        let project_id = project_id.ok_or_else(|| anyhow!("The repository is not connected here."))?;
        let project = self.project_here(host, &project_id)?;
        let trees = repo::by_name(&project);
        let folder = trees.iter().find(|(known, _)| known == name).map(|(_, folder)| *folder);
        let folder = folder.ok_or_else(|| anyhow!("This folder is not there any more."))?;
        let root = &project.root;
        // Without a default branch to compare with it is what nobody has committed.
        let base = lane::start_point(&project, None).unwrap_or_else(|_| "HEAD".to_string());
        let tracked = Files::Tracked;
        let Some(path) = want.path.as_deref() else {
            let live = live::live(root, folder, &base, tracked, &|text| host.mask("commit.md", text))?;
            let review = Review {
                worktree: name.to_string(),
                // What stands in front of a commit is not a line of a file.
                commits: Vec::new(),
                ..live.review
            };
            return Ok(Found {
                stamp: live.stamp,
                review: Some(serde_json::to_value(review)?),
                diff: None,
            });
        };
        let mask = |text: &str| host.mask(path, text);
        let diff = live::live_file(root, folder, &base, tracked, path, &mask)?;
        Ok(Found {
            stamp: live::stamp(root, folder, &base, tracked)?,
            review: None,
            diff: Some(serde_json::to_value(diff)?),
        })
    }

    /// A member opened a stream and asks what changes here. Called by the worker: it starts a
    /// thread and returns.
    ///
    /// The first frame of the answer says whether and which state it is. When there is
    /// something to show, the whole answer follows as JSON text up to the end of the stream:
    /// a long list of files does not fit into a frame.
    pub(crate) fn serve_changes(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        from: Fingerprint,
        ask: ChangesAsk,
        stream: Stream,
    ) {
        let (inner, host) = (self.clone(), host.clone());
        // Without a thread that answers the stream is dropped, which refuses it.
        let _ = std::thread::Builder::new()
            .name("argus-team-changes".to_string())
            .spawn(move || {
                let Stream { reader, mut writer } = stream;
                let tell = ask.wait.then_some(inner.pace.wait);
                let found = writer.while_working(tell, || inner.changes_for(&*host, &from, &ask));
                let refuse = |why: &str| ChangesAnswer {
                    why: Some(why.to_string()),
                    ..ChangesAnswer::default()
                };
                let sent = match found {
                    Err(why) => writer.write_frame(&refuse(why)),
                    Ok(found) => {
                        let same = ask.have.as_ref() == Some(&found.stamp);
                        let whole = ChangesAnswer {
                            ok: true,
                            same,
                            stamp: found.stamp.clone(),
                            review: found.review,
                            diff: found.diff,
                            why: None,
                        };
                        let text = serde_json::to_vec(&whole).unwrap_or_default();
                        let first = ChangesAnswer {
                            review: None,
                            diff: None,
                            ..whole
                        };
                        match text.len() as u64 > MOST {
                            true => writer.write_frame(&refuse("too_large")),
                            false => {
                                writer
                                    .write_frame(&first)
                                    .and_then(|()| if same { Ok(()) } else { writer.write_all(&text) })
                            }
                        }
                    }
                };
                if sent.is_ok() {
                    let _ = writer.finish();
                }
                drop(reader);
            });
    }

    /// What a member asks for, or the word that says why not.
    fn changes_for(&self, host: &dyn Host, from: &Fingerprint, ask: &ChangesAsk) -> Result<Found, &'static str> {
        let whom = match (ask.of.as_str(), &ask.worktree) {
            ("line", _) => Whom::Line,
            ("own", _) => Whom::Copy(self.me(), Whose::Own),
            ("agent", _) => Whom::Copy(self.me(), Whose::Agent),
            ("guest", _) => {
                let guest = ask.guest.as_deref().and_then(Guest::of);
                Whom::Copy(self.me(), Whose::Guest(guest.ok_or("no")?))
            }
            ("worktree", Some(name)) => Whom::Tree(self.me(), name.clone()),
            _ => return Err("no"),
        };
        let lid = match whom {
            Whom::Tree(..) => String::new(),
            _ => ask.lid.clone().filter(|lid| is_lane_id(lid)).ok_or("no")?,
        };
        let fits = |path: &String| path.len() <= 1_000 && clean_path(path).as_ref() == Some(path);
        if !is_repo_id(&ask.rid) || !ask.path.as_ref().is_none_or(fits) {
            return Err("no");
        }
        let want = Want {
            workspace: ask.w.clone(),
            rid: ask.rid.clone(),
            lid,
            whom,
            path: ask.path.clone(),
        };
        self.may_see(from, &want)?;
        let _place = {
            let mut known = self.known();
            let serving = &mut known.lanes.changes.serving;
            if serving.contains(from) || serving.len() >= SERVED {
                return Err("busy");
            }
            serving.push(*from);
            if let Some(look) = known.lanes.changes.looks.get_mut(&want) {
                look.used = Instant::now();
            }
            Serving(self, *from)
        };
        let found = self.look_here(host, &want);
        let clock = host.now();
        let kept = match &found {
            Ok(found) => Ok(found.clone()),
            Err(error) => Err(format!("{error:#}")),
        };
        self.known().lanes.changes.keep(&want, kept, clock);
        // Git took its time: may the member still see it?
        self.may_see(from, &want)?;
        found.map_err(|_| "failed")
    }

    fn may_see(&self, from: &Fingerprint, want: &Want) -> Result<(), &'static str> {
        let st = self.state();
        let space = st.spaces.get(&want.workspace).ok_or("no")?;
        let both = *from != space.me && space.takes_part() && space.has_a_part(from);
        let is_for_all = match &want.whom {
            Whom::Tree(_, name) => space.shows(&want.rid, name),
            _ => space.lane_repo(&want.rid, &want.lid).is_some(),
        };
        match both && is_for_all {
            true => Ok(()),
            false => Err("no"),
        }
    }
}

/// Why the other computer did not show it, in words for the person. It sends a word of a
/// fixed list, never a text.
fn refusal(why: Option<&str>, name: &str) -> String {
    match why {
        Some("busy") => format!("{name}'s computer is busy. Try it again in a moment."),
        Some("no") => format!("{name}'s computer does not show this."),
        Some("too_large") => format!("{name} changed more than can be shown here."),
        _ => format!("{name}'s computer could not look at the changes."),
    }
}

/// What another computer says of its files, in the form this one gives it: nothing that is
/// longer or other than that, and no name that leaves the repository.
fn clean_review(review: Value) -> Result<Value> {
    let mut review: Review = serde_json::from_value(review).context("The answer cannot be read.")?;
    review.worktree = clean_line(&review.worktree, 100);
    review.branch = review.branch.map(|branch| clean_line(&branch, 200));
    review.snapshot = None;
    review
        .files
        .retain(|file| clean_path(&file.path).as_ref() == Some(&file.path));
    for file in &mut review.files {
        file.not_shown = file.not_shown.as_ref().map(|why| clean_line(why, 200));
    }
    for commit in &mut review.commits {
        commit.subject = clean_line(&commit.subject, 300);
    }
    Ok(serde_json::to_value(review)?)
}

fn clean_diff(diff: Value, want: &Want) -> Result<Value> {
    let mut diff: FileDiff = serde_json::from_value(diff).context("The answer cannot be read.")?;
    diff.path = want.path.clone().unwrap_or_default();
    diff.not_shown = diff.not_shown.map(|why| clean_line(&why, 200));
    Ok(serde_json::to_value(diff)?)
}

//! The branches of a workspace that several computers work on: who knows what of them, who
//! puts the commits together, and the copies of this computer.
//!
//! What every member knows of a branch are small registers, each with a counter of its own:
//! its name and whether it is open, and for each repository who puts the commits together and
//! the pull request ([`WireLane`]). Of two values the one with the higher counter holds, and a
//! computer that learns a newer one tells it on, so a register gets to everybody over whoever
//! is there. Where a branch stands on a computer is told as well ([`WireHead`]), as a state
//! and not as an event: when it changes, to whoever comes, and again every minute.
//!
//! What has to happen with the commits is decided in [`crate::rule`]. One thread for each
//! connected repository runs it ([`mover`]). People and agents work in copies, folders of
//! their own ([`copies`]).

mod calls;
pub(crate) mod copies;
mod json;
pub(crate) mod mover;
mod pulls;
mod settle;
pub(crate) mod world;

pub(crate) use copies::CopySeen;
pub(crate) use mover::Movers;

use crate::agents::{LaneView, PullView};
use crate::host::{Agent, Host};
use crate::look::Known;
use crate::proto::{Msg, WireCopy, WireHead, WireKeeper, WireLane, WireLaneRepo, WirePull, WireStuck};
use crate::records::{lane_record, LaneRec, Refs, Rows, WorkspaceRec};
use crate::repos::is_repo_id;
use crate::rule::{self, short, Keeper, Other, Row, Stuck, View};
use crate::team::{complain, Inner, Space, Team, ADMIN, PARTICIPANT};
use crate::text::{clean_line, clean_path};
use crate::Fingerprint;
use anyhow::Result;
use argus_projects::bundle::is_commit_id;
use argus_projects::lane::{slug, Settling};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Branches of a workspace that are open at a time.
pub const OPEN_MAX: usize = 40;
/// Branches that are kept, closed ones among them.
const KEPT_MAX: usize = 2_000;
/// Repositories one branch is in.
const REPOS_MAX: usize = 40;
/// Seconds after which a closed branch is neither told nor taken any more.
const CLOSED_FOR: i64 = 30 * 86_400;
/// How far ahead of the one that is known a counter may be. Nobody makes so many changes while
/// a computer is away, and one that is near the end would leave no room for a next one.
const AHEAD: u64 = 1_000_000;
/// What is said about a closed branch, wherever somebody wants to go on in it.
pub(crate) const CLOSED: &str = "The branch is closed. Reopen it to go on.";
/// So many bytes of a list go into one message. The link takes a little more.
const PIECE: usize = 180 * 1024;
/// What is taken of one row of another computer.
const OPEN_TOLD: usize = 200;
const STUCK_TOLD: usize = 40;
const FILES_TOLD: usize = 20;
/// Longest reason another computer gives, in characters.
const WHY_CHARS: usize = 300;

/// What only this computer knows of a branch, kept in its record ([`LaneRec::here`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaneHere {
    /// By repository.
    pub repos: BTreeMap<String, RepoHere>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoHere {
    pub own: Option<CopyRec>,
    pub agent: Option<CopyRec>,
    /// Turns of the agent in a row that did not settle the conflict here.
    pub tries: u32,
    /// The agent does not settle it any more: the conflict there is now is for the person.
    pub by_hand: bool,
}

/// A copy of a branch: a worktree of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CopyRec {
    pub path: PathBuf,
    /// The local branch in it, `argus/fix-login`.
    pub branch: String,
    /// A conflict that is being settled in it. Written before the folder changes.
    pub settle: Option<Settling>,
    /// The agent settles it, and not the person.
    pub by_agent: bool,
    /// A turn of the agent began here, and none ended well since: what lies here is from it.
    pub turn: bool,
    /// Where the branch was when the last turn here ended.
    pub seen: Option<String>,
    /// Files that were not sent for a reason. They are no work that waits.
    pub left_out: Vec<String>,
}

impl CopyRec {
    pub(crate) fn copy(&self) -> argus_projects::lane::Copy {
        argus_projects::lane::Copy {
            path: self.path.clone(),
            branch: self.branch.clone(),
        }
    }
}

impl RepoHere {
    pub(crate) fn copy(&self, whose: rule::Whose) -> Option<&CopyRec> {
        match whose {
            rule::Whose::Own => self.own.as_ref(),
            rule::Whose::Agent => self.agent.as_ref(),
        }
    }

    pub(crate) fn copy_mut(&mut self, whose: rule::Whose) -> &mut Option<CopyRec> {
        match whose {
            rule::Whose::Own => &mut self.own,
            rule::Whose::Agent => &mut self.agent,
        }
    }
}

/// Repository and branch.
type Key = (String, String);

/// The branches of one workspace on this computer. [`Space::lanes`] holds it.
#[derive(Default)]
pub(crate) struct Lanes {
    pub all: BTreeMap<String, LaneRec>,
    /// Where each one stands here, as the last pass of its repository left it.
    pub now: BTreeMap<Key, Now>,
    /// The copies here, as the looker saw them. `true`: the agent's.
    pub seen: BTreeMap<(String, String, bool), CopySeen>,
    /// When everything was told the last time.
    told: Option<Instant>,
    /// The time of the last tick, in Unix seconds.
    clock: i64,
}

/// Where a branch stands in one repository of this computer.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Now {
    /// What the others are told.
    pub row: WireHead,
    /// Commits of the branch that its pull request does not have.
    pub behind: u32,
    /// When the last commit of the line was made, in Unix seconds.
    pub at: i64,
    pub own: Option<CopyAt>,
    pub agent: Option<CopyAt>,
    /// Why this computer cannot bring the branch up to date: a sentence for its user.
    pub trouble: Option<String>,
}

/// Where a copy stands to the line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CopyAt {
    pub head: String,
    /// The line has everything the copy has.
    pub in_line: bool,
    /// Why it could not go on to the line.
    pub stays: Option<String>,
}

/// What a member said of the branches on the connection there is now. It is forgotten when
/// that connection ends.
#[derive(Default)]
pub(crate) struct LanesTold {
    /// It said which repositories are connected there.
    pub repos: bool,
    /// By repository and branch.
    pub heads: BTreeMap<Key, WireHead>,
}

/// What the looker found out about the branches, for the answers of the local API. In
/// [`Known::lanes`].
#[derive(Default)]
pub(crate) struct LanesSeen {
    /// When the copies are looked at again; `None`: in the next round.
    next_look: Option<Instant>,
    /// When the looker was in each copy. It goes into one that is not among them in the next
    /// round.
    looked: HashMap<copies::Key, copies::Looked>,
    /// How often a new look was asked for.
    asked: u64,
    /// By project: whether a pull request could be opened, and into which branch.
    ready: BTreeMap<String, pulls::Ready>,
    /// When GitHub was asked last how the pull requests stand.
    pulls_asked: Option<Instant>,
    /// The answers to the last questions for changes.
    pub changes: crate::changes::Changes,
}

/// A branch as its name stands in a text: for `#name` and for the lists of an agent's turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaneName {
    pub lid: String,
    pub name: String,
    pub open: bool,
    /// The repositories it is in.
    pub repos: Vec<String>,
}

/// The id of the branch `name`, the same on every computer: two that make it at the same
/// moment make one branch.
pub(crate) fn lane_id(workspace: &str, name: &str) -> String {
    let hash = blake3::hash(format!("{workspace}:{}", name.to_lowercase()).as_bytes());
    format!("b_{}", &hash.to_hex()[..16])
}

pub(crate) fn is_lane_id(text: &str) -> bool {
    let hex = text.strip_prefix("b_").unwrap_or_default();
    hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The register of the wire as the rule reads it.
pub(crate) fn keeper_of(k: &WireKeeper) -> Keeper {
    Keeper {
        ver: k.ver,
        by: k.by.clone(),
        keeper: k.keeper.clone(),
        start: Some(k.start.clone()).filter(|start| !start.is_empty()),
    }
}

pub(crate) fn wire_keeper(k: &Keeper) -> WireKeeper {
    WireKeeper {
        ver: k.ver,
        by: k.by.clone(),
        keeper: k.keeper.clone(),
        start: k.start.clone().unwrap_or_default(),
    }
}

/// Whether the counter `new` holds over `old`. Each with who wrote it.
fn is_newer(new: (u64, &str), old: (u64, &str)) -> bool {
    new > old && new.0 <= old.0.saturating_add(AHEAD)
}

/// Take from `theirs` every register that is newer. The repositories that changed with it;
/// `None` when nothing is new.
fn take_newer(mine: &mut WireLane, theirs: WireLane) -> Option<BTreeSet<String>> {
    let mut changed = BTreeSet::new();
    let mut news = false;
    if is_newer((theirs.ver, &theirs.by), (mine.ver, &mine.by)) {
        news = true;
        *mine = WireLane {
            repos: std::mem::take(&mut mine.repos),
            ..WireLane {
                repos: Vec::new(),
                ..theirs.clone()
            }
        };
        changed.extend(mine.repos.iter().map(|repo| repo.rid.clone()));
    }
    for repo in theirs.repos {
        let at = match mine.repos.iter().position(|known| known.rid == repo.rid) {
            Some(at) => at,
            None if mine.repos.len() >= REPOS_MAX => continue,
            None => {
                mine.repos.push(WireLaneRepo {
                    rid: repo.rid.clone(),
                    ..WireLaneRepo::default()
                });
                mine.repos.len() - 1
            }
        };
        let known = &mut mine.repos[at];
        if is_newer((repo.k.ver, &repo.k.by), (known.k.ver, &known.k.by)) {
            known.k = repo.k;
            changed.insert(repo.rid.clone());
        }
        let old = known.p.as_ref().map_or((0, ""), |p| (p.ver, p.by.as_str()));
        if repo.p.as_ref().is_some_and(|p| is_newer((p.ver, &p.by), old)) {
            known.p = repo.p;
            changed.insert(repo.rid);
        }
    }
    (news || !changed.is_empty()).then_some(changed)
}

/// A branch another computer tells of, when everything in it is what it should be.
fn clean_lane(workspace: &str, lane: WireLane, now: i64) -> Option<WireLane> {
    let member = |id: &str| Fingerprint::parse(id).is_some_and(|parsed| parsed.hex() == id);
    // Nothing of a name reaches a ref, a path or a command that this computer would not have
    // made of it itself, and nobody gives a branch the id of another one.
    let named = slug(&lane.name).as_ref() == Some(&lane.name) && lane.lid == lane_id(workspace, &lane.name);
    if !named || lane.ver == 0 || !member(&lane.by) || !member(&lane.made_by) || lane.repos.len() > REPOS_MAX {
        return None;
    }
    let mut repos: Vec<WireLaneRepo> = Vec::new();
    for repo in lane.repos {
        let k = &repo.k;
        let fits = is_repo_id(&repo.rid)
            && (k.ver == 0 || member(&k.by))
            && k.keeper.as_deref().is_none_or(member)
            && (k.start.is_empty() || is_commit_id(&k.start));
        if !fits || repos.iter().any(|known| known.rid == repo.rid) {
            return None;
        }
        let pull = repo.p.filter(|p| {
            let state = matches!(p.state.as_str(), "open" | "merged" | "closed");
            let number = (1..=u64::from(u32::MAX)).contains(&p.number);
            p.ver > 0 && member(&p.by) && member(&p.who) && state && number && is_commit_id(&p.head)
        });
        repos.push(WireLaneRepo { p: pull, ..repo });
    }
    Some(WireLane {
        made_at: lane.made_at.clamp(0, now + 300),
        at: lane.at.clamp(0, now + 300),
        repos,
        ..lane
    })
}

/// A row another computer tells, with everything dropped that is not what it should be.
fn clean_head(head: WireHead) -> Option<WireHead> {
    let member = |id: &str| id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !is_lane_id(&head.lid) {
        return None;
    }
    let mut open = head.open;
    open.retain(|(id, commit)| member(id) && is_commit_id(commit));
    open.truncate(OPEN_TOLD);
    let stuck = head
        .stuck
        .into_iter()
        .filter(|stuck| member(&stuck.member) && is_commit_id(&stuck.commit));
    let stuck = stuck.take(STUCK_TOLD).map(|stuck| WireStuck {
        files: stuck
            .files
            .iter()
            .filter_map(|file| clean_path(file))
            .take(FILES_TOLD)
            .collect(),
        why: stuck
            .why
            .map(|why| clean_line(&why, WHY_CHARS))
            .filter(|why| !why.is_empty()),
        ..stuck
    });
    Some(WireHead {
        line: head.line.filter(|line| is_commit_id(line)),
        open,
        stuck: stuck.collect(),
        files: head.files.min(1_000_000),
        ahead: head.ahead.min(1_000_000),
        ..head
    })
}

/// `rows` in as few messages as the link takes.
fn in_pieces<T: Serialize>(rows: Vec<T>, of: impl Fn(Vec<T>) -> Msg) -> Vec<Msg> {
    let (mut out, mut piece, mut size) = (Vec::new(), Vec::new(), 0);
    for row in rows {
        let bytes = serde_json::to_vec(&row).map_or(0, |row| row.len());
        if size + bytes > PIECE && !piece.is_empty() {
            out.push(of(std::mem::take(&mut piece)));
            size = 0;
        }
        size += bytes;
        piece.push(row);
    }
    if !piece.is_empty() {
        out.push(of(piece));
    }
    out
}

impl Space {
    /// The branches of the workspace by their names, open ones and closed ones.
    pub(crate) fn lane_names(&self) -> Vec<LaneName> {
        let all = self.lanes.all.values().map(|lane| LaneName {
            lid: lane.told.lid.clone(),
            name: lane.told.name.clone(),
            open: lane.told.open,
            repos: self.places_of(&lane.told).map(|repo| repo.rid.clone()).collect(),
        });
        all.collect()
    }

    /// The branch in the repositories that are in the workspace.
    fn places_of<'a>(&'a self, lane: &'a WireLane) -> impl Iterator<Item = &'a WireLaneRepo> {
        lane.repos.iter().filter(|repo| !self.is_gone(&repo.rid))
    }

    /// Whether every repository of the branch was taken out of the workspace.
    pub(crate) fn is_nowhere(&self, lane: &WireLane) -> bool {
        !lane.repos.is_empty() && lane.repos.iter().all(|repo| self.is_gone(&repo.rid))
    }

    /// The member whose id begins with `id`, this computer's among them.
    pub(crate) fn member_of(&self, id: &str) -> Option<Fingerprint> {
        let mut found = self.members.keys().filter(|member| short(&member.hex()) == id);
        found.next().copied()
    }

    /// A participant or the admin, as the list says it now.
    pub(crate) fn has_a_part(&self, member: &Fingerprint) -> bool {
        match *member == self.me {
            true => self.takes_part(),
            false => {
                let there = self.members.get(member).is_some_and(|rec| !rec.left);
                there && matches!(self.role_of(member), ADMIN | PARTICIPANT)
            }
        }
    }

    pub(crate) fn lane_repo(&self, rid: &str, lid: &str) -> Option<&WireLaneRepo> {
        let lane = self.lanes.all.get(lid)?;
        lane.told.repos.iter().find(|repo| repo.rid == rid)
    }

    pub(crate) fn repo_here(&self, rid: &str, lid: &str) -> Option<&RepoHere> {
        self.lanes.all.get(lid)?.here.repos.get(rid)
    }

    /// What `member` told of the branch on this connection, when the repository is connected
    /// on its computer.
    pub(crate) fn head_of(&self, member: &Fingerprint, rid: &str, lid: &str) -> Option<&WireHead> {
        let live = self.live.get(member).filter(|live| live.connected)?;
        if !live.here.iter().any(|here| here == rid) {
            return None;
        }
        live.told.lanes.heads.get(&(rid.to_string(), lid.to_string()))
    }

    /// `member` is there, and says nothing of the branches of `rid`: its Argus is an earlier
    /// one, or it told which repositories are connected there without this one.
    pub(crate) fn never_tells(&self, member: &Fingerprint, rid: &str) -> bool {
        let live = self.live.get(member).filter(|live| live.connected);
        live.is_some_and(|live| match live.told.v {
            0 => false,
            1 => true,
            _ => live.told.lanes.repos && !live.here.iter().any(|here| here == rid),
        })
    }

    /// Everything the rule is told of the branch `lid` in the repository `rid`.
    fn lane_view_for_rule(&self, rid: &str, lid: &str, merges: bool) -> Option<View> {
        let repo = self.lane_repo(rid, lid)?;
        let mut others = BTreeMap::new();
        for (id, _) in self.others() {
            let live = self.live.get(id).filter(|live| live.connected);
            let row = self.head_of(id, rid, lid).map(|head| Row {
                can: head.can,
                line: head.line.clone(),
                open: head.open.clone(),
                stuck: Vec::new(),
            });
            let other = Other {
                takes: self.has_a_part(id),
                connected: live.is_some(),
                row,
                never: self.never_tells(id, rid),
            };
            others.insert(short(&id.hex()).to_string(), other);
        }
        Some(View {
            me: self.me.hex(),
            takes: self.takes_part(),
            merges,
            others,
            keeper: keeper_of(&repo.k),
        })
    }

    /// The keeper of the branch, when it takes part and tells a line now. This computer too.
    pub(crate) fn keeper_now(&self, rid: &str, lid: &str) -> Option<(Fingerprint, &WireHead)> {
        let keeper = self.lane_repo(rid, lid)?.k.keeper.as_deref()?;
        let keeper = Fingerprint::parse(keeper).filter(|id| self.has_a_part(id))?;
        let head = match keeper == self.me {
            true => &self.lanes.now.get(&(rid.to_string(), lid.to_string()))?.row,
            false => self.head_of(&keeper, rid, lid)?,
        };
        (head.can && head.line.is_some()).then_some((keeper, head))
    }

    /// What does not fit into the branch, as its keeper says it.
    pub(crate) fn stuck_now(&self, rid: &str, lid: &str) -> &[WireStuck] {
        self.keeper_now(rid, lid).map_or(&[], |(_, head)| head.stuck.as_slice())
    }

    /// Whether the agent of `member` settles a conflict of its own in this branch: its owner
    /// lets it change code, and it did not give up.
    pub(crate) fn settles_itself(&self, member: &Fingerprint, rid: &str, lid: &str) -> bool {
        let level = self.agent_of(member).map(|agent| agent.level.as_str());
        let gave_up = *member == self.me && self.repo_here(rid, lid).is_some_and(|here| here.by_hand);
        matches!(level, Some("changes" | "pulls")) && !gave_up
    }

    /// Commit and files of each conflict that waits for this computer. `by_agent`: only those
    /// that its agent settles, or only those for the person.
    pub(crate) fn conflicts_of_mine(&self, rid: &str, lid: &str, by_agent: bool) -> Vec<(String, Vec<String>)> {
        let me = self.me.hex();
        if self.settles_itself(&self.me, rid, lid) != by_agent {
            return Vec::new();
        }
        let mine = self.stuck_now(rid, lid).iter();
        let mine = mine.filter(|stuck| stuck.member == short(&me) && stuck.why.is_none());
        mine.map(|stuck| (stuck.commit.clone(), stuck.files.clone())).collect()
    }

    /// The sentence of a fact of the kind `branch`, `pull` or `conflict` that `author` posted,
    /// made from the checked `refs` alone. `None` drops the post.
    pub(crate) fn lane_fact(&self, author: Fingerprint, kind: &str, refs: &Refs) -> Option<String> {
        let lid = refs.lane.as_ref()?;
        let lane = self.lanes.all.get(lid);
        let name = match lane {
            Some(lane) => lane.told.name.clone(),
            None => refs.name.clone().filter(|name| slug(name).as_ref() == Some(name))?,
        };
        let named = refs
            .repo
            .as_ref()
            .map(|rid| self.repo_name(rid))
            .filter(|repo| !repo.is_empty());
        let at = named.as_ref().map(|repo| format!(" in {repo}")).unwrap_or_default();
        let member = || {
            let id = refs.member.as_deref().and_then(Fingerprint::parse);
            let name = self.name_of(&id.unwrap_or(author));
            (!name.is_empty()).then_some(name)
        };
        let number = refs
            .pull
            .as_ref()
            .and_then(|pulls| pulls.first())
            .map(|pull| pull.number);
        match (kind, refs.what.as_deref()?) {
            ("branch", "made") => {
                let mut names = self.repo_names();
                let repos = lane.map(|lane| lane.told.repos.as_slice()).unwrap_or_default();
                let repos: Vec<String> = repos.iter().filter_map(|repo| names.remove(&repo.rid)).collect();
                Some(match in_words(&repos) {
                    Some(repos) => format!("Made the branch #{name} in {repos}."),
                    None => format!("Made the branch #{name}."),
                })
            }
            ("branch", "added") => Some(format!("Added {} to the branch #{name}.", named?)),
            ("branch", "closed") => Some(format!("Closed the branch #{name}.")),
            ("branch", "opened") => Some(format!("Opened the branch #{name} again.")),
            ("pull", "draft") => Some(format!("Opened pull request {} for #{name}{at}, as a draft.", number?)),
            ("pull", "opened") => Some(format!("Opened pull request {} for #{name}{at}.", number?)),
            ("pull", state @ ("merged" | "closed")) => {
                Some(format!("Pull request {} for #{name}{at} is {state}.", number?))
            }
            ("conflict", what @ ("agent" | "person")) => {
                let member = member()?;
                let files = match refs.files? {
                    1 => "1 file".to_string(),
                    n => format!("{n} files"),
                };
                let who = match what {
                    "agent" => format!("{member}'s agent fixes it."),
                    _ => format!("{member} has to fix it."),
                };
                Some(format!(
                    "#{name}{at}: changes of {member} and of the team touch the same lines in {files}. {who}"
                ))
            }
            ("conflict", "settled") => Some(format!("#{name}{at}: the conflict is fixed.")),
            // The agent of a member gave it up: it tried twice, was stopped, or could not begin.
            ("conflict", "twice") => Some(format!("#{name}{at}: {} fixes the conflict by hand.", member()?)),
            _ => None,
        }
    }

    /// How many branches are open, and how many conflicts wait for this computer's user.
    pub(crate) fn lane_counts(&self) -> (usize, usize) {
        let open: Vec<&LaneRec> = self.lanes.all.values().filter(|lane| lane.told.open).collect();
        let of = |lane: &LaneRec| {
            let repos = lane.told.repos.iter();
            let counts = repos.map(|repo| self.conflicts_of_mine(&repo.rid, &lane.told.lid, false).len());
            counts.sum::<usize>()
        };
        (open.len(), open.iter().map(|lane| of(lane)).sum())
    }

    /// This computer's copies in the repository `rid`, for the others.
    pub(crate) fn copies_told(&self, rid: &str) -> Vec<WireCopy> {
        let mut out = Vec::new();
        for lane in self.lanes.all.values().filter(|lane| lane.told.open) {
            let Some(here) = lane.here.repos.get(rid) else {
                continue;
            };
            for (whose, rec) in [(false, &here.own), (true, &here.agent)] {
                let lid = lane.told.lid.clone();
                let key = (rid.to_string(), lid.clone(), whose);
                let Some(seen) = self.lanes.seen.get(&key).filter(|_| rec.is_some()) else {
                    continue;
                };
                out.push(WireCopy {
                    lid,
                    agent: whose,
                    state: seen.state().to_string(),
                    files: seen.dirty,
                    paths: seen.paths.clone(),
                });
            }
        }
        out
    }

    /// The branches for a turn of this computer's agent, the newest first.
    pub(crate) fn lane_views(&self, _known: &Known) -> Vec<LaneView> {
        let mut lanes: Vec<&LaneRec> = self.lanes.all.values().collect();
        lanes.sort_by_key(|lane| (!lane.told.open, std::cmp::Reverse(lane.told.at)));
        let view = |lane: &&LaneRec| {
            let told = &lane.told;
            let mut view = LaneView {
                lid: told.lid.clone(),
                name: told.name.clone(),
                open: told.open,
                made_by: told.made_by.clone(),
                ..LaneView::default()
            };
            for repo in self.places_of(told) {
                view.repos.push(repo.rid.clone());
                view.commits += self.numbers_of(&repo.rid, &told.lid).1;
                view.pulls.extend(repo.p.as_ref().map(|pull| PullView {
                    rid: repo.rid.clone(),
                    number: pull.number,
                    state: pull.state.clone(),
                }));
                let mine = self.conflicts_of_mine(&repo.rid, &told.lid, true);
                view.conflicts
                    .extend(mine.into_iter().map(|(_, files)| (repo.rid.clone(), files)));
            }
            view
        };
        lanes.iter().map(view).collect()
    }

    /// Files the branch changes and commits it adds: as this computer counted, else as the
    /// keeper or whoever is there says.
    pub(crate) fn numbers_of(&self, rid: &str, lid: &str) -> (u32, u32) {
        let mine = self
            .lanes
            .now
            .get(&(rid.to_string(), lid.to_string()))
            .map(|now| &now.row);
        let mine = mine.filter(|row| row.line.is_some());
        let told = || {
            let keeper = self.keeper_now(rid, lid).map(|(_, head)| head);
            let any = || {
                let mut heads = self.others().filter_map(|(id, _)| self.head_of(id, rid, lid));
                heads.find(|head| head.line.is_some())
            };
            keeper.or_else(any)
        };
        mine.or_else(told).map_or((0, 0), |row| (row.files, row.ahead))
    }

    /// Whether `lane` is told and taken: open, or closed not long ago.
    fn is_alive(lane: &WireLane, now: i64) -> bool {
        lane.open || lane.at > now - CLOSED_FOR
    }

    fn lanes_msgs(&self, lanes: Vec<WireLane>) -> Vec<Msg> {
        let w = self.id().to_string();
        in_pieces(lanes, |list| Msg::Lanes { w: w.clone(), list })
    }

    /// Everything others are told of the branches in the repository `rid`.
    fn heads_msgs(&self, rid: &str) -> Vec<Msg> {
        let rows = self.lanes.now.iter().filter(|((repo, _), _)| repo == rid);
        let rows: Vec<WireHead> = rows.map(|(_, now)| now.row.clone()).collect();
        self.heads_msg_of(rid, rows)
    }

    fn heads_msg_of(&self, rid: &str, rows: Vec<WireHead>) -> Vec<Msg> {
        let w = self.id().to_string();
        in_pieces(rows, |list| Msg::Heads {
            w: w.clone(),
            rid: rid.to_string(),
            list,
        })
    }

    /// Everything this computer tells of the branches.
    fn told_again(&self) -> Vec<Msg> {
        let now = self.lanes.clock;
        let alive = self.lanes.all.values().filter(|lane| Space::is_alive(&lane.told, now));
        let mut out = self.lanes_msgs(alive.map(|lane| lane.told.clone()).collect());
        for (rid, _) in self.connected() {
            out.extend(self.heads_msgs(&rid));
        }
        out
    }
}

/// `web`, `web and api`, `web, api and deploy`.
/// A reason that the part for git gives as the end of a sentence, as a sentence of its own.
pub(crate) fn sentence(why: &str) -> String {
    let why = why.trim();
    let first = why.split(' ').next().unwrap_or_default();
    // Not the name of a branch or of a file.
    let is_word = !first.is_empty() && first.bytes().all(|b| b.is_ascii_lowercase());
    let mut text = match is_word {
        true => first[..1].to_uppercase() + &why[1..],
        false => why.to_string(),
    };
    if !text.is_empty() && !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

fn in_words(names: &[String]) -> Option<String> {
    let (last, front) = names.split_last()?;
    Some(match front.is_empty() {
        true => last.clone(),
        false => format!("{} and {last}", front.join(", ")),
    })
}

// Called with the state held, by the worker or by the thread that reads the store. Records and
// memory only: no git and no waiting.
impl Inner {
    /// The stored branches of the workspace `rec`, as Argus starts.
    pub(crate) fn load_lanes(&self, host: &dyn Host, rec: &WorkspaceRec) -> Lanes {
        let stored = Rows(host.store()).lanes(&rec.life()).unwrap_or_else(|_| {
            complain("the branches of a workspace could not be read");
            Vec::new()
        });
        let all = stored.into_iter().map(|lane| (lane.told.lid.clone(), lane));
        Lanes {
            all: all.collect(),
            clock: host.now(),
            ..Lanes::default()
        }
    }

    /// Store the branch as `change` makes it. When that cannot be stored nothing is changed:
    /// what the others are told, and what a folder is moved for, is always in the record.
    pub(crate) fn change_lane(
        &self,
        host: &dyn Host,
        space: &mut Space,
        lid: &str,
        change: impl FnOnce(&mut LaneRec),
    ) -> Result<()> {
        let Some(lane) = space.lanes.all.get(lid) else {
            anyhow::bail!("This branch is not in the workspace.");
        };
        let mut next = lane.clone();
        change(&mut next);
        if next == *lane {
            return Ok(());
        }
        let record = lane_record(&space.rec.life(), &next, host.now())?;
        Rows(host.store()).put(&[record])?;
        space.lanes.all.insert(lid.to_string(), next);
        Ok(())
    }

    /// Close the branch `lid`, or open it again, for everybody.
    fn set_open(&self, host: &dyn Host, space: &mut Space, lid: &str, open: bool) -> Result<()> {
        let (me, now) = (space.me.hex(), host.now());
        self.change_lane(host, space, lid, |lane| {
            lane.told.ver = lane.told.ver.saturating_add(1);
            lane.told.by = me;
            lane.told.open = open;
            lane.told.at = now;
        })?;
        self.tell_lane(space, lid);
        Ok(())
    }

    /// A repository was taken out of the workspace: the open branches that were only there are
    /// closed. One that is in other repositories too goes on in those.
    pub(crate) fn close_nowhere(&self, host: &dyn Host, space: &mut Space) {
        let open = space.lanes.all.values().filter(|lane| lane.told.open);
        let over: Vec<String> = open
            .filter(|lane| space.is_nowhere(&lane.told))
            .map(|lane| lane.told.lid.clone())
            .collect();
        for lid in over {
            if self.set_open(host, space, &lid, false).is_err() {
                complain("the branches of a workspace could not be stored");
            }
        }
    }

    /// Tell everybody what is known of the branch `lid`.
    pub(crate) fn tell_lane(&self, space: &Space, lid: &str) {
        if let Some(lane) = space.lanes.all.get(lid) {
            for msg in space.lanes_msgs(vec![lane.told.clone()]) {
                self.broadcast_known(space, &msg);
            }
        }
    }

    pub(crate) fn on_lanes(&self, host: &dyn Host, space: &mut Space, from: Fingerprint, list: Vec<WireLane>) {
        if !space.has_a_part(&from) {
            return;
        }
        let now = host.now();
        // The rows of one message are stored together: the state is held while they are.
        let mut rows = BTreeMap::new();
        let mut before: Vec<(String, Option<LaneRec>)> = Vec::new();
        let mut moved: BTreeSet<String> = BTreeSet::new();
        for lane in list {
            let Some(theirs) = clean_lane(space.id(), lane, now).filter(|lane| Space::is_alive(lane, now)) else {
                continue;
            };
            let lid = theirs.lid.clone();
            let known = space.lanes.all.get(&lid).cloned();
            let mut next = known.clone().unwrap_or_default();
            if known.as_ref().is_some_and(|known| !known.told.open) && theirs.open {
                let open = space.lanes.all.values().filter(|lane| lane.told.open).count();
                if open >= 2 * OPEN_MAX {
                    continue;
                }
            }
            if known.is_none() {
                let open = space.lanes.all.values().filter(|lane| lane.told.open).count();
                if space.lanes.all.len() >= KEPT_MAX || theirs.open && open >= 2 * OPEN_MAX {
                    continue;
                }
                next.told.lid = lid.clone();
            }
            let Some(changed) = take_newer(&mut next.told, theirs) else {
                continue;
            };
            // One that has only repositories and no name is not known here yet.
            if next.told.ver == 0 {
                continue;
            }
            let Ok(row) = lane_record(&space.rec.life(), &next, now) else {
                complain("a branch of a workspace could not be stored");
                continue;
            };
            rows.insert(lid.clone(), row);
            before.push((lid.clone(), space.lanes.all.insert(lid, next)));
            moved.extend(changed);
        }
        if rows.is_empty() {
            return;
        }
        let (lids, rows): (Vec<String>, Vec<_>) = rows.into_iter().unzip();
        if Rows(host.store()).put(&rows).is_err() {
            complain("the branches of a workspace could not be stored");
            // They come again. Nothing here may say more than the records do.
            for (lid, old) in before.into_iter().rev() {
                match old {
                    Some(old) => space.lanes.all.insert(lid, old),
                    None => space.lanes.all.remove(&lid),
                };
            }
            return;
        }
        for rid in &moved {
            self.poke(space.id(), rid);
        }
        // Whoever told it need not be connected to everybody.
        let news = lids.iter().filter_map(|lid| space.lanes.all.get(lid));
        for msg in space.lanes_msgs(news.map(|lane| lane.told.clone()).collect()) {
            self.broadcast_known(space, &msg);
        }
    }

    pub(crate) fn on_heads(
        &self,
        host: &dyn Host,
        space: &mut Space,
        from: Fingerprint,
        rid: String,
        list: Vec<WireHead>,
    ) {
        if !space.has_a_part(&from) || !is_repo_id(&rid) {
            return;
        }
        let known: BTreeSet<String> = space.lanes.all.keys().cloned().collect();
        let Some(live) = space.live.get_mut(&from).filter(|live| live.connected) else {
            return;
        };
        let mut news: Vec<String> = Vec::new();
        for head in list.into_iter().filter_map(clean_head) {
            // The names of the branches come first. A row of one that is not known here comes
            // again in a minute.
            if known.contains(&head.lid) {
                let key = (rid.clone(), head.lid.clone());
                if live.told.lanes.heads.insert(key, head.clone()).as_ref() != Some(&head) {
                    news.push(head.lid);
                }
            }
        }
        for lid in &news {
            self.conflict_over(host, space, &rid, lid);
        }
        if !news.is_empty() {
            self.poke(space.id(), &rid);
        }
    }

    /// A conflict of this computer can end by itself, as a newer commit of somebody has both
    /// sides. The next one is a new one: the agent may try it again.
    pub(crate) fn conflict_over(&self, host: &dyn Host, space: &mut Space, rid: &str, lid: &str) {
        let me = space.me.hex();
        let counted = |here: &RepoHere| {
            let begun = [&here.own, &here.agent]
                .into_iter()
                .flatten()
                .any(|copy| copy.settle.is_some());
            (here.tries > 0 || here.by_hand) && !begun
        };
        let waits = space.stuck_now(rid, lid).iter().any(|stuck| stuck.member == short(&me));
        if waits || !space.repo_here(rid, lid).is_some_and(counted) {
            return;
        }
        let noted = self.change_lane(host, space, lid, |lane| {
            let here = lane.here.repos.entry(rid.to_string()).or_default();
            (here.tries, here.by_hand) = (0, false);
        });
        copies::note_failed(noted);
    }

    /// What `member` is told of the branches once its `hello` said that it knows them.
    pub(crate) fn greet_lanes(&self, space: &Space, member: Fingerprint) {
        if space.takes_part() {
            for msg in space.told_again() {
                let _ = self.link.send(&member, &msg);
            }
        }
    }

    /// The connection to `member` ended, or it may no longer take part.
    pub(crate) fn lanes_gone(&self, space: &mut Space, member: Fingerprint) {
        if let Some(live) = space.live.get_mut(&member) {
            live.told.lanes = LanesTold::default();
        }
        for (rid, _) in space.connected() {
            self.poke(space.id(), &rid);
        }
    }

    /// The repository `rid` was connected to a project here, or is not any more.
    pub(crate) fn lanes_connected(&self, space: &mut Space, rid: &str) {
        space.lanes.now.retain(|(repo, _), _| repo != rid);
        space.lanes.seen.retain(|(repo, _, _), _| repo != rid);
        self.poke(space.id(), rid);
    }

    /// Post the fact of what happened with a branch.
    pub(crate) fn lane_happened(&self, host: &dyn Host, space: &mut Space, kind: &str, lid: &str, refs: Refs) {
        let name = space.lanes.all.get(lid).map(|lane| lane.told.name.clone());
        let refs = Refs {
            lane: Some(lid.to_string()),
            name,
            ..refs
        };
        self.fact(host, space, kind, refs);
    }
}

/// The copies a turn of this computer's agent works in. While it lives nothing else moves
/// them. Dropped without [`Team::end_work`], it leaves the files as they are.
pub struct Work {
    /// The first one is where the turn runs.
    pub copies: Vec<WorkCopy>,
    /// The last turn here ended early: its files are still there and not committed.
    pub cut: bool,
    workspace: String,
    lid: String,
    write: bool,
    /// The heads of the copies as the turn began.
    began: Vec<String>,
    /// Keep everybody else out of the copies.
    held: Vec<copies::InUse>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkCopy {
    pub rid: String,
    pub project_id: String,
    pub dir: PathBuf,
    /// Commits of others came into the branch since the last turn here.
    pub moved: bool,
    /// The files both sides changed, when this turn has to settle them.
    pub conflict: Option<Vec<String>>,
}

/// Why the copies of a branch cannot be had for a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoWork {
    /// Somebody works in a copy, or git is busy there. It can go in a moment.
    Busy,
    /// The agent's copy has files that nobody sent and that no turn of its own left there.
    Held,
    /// A conflict in it is for the user to settle.
    Conflict,
    Closed,
    /// Something else, in a sentence for the user.
    Failed(String),
}

impl std::fmt::Display for NoWork {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            NoWork::Busy => "Somebody works in this copy now. Try it again in a moment.",
            NoWork::Held => "The agent's copy of this branch has changes that are not sent. Send them or undo them.",
            NoWork::Conflict => "Fix the conflict in this branch first.",
            NoWork::Closed => CLOSED,
            NoWork::Failed(why) => why,
        })
    }
}

impl std::error::Error for NoWork {}

/// What a turn sent in one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sent {
    pub rid: String,
    pub commit: Option<String>,
    pub files: u32,
    /// Path, and why it was not sent.
    pub left_out: Vec<(String, String)>,
    /// Files that still have the marks of a conflict: then nothing was sent.
    pub marked: Vec<String>,
    /// Why nothing could be sent.
    pub why: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pulled {
    /// Repository and pull request.
    pub pulls: Vec<(String, argus_projects::publish::Published)>,
    /// Repository, and why there is none.
    pub failed: Vec<(String, String)>,
}

/// For the turns of this computer's agent. All of these run git and may wait: they are called
/// on the thread of a turn or of a click, with no lock held.
impl Team {
    /// Make the branch `name` in the repositories `rids`, or take the open one of that name and
    /// add what it is not in yet. Returns its id.
    pub fn make_branch(
        &self,
        host: &Arc<dyn Host>,
        workspace: &str,
        name: &str,
        rids: &[String],
        by_agent: bool,
    ) -> Result<String> {
        self.inner
            .make_lane(host, workspace, name, rids, &BTreeMap::new(), by_agent, true)
    }

    /// The agent's copies of a branch for one turn: made when they are missing, moved to the
    /// newest state, and with a conflict that waits for the agent begun when it may `write`.
    pub fn begin_work(
        &self,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        rids: &[String],
        write: bool,
    ) -> Result<Work, NoWork> {
        self.inner.begin_work(host, workspace, lid, rids, write)
    }

    /// The turn is over. When it ended well, what it changed is committed and sent; else its
    /// files stay as they are, and the next turn there is told.
    pub fn end_work(
        &self,
        host: &Arc<dyn Host>,
        work: Work,
        message: &str,
        agent: Option<Agent>,
        ended_well: bool,
    ) -> Vec<Sent> {
        // What an agent commits has the user's name, whichever program it was.
        let _ = agent;
        self.inner.end_work(host, work, message, ended_well)
    }

    /// Push the branch and open its pull requests, one for each repository. Minutes.
    #[allow(clippy::too_many_arguments)]
    pub fn open_pulls(
        &self,
        host: &Arc<dyn Host>,
        workspace: &str,
        lid: &str,
        rids: &[String],
        title: &str,
        body: &str,
        draft: bool,
    ) -> Pulled {
        self.inner.open_pulls(host, workspace, lid, rids, title, body, draft)
    }

    /// The agent settles the conflict of this branch no more: it is for the user, and the
    /// workspace is told.
    pub fn leave_conflict(&self, host: &Arc<dyn Host>, workspace: &str, lid: &str, rid: &str) {
        self.inner.leave_conflict(&**host, workspace, lid, rid);
    }
}

/// A conflict or a refusal of the rule as it is told.
pub(crate) fn wire_stuck(space: &Space, rid: &str, lid: &str, stuck: &Stuck) -> WireStuck {
    let agent = space
        .member_of(&stuck.member)
        .is_some_and(|member| space.settles_itself(&member, rid, lid));
    WireStuck {
        member: stuck.member.clone(),
        commit: stuck.commit.clone(),
        files: stuck.files.iter().take(FILES_TOLD).cloned().collect(),
        why: stuck.why.clone(),
        agent: agent && stuck.why.is_none(),
    }
}

/// The value of a pull request's register that follows `old`.
pub(crate) fn next_pull(old: Option<&WirePull>, by: &str, pull: WirePull) -> WirePull {
    WirePull {
        ver: old.map_or(0, |old| old.ver).saturating_add(1),
        by: by.to_string(),
        ..pull
    }
}

#[cfg(test)]
#[path = "lanes/tests.rs"]
mod tests;

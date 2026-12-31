//! `branches` of `GET team/workspaces/<id>`, from memory alone.

use super::copies::{Key, Use};
use super::mover::lock;
use super::pulls::{remote_of, url_of};
use super::{sentence, CopyAt, CopySeen, Lanes, Now, Settler, CLOSED_FOR};
use crate::look::Known;
use crate::proto::{WireLane, WireLaneRepo, WirePull};
use crate::rule::{short, Whose};
use crate::team::{Inner, Space};
use crate::text::rfc3339;
use crate::Fingerprint;
use serde_json::{json, Value};

impl Inner {
    /// Open ones first, then those closed not long ago, each the newest first.
    pub(crate) fn branches_json(&self, space: &Space, known: &Known) -> Value {
        let now = space.lanes.clock;
        let shown = |lane: &&WireLane| lane.open || lane.at > now - CLOSED_FOR;
        let mut lanes: Vec<(&WireLane, i64)> = space
            .lanes
            .all
            .values()
            .map(|lane| &lane.told)
            .filter(shown)
            .map(|lane| (lane, last_change(&space.lanes, lane)))
            .collect();
        lanes.sort_by_key(|(lane, at)| (!lane.open, std::cmp::Reverse(*at), lane.name.clone()));
        let branch = |(lane, at): (&WireLane, i64)| {
            let made_by = Fingerprint::parse(&lane.made_by);
            // One that was taken out of the workspace is over, but a copy here can have work in it.
            let is_shown = |repo: &&WireLaneRepo| {
                let here = space.repo_here(&repo.rid, &lane.lid);
                !space.is_gone(&repo.rid) || here.is_some_and(|here| here.copies().next().is_some())
            };
            let repos = lane
                .repos
                .iter()
                .filter(is_shown)
                .map(|repo| self.lane_repo_json(space, known, lane, repo));
            json!({
                "id": lane.lid,
                "name": lane.name,
                "state": if lane.open { "open" } else { "closed" },
                "made_by": {
                    "member": lane.made_by,
                    "name": made_by.map(|id| space.name_of(&id)).unwrap_or_default(),
                    "agent": lane.made_agent,
                },
                "made_at": rfc3339(lane.made_at),
                "at": rfc3339(at),
                "repos": repos.collect::<Vec<Value>>(),
            })
        };
        lanes.into_iter().map(branch).collect()
    }

    fn lane_repo_json(&self, space: &Space, known: &Known, lane: &WireLane, repo: &WireLaneRepo) -> Value {
        let (rid, lid) = (repo.rid.as_str(), lane.lid.as_str());
        let project = space.project_of(rid);
        let now = space.lanes.now.get(&(rid.to_string(), lid.to_string()));
        let mine = now.and_then(|now| now.row.line.clone());
        let told = || space.keeper_now(rid, lid).and_then(|(_, head)| head.line.clone());
        let line = mine.or_else(told);
        let (files, ahead) = space.numbers_of(rid, lid);
        // Whose agent made a commit of this computer here, as a guest.
        let made_by = |on: &Fingerprint, commit: &str| {
            let mut made = now.filter(|_| *on == space.me)?.of_guests.iter();
            let guest = made.find(|of| of.commit == commit)?.guest;
            // Somebody who left has the name that was kept with the copy.
            let kept = || space.repo_here(rid, lid)?.copy(Whose::Guest(guest))?.name.clone();
            space
                .member_of(guest.id())
                .map(|member| space.name_of(&member))
                .or_else(kept)
        };
        let conflicts: Vec<Value> = space
            .stuck_now(rid, lid)
            .iter()
            .filter(|stuck| stuck.why.is_none())
            .filter_map(|stuck| {
                let on = space.member_of(&stuck.member)?;
                // The agent of another member works there, and what it made does not fit.
                let guest = match space.settler(rid, lid, &on, &stuck.commit) {
                    Settler::Guest(guest) => Some(guest),
                    Settler::Itself | Settler::Person => None,
                };
                let member = guest.unwrap_or(on);
                let mine = member == space.me;
                let by_agent = match mine {
                    _ if guest.is_some() => true,
                    // Of this computer's own agent it knows more than what it told.
                    true => {
                        space.settler(rid, lid, &on, &stuck.commit) == Settler::Itself
                            && space.settles_itself(&member, rid, lid)
                    }
                    false => stuck.agent,
                };
                Some(json!({
                    "member": member.hex(),
                    "name": space.name_of(&member),
                    "on": guest.map(|_| on.hex()),
                    "on_name": guest.map(|_| space.name_of(&on)),
                    "from_name": made_by(&on, &stuck.commit).filter(|_| guest.is_none()),
                    "agent": by_agent,
                    "files": stuck.files,
                    "mine": mine,
                    "by_agent": by_agent,
                }))
            })
            .collect();
        let stuck: Vec<Value> = space
            .stuck_now(rid, lid)
            .iter()
            .filter_map(|stuck| {
                let member = space.member_of(&stuck.member)?;
                let why = stuck.why.as_ref()?;
                Some(json!({
                    "member": member.hex(),
                    "name": space.name_of(&member),
                    "from_name": made_by(&member, &stuck.commit),
                    "agent": false,
                    "why": sentence(why),
                }))
            })
            .collect();
        let ready = project.map(|project| {
            let ready = known.lanes.ready.get(project).cloned().unwrap_or_default();
            let nothing = (ahead == 0).then(|| "Nothing is in this branch yet.".to_string());
            let why = ready.why.or(nothing);
            json!({ "ok": why.is_none(), "why": why, "base": ready.base })
        });
        let key = (space.id().to_string(), lid.to_string(), rid.to_string());
        let job = lock(&self.movers.jobs).get(&key).cloned();
        json!({
            "repo": rid,
            // The list of repositories does not have it any more.
            "name": space.is_gone(rid).then(|| space.repo_name(rid)),
            "connected": project.is_some(),
            "line": line,
            "start": Some(&repo.k.start).filter(|start| !start.is_empty()),
            "files": files,
            "ahead": ahead,
            "waits_for": waits_for(space, repo, lid),
            "trouble": now.and_then(|now| now.trouble.as_ref()),
            "copy": self.copy_json(space, now, lid, rid, Whose::Own),
            "agent_copy": self.copy_json(space, now, lid, rid, Whose::Agent),
            "others": others(space, rid, lid),
            "guests": self.guests_json(space, now, rid, lid),
            "conflicts": conflicts,
            "stuck": stuck,
            "pull": repo.p.as_ref().map(|pull| pull_json(space, rid, pull, now)),
            "pull_ready": ready,
            "publishing": job.map(|job| json!({ "state": job.state, "why": job.why })),
        })
    }

    /// The copies in which the agents of members work on another computer than their own: those
    /// here, and those the others tell of.
    fn guests_json(&self, space: &Space, now: Option<&Now>, rid: &str, lid: &str) -> Vec<Value> {
        let mut out = Vec::new();
        let kind = |member: &Fingerprint| space.agent_of(member).and_then(|agent| agent.by.clone());
        let here = space.repo_here(rid, lid);
        for guest in here
            .into_iter()
            .flat_map(|here| here.copies())
            .filter_map(|(whose, _)| whose.guest())
        {
            let Some(mut copy) = self.copy_json(space, now, lid, rid, Whose::Guest(guest)) else {
                continue;
            };
            // Somebody who left can have work here too.
            let member = space.member_of(guest.id());
            copy["member"] = json!(member.map(|id| id.hex()).unwrap_or_else(|| guest.id().to_string()));
            let kept = || here?.copy(Whose::Guest(guest))?.name.clone();
            copy["name"] = json!(member.map(|id| space.name_of(&id)).or_else(kept).unwrap_or_default());
            copy["agent"] = json!(member.and_then(|id| kind(&id)));
            copy["on"] = json!(space.me.hex());
            copy["on_name"] = json!(space.name_of(&space.me));
            out.push(copy);
        }
        for (id, _) in space.others() {
            let live = space.live.get(id).filter(|live| live.connected);
            let place = live.and_then(|live| live.places.get(rid));
            for guest in place.into_iter().flat_map(|place| &place.guests) {
                let member = Fingerprint::parse(&guest.member);
                let Some(member) = member.filter(|_| guest.copy.lid == lid) else {
                    continue;
                };
                out.push(json!({
                    "member": guest.member,
                    "name": space.name_of(&member),
                    "agent": kind(&member),
                    "on": id.hex(),
                    "on_name": space.name_of(id),
                    "state": guest.copy.state,
                    "files": guest.copy.files,
                }));
            }
        }
        out
    }

    fn copy_json(&self, space: &Space, now: Option<&Now>, lid: &str, rid: &str, whose: Whose) -> Option<Value> {
        let rec = space.repo_here(rid, lid)?.copy(whose)?;
        let key = (rid.to_string(), lid.to_string(), whose);
        let seen = space.lanes.seen.get(&key).cloned().unwrap_or_default();
        let at = now.and_then(|now| now.copies.get(&whose));
        let use_of = self.movers.uses.of(&Key {
            workspace: space.id().to_string(),
            lid: lid.to_string(),
            rid: rid.to_string(),
            whose,
        });
        let line = now.and_then(|now| now.row.line.as_deref());
        let waits = at.is_some_and(|at| has_conflict(space, now, rid, lid, at));
        let state = match rec.settle.is_some() {
            _ if use_of == Some(Use::Turn) || seen.working => "working",
            _ if seen.lost.is_some() => "changed",
            true => "fixing",
            false if waits => "conflict",
            false => state_of(&seen, at, line),
        };
        let by = rec
            .settle
            .as_ref()
            .map(|_| if rec.by_agent { "agent" } else { "person" });
        let why = seen
            .other_branch
            .as_ref()
            .map(|other| format!("{other} is checked out in this folder, and not {}.", rec.branch));
        let why = why.or_else(|| at.and_then(|at| Some(sentence(at.stays.as_ref()?))));
        let why = seen.lost.clone().or(why);
        Some(json!({
            "worktree": rec.path.display().to_string(),
            "branch": rec.branch,
            "state": state,
            "files": seen.dirty,
            "stays": seen.stays,
            "why": why.filter(|_| matches!(state, "behind" | "changed" | "ahead")),
            "marked": seen.marked,
            "by": by,
        }))
    }
}

fn state_of(seen: &CopySeen, at: Option<&CopyAt>, line: Option<&str>) -> &'static str {
    match (at, line) {
        _ if seen.dirty > 0 => "changed",
        (Some(at), _) if !at.in_line => "ahead",
        (Some(at), Some(line)) if at.head != line => "behind",
        _ if seen.other_branch.is_some() => "behind",
        _ => "same",
    }
}

/// Whether one of the conflicts that wait for this computer comes from this copy.
fn has_conflict(space: &Space, now: Option<&Now>, rid: &str, lid: &str, at: &CopyAt) -> bool {
    if at.in_line {
        return false;
    }
    let me = space.me.hex();
    let mut mine = space
        .stuck_now(rid, lid)
        .iter()
        .filter(|stuck| stuck.member == short(&me) && stuck.why.is_none())
        .peekable();
    if mine.peek().is_none() {
        return false;
    }
    let heads: Vec<&str> = now
        .into_iter()
        .flat_map(|now| now.copies.values())
        .map(|copy| copy.head.as_str())
        .collect();
    // A newer commit of the copy: the one that waits is under it.
    mine.any(|stuck| stuck.commit == at.head || !heads.contains(&stuck.commit.as_str()))
}

/// The name of the member whose computer has to be there before changes come together again.
pub(super) fn waits_for(space: &Space, repo: &WireLaneRepo, lid: &str) -> Option<String> {
    let keeper = Fingerprint::parse(repo.k.keeper.as_deref()?)?;
    if keeper == space.me || space.keeper_now(&repo.rid, lid).is_some() || space.never_tells(&keeper, &repo.rid) {
        return None;
    }
    // Another computer that has the branch, or this one with somebody beside it, takes over
    // within a minute.
    let able = |id: &Fingerprint| {
        let head = space.head_of(id, &repo.rid, lid).filter(|_| space.has_a_part(id));
        head.is_some_and(|head| head.can && head.line.is_some())
    };
    if space.others().any(|(id, _)| able(id)) {
        return None;
    }
    Some(space.name_of(&keeper)).filter(|name| !name.is_empty())
}

/// The copies the other members have now.
fn others(space: &Space, rid: &str, lid: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (id, _) in space.others() {
        let live = space.live.get(id).filter(|live| live.connected);
        let copies = live
            .and_then(|live| live.places.get(rid))
            .map(|place| place.copies.as_slice());
        for copy in copies.unwrap_or_default().iter().filter(|copy| copy.lid == lid) {
            out.push(json!({
                "member": id.hex(),
                "name": space.name_of(id),
                "agent": copy.agent,
                "state": copy.state,
                "files": copy.files,
            }));
        }
    }
    out
}

fn pull_json(space: &Space, rid: &str, pull: &WirePull, now: Option<&Now>) -> Value {
    let who = Fingerprint::parse(&pull.who);
    let remote = remote_of(space, rid);
    json!({
        "number": pull.number,
        "state": pull.state,
        "draft": pull.draft,
        "url": remote.map(|remote| url_of(&remote, pull.number)).unwrap_or_default(),
        "by": pull.who,
        "by_name": who.map(|id| space.name_of(&id)).unwrap_or_default(),
        "mine": who == Some(space.me),
        "behind": now.map_or(0, |now| now.behind),
    })
}

/// When something last happened with the branch: it was made, closed or opened, or a commit
/// came into it.
fn last_change(lanes: &Lanes, lane: &WireLane) -> i64 {
    let of = |repo: &WireLaneRepo| lanes.now.get(&(repo.rid.clone(), lane.lid.clone()));
    let commits = lane.repos.iter().filter_map(of).map(|now| now.at);
    commits.fold(lane.at, i64::max)
}

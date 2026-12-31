//! Files that are changed on this computer and on a teammate's at one time, in every
//! repository that is connected here.

use crate::host::Local;
use crate::team::{Space, VIEWER};
use crate::Fingerprint;
use std::collections::BTreeMap;

/// A file changed in a worktree here and by teammates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Overlap {
    /// The id of the repository.
    pub repo: String,
    pub path: String,
    pub worktree: String,
    /// The branch of this computer's worktree.
    pub branch: String,
    /// Each teammate with the branch it changed the file on, and when that was first seen.
    pub members: Vec<(Fingerprint, String, i64)>,
}

/// What the agent of a member changed in its copy on another computer than its own.
pub(crate) struct GuestChanges<'a> {
    pub member: Fingerprint,
    /// The branch of the workspace, by its name.
    pub branch: &'a str,
    pub paths: &'a [String],
}

impl Space {
    /// The open changes of the agents that work as guests, here and at others, but for those of
    /// this computer's own agent.
    pub(crate) fn guests_changes(&self, rid: &str) -> Vec<GuestChanges<'_>> {
        let mut out = Vec::new();
        for ((r, lid, whose), seen) in &self.lanes.seen {
            let member = whose.guest().and_then(|guest| self.member_of(guest.id()));
            out.extend(member.filter(|_| r == rid).map(|member| (member, lid, &seen.paths)));
        }
        for (id, _) in self.others() {
            let live = self.live.get(id).filter(|live| live.connected);
            let place = live.and_then(|live| live.places.get(rid));
            for guest in place.into_iter().flat_map(|place| &place.guests) {
                let member = Fingerprint::parse(&guest.member);
                out.extend(member.map(|member| (member, &guest.copy.lid, &guest.copy.paths)));
            }
        }
        out.retain(|(member, _, paths)| *member != self.me && self.has_a_part(member) && !paths.is_empty());
        let mut all = Vec::new();
        for (member, lid, paths) in out {
            all.extend(self.lanes.all.get(lid).map(|lane| GuestChanges {
                member,
                branch: &lane.told.name,
                paths,
            }));
        }
        all
    }

    /// What is true on this computer in the repository `rid`.
    pub(crate) fn own_in(&self, rid: &str) -> Option<&Local> {
        match rid == self.first_repo() {
            true => Some(&self.own),
            false => self.own_more.get(rid),
        }
    }

    /// What `member` said is true on its computer in the repository `rid`.
    pub(crate) fn theirs_in(&self, member: &Fingerprint, rid: &str) -> Option<&Local> {
        let live = self.live.get(member)?;
        match rid == self.first_repo() {
            true => live.presence.as_ref(),
            false => live.places.get(rid).map(|place| &place.local),
        }
    }

    /// The files changed both here and by teammates, by repository, own worktree and path. Two
    /// files of one path in two repositories have nothing to do with each other.
    pub(crate) fn overlaps(&self) -> Vec<Overlap> {
        let mut found: BTreeMap<(String, String, String), Overlap> = BTreeMap::new();
        for (rid, _) in self.connected() {
            let Some(own) = self.own_in(&rid) else {
                continue;
            };
            let guests = self.guests_changes(&rid);
            for (id, _) in self.others().filter(|(_, member)| member.role != VIEWER) {
                let theirs = self.theirs_in(id, &rid);
                for mine in &own.worktrees {
                    for path in &mine.changed_files {
                        let trees = theirs.into_iter().flat_map(|local| &local.worktrees);
                        let mut trees = trees.filter(|tree| tree.changed_files.contains(path));
                        let mut guests = guests
                            .iter()
                            .filter(|guest| guest.member == *id && guest.paths.contains(path));
                        let branch = trees.next().map(|tree| tree.branch.as_str());
                        let Some(branch) = branch.or_else(|| guests.next().map(|guest| guest.branch)) else {
                            continue;
                        };
                        let key = (rid.clone(), mine.name.clone(), path.clone());
                        let seq = self.seen.get(&(rid.clone(), mine.name.clone(), path.clone(), *id));
                        let overlap = found.entry(key).or_insert_with(|| Overlap {
                            repo: rid.clone(),
                            path: path.clone(),
                            worktree: mine.name.clone(),
                            branch: mine.branch.clone(),
                            members: Vec::new(),
                        });
                        let seq = seq.copied().unwrap_or(0);
                        overlap.members.push((*id, branch.to_string(), seq));
                    }
                }
            }
        }
        found.into_values().collect()
    }

    /// Give every overlap that was not there before a sequence number of its own, and
    /// forget those that are over. True when the workspace's record changed.
    pub(crate) fn note_overlaps(&mut self) -> bool {
        let mut now: Vec<(String, String, String, Fingerprint)> = Vec::new();
        for o in self.overlaps() {
            let of =
                |(id, _, _): &(Fingerprint, String, i64)| (o.repo.clone(), o.worktree.clone(), o.path.clone(), *id);
            now.extend(o.members.iter().map(of));
        }
        self.seen.retain(|key, _| now.contains(key));
        let mut changed = false;
        for key in now {
            if !self.seen.contains_key(&key) {
                self.rec.last_seq += 1;
                self.seen.insert(key, self.rec.last_seq);
                changed = true;
            }
        }
        changed
    }
}
